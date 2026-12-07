//! Pi RPC driver against a scripted, local `channel_fixture pi` peer.
use prismlab_domain::{InstanceId, NativeSessionId, SessionId};
use prismlab_host::{
    ChannelError, ChannelEvent, ChannelLaunch, ChannelLaunchDenied, ChannelLaunchPolicy,
    ChannelPermissionDecision, ChannelQuestionAnswer, ChannelQuestionInput, ChannelRuntime,
    ChannelTurnOutcome, PiRpcLaunch, SessionChannel,
};
use prismlab_runtime::process::{ProcessLimits, WriteOutcome};
use serde_json::{Map, Value, json};
use std::{
    ffi::OsString,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const UUID: &str = "11111111-2222-4333-8444-555555555555";
const OTHER_UUID: &str = "12345678-1234-4234-8234-123456789abc";
const SECRET: &str = "synthetic-pi-secret-never-visible";
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Space {
    root: PathBuf,
    work: PathBuf,
    private: PathBuf,
}

impl Space {
    fn new() -> Self {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "prismlab-pi-{}-{time}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let work = root.join("workspace");
        let private = root.join("private");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&private).unwrap();
        std::fs::write(
            private.join("lab-extension.ts"),
            "export default function(pi) {}\n",
        )
        .unwrap();
        Self {
            root,
            work,
            private,
        }
    }

    fn fixture() -> PathBuf {
        std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("examples")
            .join(if cfg!(windows) {
                "channel_fixture.exe"
            } else {
                "channel_fixture"
            })
    }

    fn plan(&self, behavior: &str) -> ChannelLaunch {
        let extension = self.private.join("lab-extension.ts");
        let launch = PiRpcLaunch::new(NativeSessionId::new(UUID).unwrap(), extension.clone());
        ChannelLaunch {
            lab_session: SessionId::new("lab-pi-session").unwrap(),
            attempt: "attempt-1".into(),
            instance: InstanceId::new("pi-instance").unwrap(),
            runtime: ChannelRuntime::PiRpc(launch),
            runtime_version: "synthetic-pi".into(),
            executable: Self::fixture(),
            arguments: [
                OsString::from("pi"),
                OsString::from(behavior),
                OsString::from("--mode"),
                OsString::from("rpc"),
                OsString::from("--session-id"),
                OsString::from(UUID),
                OsString::from("-e"),
                extension.into_os_string(),
            ]
            .into(),
            environment: vec![],
            cwd: self.work.clone(),
            private_state: self.private.clone(),
            resume_native: None,
            codex_thread_options: Map::new(),
            limits: ProcessLimits::default(),
        }
    }

    fn resume(&self, behavior: &str) -> ChannelLaunch {
        let mut plan = self.plan(behavior);
        let record = self.work.join("pi-resume.jsonl");
        std::fs::write(&record, "{\"type\":\"session\",\"id\":\"synthetic\"}\n").unwrap();
        plan.resume_native = Some(NativeSessionId::new(UUID).unwrap());
        pi(&mut plan).resume_record = Some(record);
        plan
    }

    fn recorded(&self, name: &str) -> Option<Value> {
        std::fs::read_to_string(self.work.join(name))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
    }

    fn commands(&self) -> Vec<String> {
        std::fs::read_to_string(self.work.join("pi-commands.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn release(&self, name: &str) {
        std::fs::write(self.work.join(name), "continue").unwrap();
    }
}

impl Drop for Space {
    fn drop(&mut self) {
        assert_eq!(self.root.parent(), Some(std::env::temp_dir().as_path()));
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Permit;
impl ChannelLaunchPolicy for Permit {
    fn authorize_channel(&self, _: &ChannelLaunch) -> Result<(), ChannelLaunchDenied> {
        Ok(())
    }
}

fn pi(plan: &mut ChannelLaunch) -> &mut PiRpcLaunch {
    match &mut plan.runtime {
        ChannelRuntime::PiRpc(launch) => launch,
        _ => unreachable!(),
    }
}

fn spawn(plan: ChannelLaunch) -> SessionChannel {
    SessionChannel::spawn(plan, &Permit).unwrap()
}

fn collect_until(
    channel: &mut SessionChannel,
    predicate: impl Fn(&[ChannelEvent]) -> bool,
) -> Vec<ChannelEvent> {
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut events = vec![];
    while !predicate(&events) {
        assert!(Instant::now() < deadline, "channel timed out: {events:?}");
        events.extend(channel.poll(128, Duration::from_millis(50)));
    }
    events
}

fn ready(channel: &mut SessionChannel) -> Vec<ChannelEvent> {
    collect_until(channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::Ready { .. }))
    })
}

fn ended(channel: &mut SessionChannel) -> Vec<ChannelEvent> {
    collect_until(channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
    })
}

fn with_skills(channel: &mut SessionChannel, mut events: Vec<ChannelEvent>) -> Vec<ChannelEvent> {
    if !events
        .iter()
        .any(|event| matches!(event, ChannelEvent::PiSkillsReported { .. }))
    {
        events.extend(collect_until(channel, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::PiSkillsReported { .. }))
        }));
    }
    events
}

fn has(events: &[ChannelEvent], code: &str) -> bool {
    events
        .iter()
        .any(|event| matches!(event, ChannelEvent::Diagnostic { code: actual } if *actual == code))
}

fn final_results(events: &[ChannelEvent]) -> Vec<(ChannelTurnOutcome, Option<String>)> {
    events
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::FinalResult {
                outcome, result, ..
            } => Some((*outcome, result.clone())),
            _ => None,
        })
        .collect()
}

fn outcome(events: &[ChannelEvent]) -> ChannelTurnOutcome {
    events
        .iter()
        .find_map(|event| match event {
            ChannelEvent::TurnEnded { outcome, .. } => Some(*outcome),
            _ => None,
        })
        .expect("ended turn")
}

fn visible(event: &ChannelEvent) -> String {
    let content = match event {
        ChannelEvent::AssistantText { text, .. }
        | ChannelEvent::ToolOutput { text, .. }
        | ChannelEvent::Reasoning { text, .. } => text.clone(),
        ChannelEvent::ToolObserved { payload, .. }
        | ChannelEvent::Unassociated { payload }
        | ChannelEvent::PermissionRequested { payload, .. } => payload.to_string(),
        ChannelEvent::FinalResult { result, .. } => result.clone().unwrap_or_default(),
        ChannelEvent::QuestionRequested {
            question, input, ..
        } => format!("{question}{}", serde_json::to_string(input).unwrap()),
        _ => String::new(),
    };
    format!("{event:?}{content}")
}

fn shutdown(channel: &mut SessionChannel) -> Vec<ChannelEvent> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut events = vec![];
    loop {
        let report = channel.shutdown(Duration::from_millis(200));
        events.extend(report.events);
        if report.complete {
            assert!(report.leader_exit.is_some());
            return events;
        }
        assert!(
            Instant::now() < deadline,
            "shutdown did not finish: {events:?}"
        );
    }
}

#[test]
fn pi_handshake_confirms_the_exact_lab_uuid_without_prompting() {
    let space = Space::new();
    let mut channel = spawn(space.plan("normal"));
    assert!(!channel.is_ready());
    let events = ready(&mut channel);
    let events = with_skills(&mut channel, events);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::InputReady))
    );
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::Ready { native_session, resumed:false } if native_session.as_str() == UUID)));
    assert!(channel.is_ready());
    assert_eq!(channel.native_session().unwrap().as_str(), UUID);
    assert!(channel.pi_session_record().is_none());
    assert!(channel.acp_agent().is_none());
    assert_eq!(space.commands(), ["get_state", "get_commands"]);
    let request = space.recorded("pi-state-request.json").unwrap();
    assert!(request["id"].is_string());
    assert_eq!(request["type"], "get_state");
    shutdown(&mut channel);
}

#[test]
fn pi_skills_are_reported_once_without_prompting_and_keep_safe_provenance() {
    use prismlab_host::NativeSkillsReport;
    let space = Space::new();
    let mut channel = spawn(space.plan("skills-valid"));
    let events = ready(&mut channel);
    let events = with_skills(&mut channel, events);
    let reports: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::PiSkillsReported {
                native_session,
                report,
            } => {
                assert_eq!(native_session.as_str(), UUID);
                Some(report)
            }
            _ => None,
        })
        .collect();
    assert_eq!(reports.len(), 1);
    let NativeSkillsReport::Reported { entries, truncated } = reports[0] else {
        panic!("not reported")
    };
    assert!(!truncated);
    assert_eq!(
        entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
        ["literature-review", "statistics"]
    );
    assert_eq!(space.commands(), ["get_state", "get_commands"]);
    assert!(events.iter().all(|e| !visible(e).contains(SECRET)));
    assert!(channel.is_ready());
    channel
        .send_turn("ordinary", "original prompt entry")
        .unwrap();
    assert_eq!(outcome(&ended(&mut channel)), ChannelTurnOutcome::Completed);
    shutdown(&mut channel);
    assert_eq!(space.commands(), ["get_state", "get_commands", "prompt"]);
}

#[test]
fn pi_skill_inventory_failures_do_not_block_the_original_turn_contract() {
    use prismlab_host::{NativeSkillsFailure, NativeSkillsReport};
    for (behavior, reason) in [
        ("skills-failed", NativeSkillsFailure::RequestFailed),
        ("skills-invalid", NativeSkillsFailure::InvalidResponse),
        ("skills-wrong-command", NativeSkillsFailure::InvalidResponse),
    ] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        let events = ready(&mut channel);
        let events = with_skills(&mut channel, events);
        assert!(events.iter().any(|event| matches!(event, ChannelEvent::PiSkillsReported { report: NativeSkillsReport::Failed { reason: actual }, .. } if *actual == reason)));
        assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
        assert!(channel.is_ready());
        channel.send_turn("turn", "continue normally").unwrap();
        assert_eq!(outcome(&ended(&mut channel)), ChannelTurnOutcome::Completed);
        shutdown(&mut channel);
    }
}

#[test]
fn silent_inventory_never_delays_input_and_a_late_result_cannot_replace_timeout() {
    use prismlab_host::{NativeSkillsFailure, NativeSkillsReport};
    let space = Space::new();
    let mut channel = spawn(space.plan("skills-late"));
    ready(&mut channel);
    channel
        .send_turn("first", "do not wait for catalogue")
        .unwrap();
    let mut events = ended(&mut channel);
    assert_eq!(outcome(&events), ChannelTurnOutcome::Completed);
    events = with_skills(&mut channel, events);
    assert!(events.iter().any(|event| matches!(
        event,
        ChannelEvent::PiSkillsReported {
            report: NativeSkillsReport::Failed {
                reason: NativeSkillsFailure::Timeout
            },
            ..
        }
    )));
    assert!(channel.is_ready());
    channel
        .send_turn("second", "late report is harmless")
        .unwrap();
    let later = ended(&mut channel);
    assert_eq!(outcome(&later), ChannelTurnOutcome::Completed);
    assert!(
        !later
            .iter()
            .any(|event| matches!(event, ChannelEvent::PiSkillsReported { .. }))
    );
    shutdown(&mut channel);
    assert_eq!(
        space
            .commands()
            .iter()
            .filter(|s| *s == "get_commands")
            .count(),
        1
    );
}

#[test]
fn process_exit_settles_an_outstanding_inventory_as_failed() {
    use prismlab_host::{NativeSkillsFailure, NativeSkillsReport};
    let space = Space::new();
    let mut channel = spawn(space.plan("skills-exit"));
    let events = collect_until(&mut channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::ProcessExited(_)))
    });
    assert!(events.iter().any(|event| matches!(
        event,
        ChannelEvent::PiSkillsReported {
            report: NativeSkillsReport::Failed {
                reason: NativeSkillsFailure::ProcessExited
            },
            ..
        }
    )));
    shutdown(&mut channel);
}

#[test]
fn pi_cold_resume_requires_the_registered_uuid_and_exact_record() {
    let space = Space::new();
    let mut channel = spawn(space.resume("normal"));
    let events = ready(&mut channel);
    let events = with_skills(&mut channel, events);
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::Ready { native_session, resumed:true } if native_session.as_str()==UUID)));
    assert_eq!(space.commands(), ["get_state", "get_commands"]);
    assert_eq!(
        channel.pi_session_record(),
        Some(space.work.join("pi-resume.jsonl").as_path())
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::AssistantText { .. }))
    );
    shutdown(&mut channel);
}

#[test]
fn pi_handshake_rejects_a_foreign_identity_busy_state_or_failed_command() {
    for (behavior, code) in [
        ("wrong-session", "pi_session_mismatch"),
        ("busy-streaming", "pi_state_not_idle"),
        ("busy-compacting", "pi_state_not_idle"),
        ("busy-queue", "pi_state_not_idle"),
        ("handshake-error", "pi_handshake_failed"),
        ("bad-state", "pi_state_not_idle"),
    ] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        let events = collect_until(&mut channel, |events| has(events, code));
        assert!(!channel.is_ready(), "{behavior}");
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ChannelEvent::Ready { .. })),
            "{behavior}"
        );
        assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
        shutdown(&mut channel);
    }
}

#[test]
fn pi_handshake_deadline_applies_to_a_silent_peer() {
    let space = Space::new();
    let mut plan = space.plan("handshake-silent");
    pi(&mut plan).handshake_timeout = Duration::from_millis(100);
    let mut channel = spawn(plan);
    let events = collect_until(&mut channel, |events| has(events, "pi_handshake_timeout"));
    assert!(!channel.is_ready());
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::Ready { .. }))
    );
    shutdown(&mut channel);
}

#[test]
fn pi_resume_never_recreates_missing_history_or_loads_a_different_record() {
    let space = Space::new();
    let mut missing = space.resume("normal");
    std::fs::remove_file(pi(&mut missing).resume_record.as_ref().unwrap()).unwrap();
    assert!(matches!(
        SessionChannel::spawn(missing, &Permit),
        Err(ChannelError::InvalidLaunch)
    ));
    let mut unproven = space.plan("normal");
    unproven.resume_native = Some(NativeSessionId::new(UUID).unwrap());
    assert!(matches!(
        SessionChannel::spawn(unproven, &Permit),
        Err(ChannelError::InvalidLaunch)
    ));
    assert!(space.commands().is_empty());
    let mut channel = spawn(space.resume("wrong-record"));
    let events = collect_until(&mut channel, |events| {
        has(events, "pi_resume_record_mismatch")
    });
    assert!(!channel.is_ready());
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::Ready { .. }))
    );
    shutdown(&mut channel);
}

#[test]
fn pi_pipe_write_and_early_events_do_not_substitute_for_prompt_acceptance() {
    for behavior in ["ack-gated", "events-before-ack"] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        ready(&mut channel);
        let write = channel.send_turn("turn", "input").unwrap();
        let early = collect_until(&mut channel, |events| {
            events.iter().any(|event| matches!(event,
            ChannelEvent::WriteCompleted { write_id, outcome:WriteOutcome::Written { .. }, .. } if *write_id==write))
        });
        assert!(!early.iter().any(|event| matches!(
            event,
            ChannelEvent::InputAccepted { .. }
                | ChannelEvent::TurnStarted { .. }
                | ChannelEvent::TurnEnded { .. }
        )));
        let more = channel.poll(128, Duration::from_millis(20));
        assert!(!more.iter().any(|event| matches!(
            event,
            ChannelEvent::InputAccepted { .. } | ChannelEvent::TurnStarted { .. }
        )));
        space.release("allow-prompt");
        let events = ended(&mut channel);
        assert_eq!(outcome(&events), ChannelTurnOutcome::Completed);
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, ChannelEvent::InputAccepted { .. }))
                .count(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, ChannelEvent::TurnStarted { .. }))
                .count(),
            1
        );
        shutdown(&mut channel);
    }
}

#[test]
fn pi_agent_end_does_not_end_the_turn_before_agent_settled() {
    let space = Space::new();
    let mut channel = spawn(space.plan("settle-gated"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = collect_until(&mut channel, |events| {
        events.iter().any(|event| {
            matches!(event,
        ChannelEvent::AssistantText { text, delta:false, .. } if text=="Finished low-level run")
        })
    });
    assert!(!events.iter().any(|event| matches!(
        event,
        ChannelEvent::TurnEnded { .. } | ChannelEvent::FinalResult { .. }
    )));
    assert_eq!(channel.active_turn_key(), Some("turn"));
    space.release("allow-settled");
    let ended = ended(&mut channel);
    assert_eq!(outcome(&ended), ChannelTurnOutcome::Completed);
    assert_eq!(
        final_results(&ended),
        [(
            ChannelTurnOutcome::Completed,
            Some("Finished low-level run".into())
        )]
    );
    shutdown(&mut channel);
}

#[test]
fn pi_completed_turns_keep_correlations_and_can_receive_another_prompt() {
    let space = Space::new();
    let mut channel = spawn(space.plan("normal"));
    ready(&mut channel);
    for (turn, result) in [("first", "Answer 1"), ("second", "Answer 2")] {
        channel.send_turn(turn, "hello").unwrap();
        assert_eq!(
            channel.send_turn("other", "wait"),
            Err(ChannelError::TurnActive)
        );
        let events = ended(&mut channel);
        assert_eq!(outcome(&events), ChannelTurnOutcome::Completed);
        assert_eq!(
            final_results(&events),
            [(ChannelTurnOutcome::Completed, Some(result.into()))]
        );
        assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
        assert!(events.iter().any(|event| matches!(event, ChannelEvent::TurnEnded { usage:Some(usage), .. } if usage["totalTokens"]==10)));
        assert!(channel.active_turn_key().is_none());
        assert_eq!(
            channel.send_turn(turn, "again"),
            Err(ChannelError::DuplicateTurn)
        );
    }
    let prompt = space.recorded("pi-prompt.json").unwrap();
    assert_eq!(prompt["message"], "hello");
    assert!(prompt.get("streamingBehavior").is_none());
    assert!(prompt.get("tools").is_none());
    shutdown(&mut channel);
}

#[test]
fn pi_text_blocks_and_final_snapshots_replace_instead_of_duplicate_deltas() {
    let space = Space::new();
    let mut channel = spawn(space.plan("block-snapshots"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = ended(&mut channel);
    assert_eq!(
        final_results(&events),
        [(ChannelTurnOutcome::Completed, Some("revised tail".into()))]
    );
    assert!(events.iter().any(|event| matches!(event, ChannelEvent::AssistantText { text, delta:false, .. } if text=="revised tail")));
    assert!(
        !final_results(&events)[0]
            .1
            .as_ref()
            .unwrap()
            .contains("draft")
    );
    shutdown(&mut channel);
}

#[test]
fn pi_reasoning_deltas_and_snapshots_share_block_ids_without_entering_final_text() {
    let space = Space::new();
    let mut channel = spawn(space.plan("console"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = collect_until(&mut channel, |events| has(events, "pi_event_without_turn"));
    let mut displayed = std::collections::BTreeMap::<String, String>::new();
    let mut reasoning_events = 0;
    for event in &events {
        if let ChannelEvent::Reasoning {
            turn_key,
            item_id,
            text,
            delta,
            completed,
        } = event
        {
            assert_eq!(turn_key, "turn");
            assert_eq!(*completed, !delta);
            reasoning_events += 1;
            if *delta {
                displayed.entry(item_id.clone()).or_default().push_str(text);
            } else {
                displayed.insert(item_id.clone(), text.clone());
            }
        }
    }
    assert_eq!(reasoning_events, 10);
    assert_eq!(
        displayed.len(),
        4,
        "one item per native message/contentIndex"
    );
    assert_eq!(
        displayed.values().map(String::as_str).collect::<Vec<_>>(),
        [
            "Authoritative thought",
            "Second thought",
            "Snapshot only",
            "Next message"
        ]
    );
    assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
    assert!(!has(&events, "pi_assistant_event_unassociated"));
    assert_eq!(
        final_results(&events),
        [(ChannelTurnOutcome::Completed, Some("Answer next".into()))]
    );
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::TurnEnded { usage: Some(usage), .. } if usage["input"] == 14 && usage["output"] == 6)));
    let end = events
        .iter()
        .position(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
        .unwrap();
    assert!(
        !events[end..]
            .iter()
            .any(|event| matches!(event, ChannelEvent::Reasoning { .. }))
    );
    shutdown(&mut channel);
}

#[test]
fn pi_thinking_end_completes_before_turn_end_without_empty_or_revived_items() {
    let space = Space::new();
    let mut channel = spawn(space.plan("thinking-end-gated"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = collect_until(&mut channel, |events| {
        events.iter().any(|event| {
            matches!(event,
        ChannelEvent::Reasoning { item_id, text, delta: true, completed: true, .. }
            if item_id.ends_with(":thinking-2") && text.is_empty())
        })
    });
    let reasoning: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::Reasoning {
                item_id,
                text,
                delta,
                completed,
                ..
            } => Some((item_id.as_str(), text.as_str(), *delta, *completed)),
            _ => None,
        })
        .collect();
    assert_eq!(
        reasoning,
        [
            ("pi-message-1:thinking-0", "No newline yet", true, false),
            (
                "pi-message-1:thinking-0",
                "Native block finished",
                false,
                true
            ),
            ("pi-message-1:thinking-2", "Retain this text", true, false),
            ("pi-message-1:thinking-2", "", true, true),
        ]
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
    );
    assert_eq!(channel.active_turn_key(), Some("turn"));
    space.release("allow-reasoning-snapshot");
    let snapshots = collect_until(&mut channel, |events| {
        events.iter().any(|event| {
            matches!(event,
        ChannelEvent::AssistantText { text, delta: false, .. } if text == "Answer")
        })
    });
    let reasoning: Vec<_> = snapshots
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::Reasoning {
                item_id,
                text,
                delta,
                completed,
                ..
            } => Some((item_id.as_str(), text.as_str(), *delta, *completed)),
            _ => None,
        })
        .collect();
    assert_eq!(
        reasoning,
        [
            (
                "pi-message-1:thinking-0",
                "Authoritative correction",
                false,
                true
            ),
            ("pi-message-1:thinking-4", "Snapshot only", false, true),
        ]
    );
    assert!(
        !snapshots
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
    );
    assert!(
        events
            .iter()
            .chain(&snapshots)
            .all(|event| !matches!(event, ChannelEvent::Diagnostic { .. }))
    );
    space.release("allow-settled");
    assert_eq!(outcome(&ended(&mut channel)), ChannelTurnOutcome::Completed);
    shutdown(&mut channel);
}

#[test]
fn pi_known_assistant_lifecycle_hints_are_ignored_without_diagnostics() {
    let space = Space::new();
    let mut channel = spawn(space.plan("assistant-lifecycle"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = ended(&mut channel);
    assert!(!events.iter().any(|event| matches!(
        event,
        ChannelEvent::Diagnostic { .. }
            | ChannelEvent::Reasoning { .. }
            | ChannelEvent::ToolObserved { .. }
    )));
    assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
    assert_eq!(
        final_results(&events),
        [(ChannelTurnOutcome::Completed, Some("Known answer".into()))]
    );
    shutdown(&mut channel);
}

#[test]
fn pi_turn_usage_reports_the_turn_cost_only_when_upstream_supplies_valid_numbers() {
    for (behavior, cost) in [
        ("usage-positive", Some(0.017)),
        ("usage-zero", Some(0.0)),
        ("usage-unpriced", None),
        ("usage-priced-zero", Some(0.0)),
        ("usage-negative", None),
        ("usage-string", None),
        ("usage-missing", None),
    ] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        ready(&mut channel);
        channel.send_turn("turn", "input").unwrap();
        let events = ended(&mut channel);
        let usage = events
            .iter()
            .find_map(|event| match event {
                ChannelEvent::TurnEnded {
                    usage: Some(usage), ..
                } => Some(usage),
                _ => None,
            })
            .unwrap();
        assert_eq!(usage["input"], 7);
        assert_eq!(usage["output"], 3);
        assert_eq!(usage["totalTokens"], 10);
        assert_eq!(usage["cost_usd"].as_f64(), cost, "{behavior}");
        assert_eq!(
            usage["cost_source"],
            if cost.is_some() { "native" } else { "unknown" }
        );
        assert_eq!(usage["source"], "upstream");
        assert_eq!(usage["scope"], "turn_total");
        assert_eq!(usage["input_includes_cache"], false);
        assert!(usage.get("cost").is_none());
        assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
        shutdown(&mut channel);
    }
}

#[test]
fn pi_handshake_reports_only_the_bounded_model_id_and_provider() {
    for (behavior, model, provider) in [
        ("", None, None),
        ("model", Some("claude-opus-5-5"), Some("magpie")),
        ("bad-model", None, None),
    ] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        assert_eq!(channel.native_model(), None, "{behavior}");
        ready(&mut channel);
        let report = channel.native_model().unwrap();
        assert_eq!(report.model.as_deref(), model, "{behavior}");
        assert_eq!(report.provider.as_deref(), provider, "{behavior}");
        assert!(!format!("{report:?}").contains(SECRET));
        shutdown(&mut channel);
    }
}

#[test]
fn pi_turn_usage_sums_each_assistant_message_once_across_tool_calls() {
    // Two model calls around one tool; each `agent_end` repeats the latest
    // message and must not be counted again.
    let space = Space::new();
    let mut channel = spawn(space.plan("tools"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = ended(&mut channel);
    let usage = events
        .iter()
        .find_map(|event| match event {
            ChannelEvent::TurnEnded {
                usage: Some(usage), ..
            } => Some(usage),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        usage,
        &json!({"input":14,"output":6,"totalTokens":20,"usage_snapshot":true,"cost_incomplete":true,
            "token_incomplete":false,"source":"upstream","cost_source":"unknown","scope":"turn_total",
            "token_coverage":"assistant_messages","input_includes_cache":false})
    );
    shutdown(&mut channel);
}

#[test]
fn pi_reasoning_before_prompt_ack_waits_for_attribution() {
    let space = Space::new();
    let mut channel = spawn(space.plan("thinking-before-ack"));
    ready(&mut channel);
    let write = channel.send_turn("turn", "input").unwrap();
    let events = collect_until(&mut channel, |events| {
        events.iter().any(|event| {
            matches!(event,
        ChannelEvent::WriteCompleted { write_id, .. } if *write_id == write)
        })
    });
    assert!(!events.iter().any(|event| matches!(
        event,
        ChannelEvent::Reasoning { .. } | ChannelEvent::InputAccepted { .. }
    )));
    space.release("allow-prompt");
    let events = ended(&mut channel);
    let accepted = events
        .iter()
        .position(|event| matches!(event, ChannelEvent::InputAccepted { .. }))
        .unwrap();
    let reasoning = events
        .iter()
        .position(|event| matches!(event, ChannelEvent::Reasoning { .. }))
        .unwrap();
    assert!(accepted < reasoning);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event,
        ChannelEvent::Reasoning { text, .. } if text == "Early thought"))
            .count(),
        2
    );
    assert_eq!(
        final_results(&events),
        [(ChannelTurnOutcome::Completed, Some("Answer".into()))]
    );
    shutdown(&mut channel);
}

#[test]
fn pi_reasoning_rejects_malformed_events_and_drops_redacted_blocks() {
    for behavior in [
        "thinking-malformed-index",
        "thinking-malformed-text",
        "thinking-malformed-snapshot",
    ] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        ready(&mut channel);
        channel.send_turn("turn", "input").unwrap();
        let events = ended(&mut channel);
        assert!(has(&events, "pi_reasoning_malformed"));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ChannelEvent::Reasoning { .. }))
        );
        assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
        assert_eq!(outcome(&events), ChannelTurnOutcome::Completed);
        assert_eq!(
            final_results(&events),
            [(
                ChannelTurnOutcome::Completed,
                Some("Answer after malformed thought".into())
            )]
        );
        shutdown(&mut channel);
    }
    let space = Space::new();
    let mut channel = spawn(space.plan("thinking-redacted"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = ended(&mut channel);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::Reasoning { .. }))
    );
    assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
    assert_eq!(
        final_results(&events),
        [(ChannelTurnOutcome::Completed, Some("Visible answer".into()))]
    );
    shutdown(&mut channel);
}

#[test]
fn pi_result_overflow_does_not_erase_the_authoritative_display_snapshot() {
    let space = Space::new();
    let mut channel = spawn(space.plan("result-overflow"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut events = vec![];
    while !events
        .iter()
        .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
    {
        assert!(Instant::now() < deadline, "result overflow timed out");
        events.extend(channel.poll(128, Duration::from_millis(50)));
    }
    assert_eq!(outcome(&events), ChannelTurnOutcome::Completed);
    assert_eq!(
        final_results(&events),
        [(ChannelTurnOutcome::Completed, None)]
    );
    assert!(has(&events, "pi_final_result_too_large"));
    assert!(has(&events, "pi_text_snapshot_unavailable"));
    let streamed_bytes: usize = events
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::AssistantText {
                text, delta: true, ..
            } => Some(text.len()),
            _ => None,
        })
        .sum();
    assert_eq!(streamed_bytes, 65 * 128 * 1024);
    let snapshots: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::AssistantText {
                text, delta: false, ..
            } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(snapshots, ["Authoritative short answer"]);
    shutdown(&mut channel);
}

#[test]
fn pi_tool_lifecycles_keep_snapshots_duration_and_only_post_tool_final_text() {
    for behavior in ["tools", "tool-error"] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        ready(&mut channel);
        channel.send_turn("turn", "input").unwrap();
        let events = ended(&mut channel);
        assert!(
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::ToolObserved {
            item_id, name, completed:false, payload, ..
        } if item_id=="call-1" && name=="read" && payload.to_string().contains("file.txt")))
        );
        assert!(
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::ToolObserved {
            item_id, completed:true, duration_ms:Some(17), ..
        } if item_id=="call-1"))
        );
        for text in ["partial output", "complete output"] {
            assert!(
                events
                    .iter()
                    .any(|event| matches!(event, ChannelEvent::ToolOutput {
                item_id, text:actual, delta:false, ..
            } if item_id=="call-1" && actual==text))
            );
        }
        assert_eq!(
            final_results(&events),
            [(ChannelTurnOutcome::Completed, Some("After tool".into()))]
        );
        shutdown(&mut channel);
    }
}

#[test]
fn pi_last_tool_event_discards_earlier_text_and_empty_answers_are_none() {
    for behavior in ["tool-after-text", "empty"] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        ready(&mut channel);
        channel.send_turn("turn", "input").unwrap();
        let events = ended(&mut channel);
        assert_eq!(outcome(&events), ChannelTurnOutcome::Completed);
        assert_eq!(
            final_results(&events),
            [(ChannelTurnOutcome::Completed, None)]
        );
        shutdown(&mut channel);
    }
}

#[test]
fn pi_abort_requests_do_not_end_the_turn_until_settlement_evidence() {
    let space = Space::new();
    let mut channel = spawn(space.plan("abort-gated"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    collect_until(&mut channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::InputAccepted { .. }))
    });
    assert_eq!(channel.interrupt("other"), Err(ChannelError::TurnNotActive));
    let write = channel.interrupt("turn").unwrap();
    let events = collect_until(&mut channel, |events| {
        events.iter().any(|event| {
            matches!(event,
        ChannelEvent::WriteCompleted { write_id, .. } if *write_id==write)
        })
    });
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
    );
    assert!(
        !channel
            .poll(128, Duration::from_millis(20))
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
    );
    assert_eq!(channel.active_turn_key(), Some("turn"));
    space.release("allow-settled");
    let events = ended(&mut channel);
    assert_eq!(outcome(&events), ChannelTurnOutcome::Interrupted);
    assert_eq!(space.recorded("pi-abort.json").unwrap()["type"], "abort");
    shutdown(&mut channel);
}

/// HOST_CONTRACTS §7: a run that settles with an error after the Lab abort
/// request was stopped by that request; the same error without one fails.
#[test]
fn pi_error_settlement_after_an_abort_request_is_an_interruption() {
    let space = Space::new();
    let mut channel = spawn(space.plan("abort-error"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    collect_until(&mut channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::InputAccepted { .. }))
    });
    channel.interrupt("turn").unwrap();
    let events = ended(&mut channel);
    assert_eq!(outcome(&events), ChannelTurnOutcome::Interrupted);
    assert_eq!(space.recorded("pi-abort.json").unwrap()["type"], "abort");
    shutdown(&mut channel);
}

#[test]
fn pi_prompt_rejection_handled_and_unexpected_queue_do_not_hang_or_start_a_turn() {
    for (behavior, code, accepted) in [
        ("rejected", "pi_prompt_rejected", false),
        ("handled", "pi_prompt_handled_without_run", true),
        ("queued", "pi_prompt_queued_unexpected", false),
    ] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        ready(&mut channel);
        channel.send_turn("turn", "input").unwrap();
        let events = ended(&mut channel);
        assert!(has(&events, code), "{behavior}: {events:?}");
        assert_eq!(outcome(&events), ChannelTurnOutcome::Failed);
        assert_eq!(
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::InputAccepted { .. })),
            accepted
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ChannelEvent::TurnStarted { .. }))
        );
        assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
        if behavior != "rejected" {
            if behavior == "handled" {
                assert!(has(&events, "pi_pre_prompt_events_unassociated"));
            }
            assert!(!channel.is_ready());
            assert_eq!(
                channel.send_turn("another", "input"),
                Err(ChannelError::NeedsReconciliation)
            );
            let mut late =
                collect_until(&mut channel, |_| space.recorded("pi-abort.json").is_some());
            assert_eq!(space.recorded("pi-abort.json").unwrap()["type"], "abort");
            late.extend(shutdown(&mut channel));
            assert!(!late.iter().any(|event| matches!(
                event,
                ChannelEvent::InputAccepted { .. }
                    | ChannelEvent::TurnStarted { .. }
                    | ChannelEvent::TurnEnded { .. }
                    | ChannelEvent::FinalResult { .. }
            )));
            assert!(late.iter().all(|event| !visible(event).contains(SECRET)));
        } else {
            shutdown(&mut channel);
        }
    }
}

#[test]
fn pi_authoritative_last_stop_reason_wins_over_earlier_retry_errors() {
    for (behavior, expected) in [
        ("error", ChannelTurnOutcome::Failed),
        ("length", ChannelTurnOutcome::Failed),
        ("pending", ChannelTurnOutcome::Failed),
        ("deferred", ChannelTurnOutcome::Failed),
        ("aborted", ChannelTurnOutcome::Interrupted),
        ("retry", ChannelTurnOutcome::Completed),
    ] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        ready(&mut channel);
        channel.send_turn("turn", "input").unwrap();
        let events = ended(&mut channel);
        assert_eq!(outcome(&events), expected, "{behavior}: {events:?}");
        assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
        shutdown(&mut channel);
    }
}

#[test]
fn pi_lf_framing_keeps_unicode_line_and_paragraph_separators_inside_text() {
    let space = Space::new();
    let mut channel = spawn(space.plan("unicode"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = ended(&mut channel);
    assert_eq!(
        final_results(&events),
        [(
            ChannelTurnOutcome::Completed,
            Some("left\u{2028}right\u{2029}end".into())
        )]
    );
    assert!(!has(&events, "native_output_unreadable"));
    shutdown(&mut channel);
}

#[test]
fn pi_long_turn_aggregate_keeps_result_and_waits_for_settlement() {
    let space = Space::new();
    let mut channel = spawn(space.plan("large-agent-end"));
    ready(&mut channel);
    channel
        .send_turn("turn", "inspect the figures and submit the report")
        .unwrap();
    let mut events = collect_until(&mut channel, |events| {
        events.iter().any(|event| {
            matches!(event,
            ChannelEvent::AssistantText { text, delta: false, .. }
                if text == "Report submitted; figures are registered.")
        })
    });
    assert!(!events.iter().any(|event| matches!(
        event,
        ChannelEvent::TurnEnded { .. } | ChannelEvent::FinalResult { .. }
    )));
    assert_eq!(channel.active_turn_key(), Some("turn"));
    space.release("allow-settled");
    events.extend(ended(&mut channel));
    shutdown(&mut channel);
    assert_eq!(
        outcome(&events),
        ChannelTurnOutcome::Completed,
        "{events:?}"
    );
    assert_eq!(
        final_results(&events),
        [(
            ChannelTurnOutcome::Completed,
            Some("Report submitted; figures are registered.".into())
        )]
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event,
                ChannelEvent::ToolObserved {
                    completed: true,
                    ..
                }
            ))
            .count(),
        9
    );
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::TurnEnded { usage: Some(usage), .. } if usage["totalTokens"] == 10)));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnError { .. }))
    );
    assert!(!has(&events, "native_output_unreadable"));
}

#[test]
fn pi_long_turn_aggregate_preserves_the_last_assistant_stop_and_error() {
    let error = pi_failure("large-agent-end-error");
    assert_eq!(error.code, "pi_stop_error");
    assert_eq!(
        error.message.as_deref(),
        Some("Provider failed after the last message snapshot")
    );
    assert_eq!(
        pi_failure("large-agent-end-missing-stop").code,
        "pi_stop_missing"
    );
}

#[test]
fn pi_illegal_frames_and_unowned_response_ids_only_emit_fixed_diagnostics() {
    for (behavior, code) in [
        ("malformed", "native_output_unreadable"),
        ("oversized", "native_output_unreadable"),
        ("unknown-id", "pi_unexpected_response"),
        ("wrong-command", "pi_protocol_error"),
        ("legacy", "pi_protocol_error"),
    ] {
        let space = Space::new();
        let mut plan = space.plan(behavior);
        if behavior == "oversized" {
            plan.limits.max_frame_bytes = 4096;
        }
        let mut channel = spawn(plan);
        ready(&mut channel);
        channel.send_turn("turn", "input").unwrap();
        let events = collect_until(&mut channel, |events| has(events, code));
        assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
        assert_eq!(
            channel.send_turn("another", "input"),
            Err(ChannelError::NeedsReconciliation)
        );
        let late = shutdown(&mut channel);
        if behavior == "legacy" {
            assert!(!events.iter().chain(&late).any(|event| matches!(
                event,
                ChannelEvent::InputAccepted { .. } | ChannelEvent::TurnStarted { .. }
            )));
        }
    }
}

#[test]
fn pi_unknown_events_are_visible_as_diagnostics_without_unreviewed_payloads() {
    let space = Space::new();
    let mut channel = spawn(space.plan("unknown"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = ended(&mut channel);
    assert!(has(&events, "pi_unknown_event"));
    assert!(has(&events, "pi_assistant_event_unassociated"));
    assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
    assert_eq!(outcome(&events), ChannelTurnOutcome::Completed);
    shutdown(&mut channel);
}

#[test]
fn pi_extension_ui_notifications_do_not_reply_abort_or_interrupt_turns() {
    let space = Space::new();
    let mut channel = spawn(space.plan("ui-notifications"));
    ready(&mut channel);
    for (index, turn) in [(1, "first"), (2, "second")] {
        channel.send_turn(turn, "input").unwrap();
        let result = format!("Answer {index}");
        let mut events = collect_until(&mut channel, |events| {
            events.iter().any(|event| {
                matches!(event,
                ChannelEvent::AssistantText { text, delta:false, .. } if text == &result)
            })
        });
        assert!(!events.iter().any(|event| matches!(
            event,
            ChannelEvent::TurnEnded { .. } | ChannelEvent::FinalResult { .. }
        )));
        assert_eq!(channel.active_turn_key(), Some(turn));
        space.release(&format!("allow-settled-{index}"));
        events.extend(ended(&mut channel));
        assert_eq!(outcome(&events), ChannelTurnOutcome::Completed);
        assert_eq!(
            final_results(&events),
            [(ChannelTurnOutcome::Completed, Some(result))]
        );
        assert_eq!(
            events
                .iter()
                .filter_map(|event| match event {
                    ChannelEvent::Diagnostic { code } => Some(*code),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            ["pi_extension_ui_notification_dropped"]
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ChannelEvent::PermissionRequested { .. }))
        );
        assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
        assert!(channel.is_ready());
        assert!(channel.active_turn_key().is_none());
    }
    shutdown(&mut channel);
    assert_eq!(
        space.commands(),
        ["get_state", "get_commands", "prompt", "prompt"]
    );
    assert!(space.recorded("pi-ui-response.json").is_none());
    assert!(space.recorded("pi-abort.json").is_none());
}

#[test]
fn pi_extension_ui_requests_are_cancelled_not_approved_or_exposed_as_permissions() {
    for behavior in ["ui", "ui-unknown"] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        ready(&mut channel);
        channel.send_turn("turn", "input").unwrap();
        let events = ended(&mut channel);
        assert!(has(&events, "pi_extension_ui_rejected"));
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ChannelEvent::PermissionRequested { .. }))
        );
        assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
        assert_eq!(outcome(&events), ChannelTurnOutcome::Interrupted);
        assert_eq!(
            channel.answer_permission("ui-1", ChannelPermissionDecision::AllowOnce),
            Err(ChannelError::UnknownPermission)
        );
        shutdown(&mut channel);
        assert_eq!(
            space.recorded("pi-ui-response.json").unwrap(),
            json!({"type":"extension_ui_response","id":"ui-2","cancelled":true})
        );
        assert_eq!(
            space.commands(),
            [
                "get_state",
                "get_commands",
                "prompt",
                "extension_ui_response",
                "abort",
                "extension_ui_response"
            ]
        );
    }
}

#[test]
fn pi_ask_user_question_waits_for_a_real_answer_instead_of_fabricating_a_decline() {
    let space = Space::new();
    let mut channel = spawn(space.plan("question-select"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = collect_until(&mut channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::QuestionRequested { .. }))
    });
    assert!(
        !has(&events, "pi_extension_ui_rejected"),
        "a user decision is not an unsupported permission"
    );
    assert!(
        space.recorded("pi-ui-response.json").is_none(),
        "the user has not answered"
    );
    assert_eq!(channel.active_turn_key(), Some("turn"));
    shutdown(&mut channel);
}

fn question_event(channel: &mut SessionChannel, id: &str) -> Vec<ChannelEvent> {
    collect_until(channel, |events| {
        events.iter().any(|event| {
            matches!(event,
        ChannelEvent::QuestionRequested { request_id, .. } if request_id == id)
        })
    })
}

#[test]
fn pi_native_question_answer_resumes_exact_request_with_original_option() {
    let space = Space::new();
    let mut channel = spawn(space.plan("question-select"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = question_event(&mut channel, "question-1");
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::QuestionRequested {
        turn_key, question, input: ChannelQuestionInput::Select { options }, ..
    } if turn_key == "turn" && question == "[重试决策] 是否重试同一任务？" && options.len() == 3))
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::PermissionRequested { .. }))
    );
    assert_eq!(
        channel.answer_permission("question-1", ChannelPermissionDecision::AllowOnce),
        Err(ChannelError::UnknownPermission)
    );
    assert_eq!(
        channel.answer_question("question-1", ChannelQuestionAnswer::Select(3)),
        Err(ChannelError::InvalidInput)
    );
    assert_eq!(
        channel.answer_question("question-1", ChannelQuestionAnswer::Text("1".into())),
        Err(ChannelError::InvalidInput)
    );
    let write = channel
        .answer_question("question-1", ChannelQuestionAnswer::Select(1))
        .unwrap();
    assert_eq!(
        channel.answer_question("question-1", ChannelQuestionAnswer::Select(0)),
        Err(ChannelError::UnknownQuestion)
    );
    let mut events = ended(&mut channel);
    events.extend(collect_until(&mut channel, |_| {
        space.recorded("pi-ui-response.json").is_some()
    }));
    assert_eq!(outcome(&events), ChannelTurnOutcome::Completed);
    // The writer receipt can trail the terminal frame; drain shutdown too.
    events.extend(shutdown(&mut channel));
    assert!(events.iter().any(|event| matches!(event, ChannelEvent::WriteCompleted { write_id, turn_key: Some(turn), .. } if *write_id == write && turn == "turn")));
    assert!(events.iter().any(|event| matches!(event, ChannelEvent::QuestionClosed { request_id, .. } if request_id == "question-1")));
    assert_eq!(
        space.recorded("pi-ui-response.json").unwrap(),
        json!({"type":"extension_ui_response","id":"question-1","value":"2. 不重试 — 如实结束"})
    );
    assert_eq!(
        space.commands(),
        [
            "get_state",
            "get_commands",
            "prompt",
            "extension_ui_response"
        ]
    );
}

#[test]
fn pi_native_free_text_empty_selection_and_explicit_cancel_are_not_inferred() {
    for answer in [
        ChannelQuestionAnswer::Text("  1,3\n自己的说明  ".into()),
        ChannelQuestionAnswer::Text(String::new()),
        ChannelQuestionAnswer::Cancel,
    ] {
        let space = Space::new();
        let mut channel = spawn(space.plan("question-input"));
        ready(&mut channel);
        channel.send_turn("turn", "input").unwrap();
        question_event(&mut channel, "question-1");
        assert_eq!(
            channel.answer_question("question-1", ChannelQuestionAnswer::Select(0)),
            Err(ChannelError::InvalidInput)
        );
        channel
            .answer_question("question-1", answer.clone())
            .unwrap();
        assert_eq!(outcome(&ended(&mut channel)), ChannelTurnOutcome::Completed);
        shutdown(&mut channel);
        let response = space.recorded("pi-ui-response.json").unwrap();
        match answer {
            ChannelQuestionAnswer::Text(text) => assert_eq!(response["value"], text),
            ChannelQuestionAnswer::Cancel => assert_eq!(
                response,
                json!({"type":"extension_ui_response","id":"question-1","cancelled":true})
            ),
            _ => unreachable!(),
        }
    }
}

#[test]
fn pi_native_question_sequence_keeps_multiple_questions_in_the_same_turn() {
    let space = Space::new();
    let mut channel = spawn(space.plan("question-sequence"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    question_event(&mut channel, "question-1");
    channel
        .answer_question("question-1", ChannelQuestionAnswer::Select(2))
        .unwrap();
    question_event(&mut channel, "question-2");
    channel
        .answer_question(
            "question-2",
            ChannelQuestionAnswer::Text("自己的答案".into()),
        )
        .unwrap();
    question_event(&mut channel, "question-3");
    assert_eq!(channel.active_turn_key(), Some("turn"));
    channel
        .answer_question("question-3", ChannelQuestionAnswer::Text("1,3".into()))
        .unwrap();
    let events = ended(&mut channel);
    assert_eq!(outcome(&events), ChannelTurnOutcome::Completed);
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ChannelEvent::QuestionClosed { .. }))
            .count(),
        3
    );
    shutdown(&mut channel);
    assert_eq!(
        space.commands(),
        [
            "get_state",
            "get_commands",
            "prompt",
            "extension_ui_response",
            "extension_ui_response",
            "extension_ui_response"
        ]
    );
}

#[test]
fn stopping_a_pi_question_aborts_before_releasing_dialog_and_blocks_late_answers() {
    let space = Space::new();
    let mut channel = spawn(space.plan("question-select"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    question_event(&mut channel, "question-1");
    channel.interrupt("turn").unwrap();
    assert_eq!(
        channel.answer_question("question-1", ChannelQuestionAnswer::Select(0)),
        Err(ChannelError::TurnNotActive)
    );
    let events = ended(&mut channel);
    assert_eq!(outcome(&events), ChannelTurnOutcome::Interrupted);
    shutdown(&mut channel);
    assert_eq!(
        space.commands(),
        [
            "get_state",
            "get_commands",
            "prompt",
            "abort",
            "extension_ui_response"
        ]
    );
    assert_eq!(
        space.recorded("pi-ui-response.json").unwrap()["cancelled"],
        true
    );
}

#[test]
fn unsupported_pi_question_shapes_do_not_fabricate_user_declines() {
    for behavior in [
        "question-malformed",
        "question-timeout",
        "question-secret",
        "question-duplicate",
    ] {
        let space = Space::new();
        let mut plan = space.plan(behavior);
        plan.environment = vec![("SYNTHETIC_SECRET".into(), ENV_SECRET.into())];
        let mut channel = spawn(plan);
        ready(&mut channel);
        channel.send_turn("turn", "input").unwrap();
        let events = collect_until(&mut channel, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::QuestionUnsupported { .. }))
        });
        assert!(!channel.is_ready());
        assert!(
            events
                .iter()
                .all(|event| !visible(event).contains(ENV_SECRET))
        );
        assert!(space.recorded("pi-ui-response.json").is_none());
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
        );
        shutdown(&mut channel);
        assert!(space.recorded("pi-ui-response.json").is_none());
    }
}

#[test]
fn pi_unknown_ui_methods_without_a_valid_id_fault_without_replying() {
    for behavior in ["ui-missing-id", "ui-invalid-id"] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        ready(&mut channel);
        channel.send_turn("turn", "input").unwrap();
        let events = ended(&mut channel);
        assert!(has(&events, "pi_extension_ui_rejected"));
        assert!(has(&events, "pi_protocol_error"));
        assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
        assert_eq!(outcome(&events), ChannelTurnOutcome::Interrupted);
        assert_eq!(
            channel.send_turn("another", "input"),
            Err(ChannelError::NeedsReconciliation)
        );
        shutdown(&mut channel);
        assert!(space.recorded("pi-ui-response.json").is_none());
        assert_eq!(
            space.commands(),
            ["get_state", "get_commands", "prompt", "abort"]
        );
    }
}

#[test]
fn pi_process_exit_without_settlement_is_not_a_turn_end_and_reaps_descendants() {
    for behavior in ["exit", "exit-orphan"] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        ready(&mut channel);
        channel.send_turn("turn", "input").unwrap();
        let events = collect_until(&mut channel, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::ProcessExited(_)))
        });
        assert!(!events.iter().any(|event| matches!(
            event,
            ChannelEvent::TurnEnded { .. } | ChannelEvent::FinalResult { .. }
        )));
        assert_eq!(channel.active_turn_key(), Some("turn"));
        assert!(!channel.is_ready());
        shutdown(&mut channel);
    }
}

#[test]
fn pi_shutdown_reaps_a_peer_and_descendant_that_ignore_stdin_closure() {
    let space = Space::new();
    let mut channel = spawn(space.plan("stubborn"));
    ready(&mut channel);
    let started = Instant::now();
    let events = shutdown(&mut channel);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::ProcessExited(exit) if !exit.success))
    );
    assert!(!channel.is_ready());
}

#[test]
fn pi_launch_arguments_identity_and_summary_options_are_trusted_and_validated() {
    let space = Space::new();
    let base = space.plan("normal");
    assert_eq!(base.runtime.name(), "pi-rpc");
    let detail = match &base.runtime {
        ChannelRuntime::PiRpc(launch) => format!("{launch:?}"),
        _ => unreachable!(),
    };
    assert!(
        !detail.contains(UUID) && !detail.contains("lab-extension") && !detail.contains("private")
    );
    let invalid: [fn(&mut ChannelLaunch); 18] = [
        |plan| pi(plan).native_session = NativeSessionId::new("not-uuid").unwrap(),
        |plan| pi(plan).handshake_timeout = Duration::ZERO,
        |plan| pi(plan).extension_file = PathBuf::from("relative-extension.ts"),
        |plan| plan.resume_native = Some(NativeSessionId::new(OTHER_UUID).unwrap()),
        |plan| plan.arguments[5] = OsString::from(OTHER_UUID),
        |plan| pi(plan).model = Some("not-in-argv".into()),
        |plan| pi(plan).summary_only = true,
        |plan| {
            plan.codex_thread_options.insert("model".into(), json!("x"));
        },
        |plan| {
            plan.arguments
                .extend([OsString::from("--resume"), OsString::from("latest")])
        },
        |plan| plan.arguments.push(OsString::from("--fork")),
        |plan| plan.arguments.push(OsString::from("--fork=external.jsonl")),
        |plan| plan.arguments.push(OsString::from("--no-session")),
        |plan| plan.arguments.push(OsString::from("--no-session=true")),
        |plan| {
            plan.arguments[2] = OsString::from("--mode=rpc");
            plan.arguments.remove(3);
        },
        |plan| {
            plan.arguments[4] = OsString::from(format!("--session-id={UUID}"));
            plan.arguments.remove(5);
        },
        |plan| {
            pi(plan).model = Some("fixture-model".into());
            plan.arguments.push(OsString::from("--model=fixture-model"));
        },
        |plan| {
            pi(plan).model = Some("fixture-model".into());
            plan.arguments
                .extend([OsString::from("-m"), OsString::from("fixture-model")]);
        },
        |plan| {
            pi(plan).model = Some("fixture-model".into());
            plan.arguments.push(OsString::from("-m=fixture-model"));
        },
    ];
    for (index, change) in invalid.into_iter().enumerate() {
        let mut plan = base.clone();
        change(&mut plan);
        assert!(
            matches!(
                SessionChannel::spawn(plan, &Permit),
                Err(ChannelError::InvalidLaunch)
            ),
            "invalid case {index}"
        );
    }
    assert!(space.commands().is_empty());
    let mut summary = base;
    pi(&mut summary).summary_only = true;
    pi(&mut summary).model = Some("fixture-model".into());
    summary.arguments.extend([
        OsString::from("--model"),
        OsString::from("fixture-model"),
        OsString::from("--no-tools"),
        OsString::from("--no-mcp"),
    ]);
    let mut channel = spawn(summary);
    ready(&mut channel);
    shutdown(&mut channel);
}

#[test]
fn pi_existing_prismlab_mcp_name_blocks_launch_before_starting_a_process() {
    struct Deny;
    impl ChannelLaunchPolicy for Deny {
        fn authorize_channel(&self, _: &ChannelLaunch) -> Result<(), ChannelLaunchDenied> {
            Err(ChannelLaunchDenied)
        }
    }
    let space = Space::new();
    let mcp = space.work.join("mcp.json");
    std::fs::write(
        &mcp,
        json!({"mcpServers":{"prismlab":{"command":"user-owned","env":{"TOKEN":SECRET}}}})
            .to_string(),
    )
    .unwrap();
    let mut plan = space.plan("normal");
    pi(&mut plan).mcp_config_paths = vec![mcp.clone()];
    assert!(matches!(
        SessionChannel::spawn(plan.clone(), &Permit),
        Err(ChannelError::BridgeNameConflict)
    ));
    std::fs::write(&mcp, "{ malformed synthetic MCP content").unwrap();
    assert!(matches!(
        SessionChannel::spawn(plan, &Deny),
        Err(ChannelError::LaunchDenied)
    ));
    assert!(space.commands().is_empty());
}
/// A launch value with a JSON-escaped quote and URL-reserved characters.
const ENV_SECRET: &str = "pi\"env/7070+tok";

fn pi_failure(behavior: &str) -> prismlab_host::NativeTurnError {
    let space = Space::new();
    let mut plan = space.plan(behavior);
    plan.environment = vec![(
        OsString::from("SYNTHETIC_SECRET"),
        OsString::from(ENV_SECRET),
    )];
    let mut channel = spawn(plan);
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = ended(&mut channel);
    shutdown(&mut channel);
    assert_eq!(outcome(&events), ChannelTurnOutcome::Failed, "{behavior}");
    let end = events
        .iter()
        .position(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
        .unwrap();
    match &events[end - 1] {
        ChannelEvent::TurnError { turn_key, error } if turn_key == "turn" => {
            if let Some(message) = &error.message {
                assert!(!message.contains("7070"), "{behavior}: {message}");
            }
            error.clone()
        }
        other => panic!("{behavior}: TurnError must precede the end: {other:?}"),
    }
}

#[test]
fn pi_failures_report_the_error_message_else_stderr_else_the_stop_code() {
    use prismlab_host::{TurnErrorCategory, TurnErrorSource};
    let error = pi_failure("error-native");
    assert_eq!(
        (error.code, error.source, error.category),
        (
            "pi_stop_error",
            TurnErrorSource::Native,
            TurnErrorCategory::RateLimited
        )
    );
    assert_eq!(
        error.message.unwrap(),
        "429 Too Many Requests: rate limit exceeded for key [环境变量或凭据已隐藏]"
    );
    let error = pi_failure("error-stderr");
    assert_eq!(
        (error.code, error.source, error.category),
        (
            "pi_stop_error",
            TurnErrorSource::Stderr,
            TurnErrorCategory::UpstreamTransient
        )
    );
    assert_eq!(
        error.message.as_deref(),
        Some("Error: provider connection reset by peer")
    );
    let error = pi_failure("error-none");
    assert_eq!(
        (error.code, error.source, error.message),
        ("pi_stop_error", TurnErrorSource::None, None)
    );
    // The prompt rejection keeps its native error text.
    let error = pi_failure("rejected");
    assert_eq!(error.code, "pi_prompt_rejected");
    assert_eq!(error.source, TurnErrorSource::Native);
    for (behavior, code) in [
        ("length", "pi_stop_length"),
        ("pending", "pi_stop_incomplete"),
        ("handled", "pi_prompt_handled_without_run"),
        ("queued", "pi_prompt_queued_unexpected"),
    ] {
        assert_eq!(pi_failure(behavior).code, code, "{behavior}");
    }
}

#[test]
fn a_successful_retry_clears_the_earlier_pi_error() {
    let space = Space::new();
    let mut channel = spawn(space.plan("retry"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = ended(&mut channel);
    assert_eq!(outcome(&events), ChannelTurnOutcome::Completed);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnError { .. }))
    );
    shutdown(&mut channel);
}
