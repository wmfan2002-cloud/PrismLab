//! Generic ACP driver against the scripted `channel_fixture acp` peer.
use prismlab_domain::{InstanceId, NativeSessionId, SessionId};
use prismlab_host::{
    AcpLaunch, AcpMcpServer, AcpModelBinding, AcpResumeMethod, ChannelError, ChannelEvent,
    ChannelLaunch, ChannelLaunchDenied, ChannelLaunchPolicy, ChannelPermissionDecision,
    ChannelPlanStepStatus, ChannelRuntime, ChannelTurnOutcome, SessionChannel,
};
use prismlab_runtime::process::{ProcessLimits, WriteOutcome};
use serde_json::{Map, Value, json};
use std::{
    ffi::OsString,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

const SECRET: &str = "sk-fixture-secret-0001";
const BRIDGE_TOKEN: &str = "bridge-capability-token";
static SERIAL: AtomicU64 = AtomicU64::new(0);

/// (fixture behavior, expected diagnostic, launch adjustment)
type AcpCase = (&'static str, &'static str, fn(&mut AcpLaunch));
type PlanCase = (&'static str, &'static str, fn(&mut ChannelLaunch));

struct Space {
    root: PathBuf,
    work: PathBuf,
    private: PathBuf,
}

impl Space {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-acp-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let work = root.join("workspace");
        let private = root.join("private");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&private).unwrap();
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
        let mut launch = AcpLaunch::new("fixture-acp");
        launch.mcp_servers = vec![AcpMcpServer {
            name: "prismlab".into(),
            command: Self::fixture(),
            args: vec![],
            env: vec![
                (
                    "PRISMLAB_BRIDGE_URL".into(),
                    "http://127.0.0.1:9/api/bridge/v1".into(),
                ),
                ("PRISMLAB_BRIDGE_TOKEN".into(), BRIDGE_TOKEN.into()),
            ],
        }];
        ChannelLaunch {
            lab_session: SessionId::new("lab-session").unwrap(),
            attempt: "attempt-1".into(),
            instance: InstanceId::new("instance").unwrap(),
            runtime: ChannelRuntime::Acp(launch),
            runtime_version: "synthetic-fixture".into(),
            executable: Self::fixture(),
            arguments: vec![OsString::from("acp"), OsString::from(behavior)],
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
        plan.resume_native = Some(NativeSessionId::new("acp-resumed-1").unwrap());
        plan
    }

    fn recorded(&self, name: &str) -> Option<Value> {
        std::fs::read_to_string(self.work.join(name))
            .ok()
            .map(|text| serde_json::from_str(&text).unwrap())
    }

    fn methods(&self) -> Vec<String> {
        std::fs::read_to_string(self.work.join("acp-methods.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

impl Drop for Space {
    fn drop(&mut self) {
        assert_eq!(self.root.parent(), Some(std::env::temp_dir().as_path()));
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Permit;

#[test]
fn amp_confirms_local_permissions_then_mode_before_input_and_clears_latest() {
    for behavior in ["amp-local", "amp-ready", "amp-delayed"] {
        let space = Space::new();
        let mut plan = space.plan(behavior);
        plan.environment = vec![
            ("AMP_ACP_CONTINUE_LATEST".into(), "0".into()),
            ("AMP_ACP_TRANSPORT".into(), "cli".into()),
            ("AMP_CLI_PATH".into(), "".into()),
            ("PATH".into(), "".into()),
        ];
        acp(&mut plan).amp_session_options = true;
        acp(&mut plan).requested_model = Some("high".into());
        let mut channel = spawn(plan);
        assert!(matches!(
            channel.send_turn("early", "not sent"),
            Err(ChannelError::NotReady)
        ));
        if behavior == "amp-delayed" {
            let events = collect_until(&mut channel, |_| {
                space.recorded("amp-execution-environment.json").is_some()
            });
            assert!(!events.iter().any(|event| matches!(
                event,
                ChannelEvent::Ready { .. } | ChannelEvent::InputReady
            )));
            assert!(matches!(
                channel.send_turn("before-ack", "not sent"),
                Err(ChannelError::NotReady)
            ));
        }
        ready(&mut channel);
        assert_eq!(
            space.recorded("amp-environment.json"),
            Some(json!({"latest":"","transport":"sdk"}))
        );
        assert_eq!(
            space.recorded("amp-permission.json").is_some(),
            behavior != "amp-ready"
        );
        assert_eq!(
            space.recorded("amp-execution-environment.json").is_some(),
            behavior == "amp-delayed"
        );
        assert_eq!(
            space.recorded("amp-amp-mode.json").unwrap()["value"],
            "high"
        );
        assert_eq!(
            channel.native_model().unwrap().model,
            None,
            "Amp mode is not an observed model ID"
        );
        assert!(
            !space
                .methods()
                .iter()
                .any(|method| method == "session/prompt")
        );
        channel.send_turn("turn", "input").unwrap();
        assert_eq!(outcome(&ended(&mut channel)), ChannelTurnOutcome::Completed);
        shutdown(&mut channel);
    }
}

#[test]
fn amp_refusals_empty_acks_foreign_sessions_timeouts_and_regressions_never_send_input() {
    for (behavior, diagnostic) in [
        ("amp-unsupported", "acp_session_options_unsupported"),
        ("amp-rejected", "acp_session_options_rejected"),
        ("amp-wrong", "acp_session_options_unconfirmed"),
        ("amp-empty", "acp_session_options_unconfirmed"),
        ("amp-foreign", "acp_session_options_unconfirmed"),
        ("amp-notification-only", "acp_session_options_unconfirmed"),
        ("amp-silent", "acp_session_options_timeout"),
        ("amp-model-regresses", "acp_session_options_unconfirmed"),
    ] {
        let space = Space::new();
        let mut plan = space.plan(behavior);
        acp(&mut plan).amp_session_options = true;
        acp(&mut plan).requested_model = Some("high".into());
        if behavior == "amp-silent" {
            acp(&mut plan).handshake_timeout = Duration::from_secs(3);
        }
        let mut channel = spawn(plan);
        let events = diagnosed(&mut channel, diagnostic);
        assert!(
            !events.iter().any(|event| matches!(
                event,
                ChannelEvent::Ready { .. } | ChannelEvent::InputReady
            )),
            "{behavior}"
        );
        assert!(events.iter().any(
            |event| matches!(event, ChannelEvent::StartupFailed { code, .. } if *code == diagnostic)
        ));
        assert!(channel.send_turn("blocked", "never sent").is_err());
        assert!(
            !space
                .methods()
                .iter()
                .any(|method| method == "session/prompt")
        );
        assert!(!format!("{events:?}").contains(SECRET));
        shutdown(&mut channel);
    }
}

#[test]
fn amp_setup_rejects_unverified_resume_even_for_direct_callers() {
    let space = Space::new();
    let mut plan = space.resume("amp-ready");
    acp(&mut plan).amp_session_options = true;
    assert!(matches!(
        SessionChannel::spawn(plan, &Permit),
        Err(ChannelError::InvalidLaunch)
    ));
    assert!(space.methods().is_empty());
}

impl ChannelLaunchPolicy for Permit {
    fn authorize_channel(&self, _: &ChannelLaunch) -> Result<(), ChannelLaunchDenied> {
        Ok(())
    }
}

fn acp(plan: &mut ChannelLaunch) -> &mut AcpLaunch {
    match &mut plan.runtime {
        ChannelRuntime::Acp(launch) => launch,
        _ => unreachable!(),
    }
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

fn has(events: &[ChannelEvent], code: &str) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            ChannelEvent::Diagnostic { code: actual }
                | ChannelEvent::StartupFailed { code: actual, .. }
                if *actual == code
        )
    })
}

fn diagnosed(channel: &mut SessionChannel, code: &'static str) -> Vec<ChannelEvent> {
    collect_until(channel, |events| has(events, code))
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

fn requested(channel: &mut SessionChannel) -> (String, Vec<ChannelEvent>) {
    let events = collect_until(channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::PermissionRequested { .. }))
    });
    let id = events
        .iter()
        .find_map(|event| match event {
            ChannelEvent::PermissionRequested { request_id, .. } => Some(request_id.clone()),
            _ => None,
        })
        .unwrap();
    (id, events)
}

fn outcome(events: &[ChannelEvent]) -> ChannelTurnOutcome {
    events
        .iter()
        .find_map(|event| match event {
            ChannelEvent::TurnEnded { outcome, .. } => Some(*outcome),
            _ => None,
        })
        .expect("turn ended")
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

fn texts(events: &[ChannelEvent]) -> Vec<(String, String)> {
    events
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::AssistantText {
                message_id,
                text,
                delta: true,
                ..
            } => Some((message_id.clone(), text.clone())),
            _ => None,
        })
        .collect()
}

/// Every content-bearing field and every Debug rendering of an event.
fn visible(event: &ChannelEvent) -> String {
    let content = match event {
        ChannelEvent::AssistantText { text, .. }
        | ChannelEvent::ToolOutput { text, .. }
        | ChannelEvent::Reasoning { text, .. } => text.clone(),
        ChannelEvent::PlanUpdated { steps, .. } => {
            steps.iter().map(|step| step.text.as_str()).collect()
        }
        ChannelEvent::ToolObserved { payload, .. }
        | ChannelEvent::PermissionRequested { payload, .. }
        | ChannelEvent::Unassociated { payload } => payload.to_string(),
        ChannelEvent::FinalResult { result, .. } => result.clone().unwrap_or_default(),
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

fn spawn(plan: ChannelLaunch) -> SessionChannel {
    SessionChannel::spawn(plan, &Permit).unwrap()
}

#[test]
fn acp_handshake_offers_no_client_capabilities_and_injects_only_the_session_bridge() {
    let space = Space::new();
    let mut channel = spawn(space.plan(""));
    assert_eq!(
        channel.send_turn("early", "message"),
        Err(ChannelError::NotReady)
    );
    let events = ready(&mut channel);
    let input = events
        .iter()
        .position(|event| matches!(event, ChannelEvent::InputReady))
        .unwrap();
    let identity = events
        .iter()
        .position(|event| {
            matches!(event, ChannelEvent::Ready { native_session, resumed: false }
                if native_session.as_str() == "acp-session-1")
        })
        .unwrap();
    assert!(input < identity);
    assert_eq!(channel.native_session().unwrap().as_str(), "acp-session-1");
    // Session state before and after the response never enters the chat.
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::Unassociated { .. }))
    );
    let agent = channel.acp_agent().unwrap().clone();
    assert_eq!(agent.protocol_version, 1);
    assert!(agent.load_session && agent.prompt_image && agent.prompt_embedded_context);
    assert!(!agent.prompt_audio && agent.mcp_http && !agent.mcp_sse);
    assert_eq!(agent.auth_methods, ["fixture-login"]);
    assert_eq!(agent.agent_name.as_deref(), Some("fixture-acp"));
    assert_eq!(agent.agent_version.as_deref(), Some("1.2.3"));
    assert!(!format!("{agent:?}").contains(SECRET));

    let initialize = space.recorded("acp-initialize.json").unwrap();
    assert_eq!(initialize["protocolVersion"], 2);
    assert_eq!(
        initialize["clientCapabilities"],
        json!({"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false})
    );
    assert_eq!(initialize["clientInfo"]["name"], "prismlab");
    let session = space.recorded("acp-session.json").unwrap();
    assert_eq!(session["cwd"], space.work.to_str().unwrap());
    assert_eq!(
        session["mcpServers"],
        json!([{"name":"prismlab","command":Space::fixture().to_str().unwrap(),"args":[],
            "env":[{"name":"PRISMLAB_BRIDGE_URL","value":"http://127.0.0.1:9/api/bridge/v1"},
                {"name":"PRISMLAB_BRIDGE_TOKEN","value":BRIDGE_TOKEN}]}])
    );

    for (index, key) in ["first", "second"].into_iter().enumerate() {
        let write = channel.send_turn(key, "synthetic input").unwrap();
        assert_eq!(
            channel.send_turn("overlap", "no"),
            Err(ChannelError::TurnActive)
        );
        let events = ended(&mut channel);
        let accepted = events
            .iter()
            .position(|event| matches!(event, ChannelEvent::InputAccepted { turn_key, native_turn: None } if turn_key == key))
            .unwrap();
        let started = events
            .iter()
            .position(|event| matches!(event, ChannelEvent::TurnStarted { turn_key, .. } if turn_key == key))
            .unwrap();
        let text = events
            .iter()
            .position(|event| matches!(event, ChannelEvent::AssistantText { .. }))
            .unwrap();
        assert!(accepted < started && started < text);
        let deltas = texts(&events);
        assert_eq!(deltas.len(), 2);
        assert_eq!(
            deltas[0].0, deltas[1].0,
            "one message per continuous segment"
        );
        assert_eq!(deltas[0].1, "Hello");
        assert!(events.iter().any(|event| matches!(event,
            ChannelEvent::WriteCompleted { write_id, turn_key: Some(turn), outcome: WriteOutcome::Written { .. } }
                if *write_id == write && turn == key)));
        let expected = format!("Hello {}", index + 1);
        assert_eq!(
            final_results(&events),
            [(ChannelTurnOutcome::Completed, Some(expected))]
        );
        let final_at = events
            .iter()
            .position(|event| matches!(event, ChannelEvent::FinalResult { .. }))
            .unwrap();
        let end = events
            .iter()
            .position(|event| matches!(event, ChannelEvent::TurnEnded { turn_key, outcome: ChannelTurnOutcome::Completed, usage: None } if turn_key == key))
            .unwrap();
        assert!(final_at < end);
        assert!(channel.active_turn_key().is_none() && channel.is_ready());
    }
    assert_eq!(
        channel.send_turn("first", "again"),
        Err(ChannelError::DuplicateTurn)
    );
    let events = shutdown(&mut channel);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::ProcessExited(exit) if exit.success))
    );
    let methods = space.methods();
    assert!(!methods.iter().any(|method| method == "authenticate"));
    assert!(!methods.iter().any(|method| method == "session/load"));
}

#[test]
fn acp_without_load_session_creates_new_sessions_but_never_resumes() {
    let space = Space::new();
    let mut channel = spawn(space.plan("no-load"));
    ready(&mut channel);
    assert!(!channel.acp_agent().unwrap().load_session);
    shutdown(&mut channel);

    let space = Space::new();
    let mut channel = spawn(space.resume("no-load"));
    let events = diagnosed(&mut channel, "acp_load_unsupported");
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::Ready { .. } | ChannelEvent::InputReady))
    );
    assert!(!channel.is_ready() && channel.native_session().is_none());
    assert_eq!(
        channel.send_turn("turn", "input"),
        Err(ChannelError::NeedsReconciliation)
    );
    shutdown(&mut channel);
    // Neither an exact load nor a silent replacement session was attempted.
    assert_eq!(space.methods(), ["initialize"]);
}

#[test]
fn acp_load_replay_is_never_surfaced_as_turn_events() {
    let space = Space::new();
    let mut channel = spawn(space.resume("replay"));
    let events = ready(&mut channel);
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::Ready { native_session, resumed: true } if native_session.as_str() == "acp-resumed-1")));
    let load = space.recorded("acp-load.json").unwrap();
    assert_eq!(load["sessionId"], "acp-resumed-1");
    assert_eq!(load["cwd"], space.work.to_str().unwrap());
    assert_eq!(load["mcpServers"][0]["name"], "prismlab");
    assert!(space.recorded("acp-session.json").is_none());
    channel.send_turn("after-resume", "continue").unwrap();
    let mut all = events;
    all.extend(ended(&mut channel));
    assert_eq!(
        final_results(&all),
        [(ChannelTurnOutcome::Completed, Some("Hello 1".into()))]
    );
    for event in &all {
        let shown = visible(event);
        for replayed in [
            "old question",
            "old replayed answer",
            "old-tool",
            "old thought",
            "late replayed",
        ] {
            assert!(!shown.contains(replayed), "{replayed} surfaced: {event:?}");
        }
        assert!(!matches!(
            event,
            ChannelEvent::ToolObserved { .. }
                | ChannelEvent::Reasoning { .. }
                | ChannelEvent::PlanUpdated { .. }
        ));
    }
    shutdown(&mut channel);
}

#[test]
fn acp_replay_for_another_session_over_budget_or_failed_load_fails_the_resume() {
    let cases: [AcpCase; 6] = [
        ("replay-foreign", "acp_replay_foreign_session", |_| {}),
        ("replay-flood", "acp_replay_budget_exceeded", |launch| {
            launch.replay.max_events = 3
        }),
        ("replay-flood", "acp_replay_budget_exceeded", |launch| {
            launch.replay.max_bytes = 200
        }),
        ("replay-silent", "acp_replay_timeout", |launch| {
            launch.replay.timeout = Duration::from_millis(300)
        }),
        ("load-error", "acp_resume_failed", |_| {}),
        ("load-auth", "acp_auth_required", |_| {}),
    ];
    for (behavior, code, adjust) in cases {
        let space = Space::new();
        let mut plan = space.resume(behavior);
        adjust(acp(&mut plan));
        let mut channel = spawn(plan);
        let events = diagnosed(&mut channel, code);
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event,
            ChannelEvent::StartupFailed { code: actual, .. } if *actual == code))
                .count(),
            1,
            "{behavior}: failed handshake must leave the starting state"
        );
        // A failed resume never becomes Ready and never shows history.
        let mut later = events.clone();
        later.extend(channel.poll(128, Duration::from_millis(300)));
        assert!(
            !later.iter().any(|event| matches!(
                event,
                ChannelEvent::Ready { .. } | ChannelEvent::AssistantText { .. }
            )),
            "{behavior}: {later:?}"
        );
        assert!(!later.iter().any(|event| visible(event).contains("history")));
        assert!(!channel.is_ready());
        assert_eq!(
            channel.send_turn("turn", "input"),
            Err(ChannelError::NeedsReconciliation)
        );
        shutdown(&mut channel);
    }
}

#[test]
fn acp_resume_record_must_exist_before_a_load_that_could_falsely_succeed() {
    let space = Space::new();
    let record = space.private.join("native-record.jsonl");
    let mut plan = space.resume("hermes-empty");
    acp(&mut plan).resume_record = Some(record.clone());
    let mut channel = spawn(plan.clone());
    diagnosed(&mut channel, "acp_resume_record_missing");
    assert!(!channel.is_ready());
    shutdown(&mut channel);
    assert!(space.recorded("acp-load.json").is_none());

    std::fs::write(&record, "{}\n").unwrap();
    let mut channel = spawn(plan);
    let events = ready(&mut channel);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::Ready { resumed: true, .. }))
    );
    shutdown(&mut channel);
    assert_eq!(
        space.recorded("acp-load.json").unwrap()["sessionId"],
        "acp-resumed-1"
    );
}

#[test]
fn acp_load_respects_standard_empty_success_but_known_false_success_is_unconfirmed() {
    for behavior in [
        "generic-empty",
        "hermes-state",
        "hermes-replay",
        "hermes-identity",
    ] {
        let space = Space::new();
        let mut channel = spawn(space.resume(behavior));
        assert!(ready(&mut channel).iter().any(|event| matches!(event,
            ChannelEvent::Ready { resumed: true, native_session } if native_session.as_str() == "acp-resumed-1")));
        assert!(!space.methods().iter().any(|method| method == "session/new"));
        shutdown(&mut channel);
    }
    for (behavior, code) in [
        ("hermes-empty", "acp_resume_unconfirmed"),
        ("hermes-advisory", "acp_resume_unconfirmed"),
        ("load-null", "acp_protocol_error"),
        ("load-array", "acp_protocol_error"),
        ("load-wrong-id", "acp_resume_session_mismatch"),
        ("load-not-found", "acp_resume_not_found"),
        ("load-error", "acp_resume_failed"),
    ] {
        let space = Space::new();
        let mut channel = spawn(space.resume(behavior));
        let events = diagnosed(&mut channel, code);
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ChannelEvent::Ready { .. }))
        );
        assert!(!channel.is_ready());
        assert_eq!(
            channel.send_turn("must-not-run", "input"),
            Err(ChannelError::NeedsReconciliation)
        );
        assert!(!space.methods().iter().any(|method| method == "session/new"));
        assert!(!format!("{events:?}").contains(SECRET));
        shutdown(&mut channel);
    }
}

#[test]
fn acp_multiple_once_choices_never_approve_or_answer_the_first_option() {
    let space = Space::new();
    let mut channel = spawn(space.plan("permission-multiple"));
    ready(&mut channel);
    channel.send_turn("choice-turn", "ask").unwrap();
    let events = ended(&mut channel);
    assert!(has(&events, "acp_permission_ambiguous_choices"));
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::QuestionUnsupported { turn_key } if turn_key == "choice-turn")));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::PermissionRequested { .. }))
    );
    assert_eq!(
        space.recorded("acp-permission-response.json").unwrap()["result"],
        json!({"outcome":{"outcome":"cancelled"}})
    );
    assert_eq!(outcome(&events), ChannelTurnOutcome::Interrupted);
    shutdown(&mut channel);
}

#[test]
fn acp_updates_map_to_text_tools_plans_and_a_final_result_after_the_last_tool() {
    let space = Space::new();
    let mut channel = spawn(space.plan("tools"));
    ready(&mut channel);
    channel.send_turn("tools", "use tools").unwrap();
    let events = collect_until(&mut channel, |events| {
        events.iter().any(|event| {
            matches!(event, ChannelEvent::Unassociated { payload } if payload["status"] == "failed")
        })
    });
    let deltas = texts(&events);
    assert_eq!(
        deltas
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>(),
        ["Let me check.", "Interim note.", "Final answer.", " Done."]
    );
    let ids: std::collections::BTreeSet<_> = deltas.iter().map(|(id, _)| id).collect();
    assert_eq!(ids.len(), 4, "tools and thoughts split message segments");
    assert_eq!(
        final_results(&events),
        [(
            ChannelTurnOutcome::Completed,
            Some("Final answer. Done.".into())
        )]
    );

    let observed = events
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::ToolObserved {
                turn_key,
                item_id,
                name,
                completed,
                payload,
                duration_ms,
            } => {
                assert_eq!(turn_key, "tools");
                assert!(duration_ms.is_none(), "ACP reports no duration");
                assert!(payload.get("_meta").is_none());
                Some((item_id.as_str(), name.as_str(), *completed, payload))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    let summary: Vec<_> = observed
        .iter()
        .map(|(id, name, completed, _)| (*id, *name, *completed))
        .collect();
    assert_eq!(
        summary,
        [
            ("tool-1", "execute", false),
            ("tool-1", "execute", false),
            ("tool-1", "execute", true),
            ("tool-2", "edit", false),
            ("tool-2", "edit", true),
            ("tool-3", "other", false),
        ]
    );
    let started = observed[0].3;
    assert_eq!(started["type"], "acp_tool_call");
    assert_eq!(started["title"], "Run echo");
    assert_eq!(started["rawInput"]["command"], "echo synthetic");
    assert_eq!(started["locations"][0]["path"], "D:/synthetic.txt");
    assert_eq!(observed[1].3["status"], "in_progress");
    assert_eq!(observed[2].3["status"], "completed");
    assert_eq!(observed[2].3["rawOutput"]["exitCode"], 0);
    assert_eq!(observed[4].3["status"], "failed");
    assert_eq!(observed[4].3["content"][0]["type"], "diff");
    let plans: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::PlanUpdated { turn_key, steps } => {
                assert_eq!(turn_key, "tools");
                Some(steps)
            }
            _ => None,
        })
        .collect();
    assert_eq!(plans.len(), 1, "plans have one dedicated event per update");
    assert_eq!(plans[0][1].text, "Step two");
    assert_eq!(plans[0][1].status, ChannelPlanStepStatus::InProgress);
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::Reasoning { turn_key, text, delta: true, .. }
            if turn_key == "tools" && text == "private reasoning")));
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::ToolOutput { item_id, name, text, delta: false, .. }
            if item_id == "tool-1" && name == "execute" && text == "synthetic output")));
    let retained: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::Unassociated { payload } => Some(payload),
            _ => None,
        })
        .collect();
    assert!(
        !retained
            .iter()
            .any(|payload| payload["sessionUpdate"] == "agent_thought_chunk")
    );
    assert!(
        !retained
            .iter()
            .any(|payload| payload["sessionUpdate"] == "notice")
    );
    assert!(
        retained
            .iter()
            .any(|payload| payload["content"]["type"] == "image")
    );
    assert!(
        retained
            .iter()
            .any(|payload| payload["content"]["text"] == "after end")
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::AssistantText { text, .. } if text.contains("reasoning") || text == "after end"))
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event,
                ChannelEvent::Diagnostic {
                    code: "acp_update_malformed"
                }
            ))
            .count(),
        2
    );
    let end = events
        .iter()
        .position(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
        .unwrap();
    assert!(
        !events[end..]
            .iter()
            .any(|event| matches!(event, ChannelEvent::ToolObserved { .. }))
    );
    assert!(!events.iter().any(|event| visible(event).contains(SECRET)));
    assert!(channel.is_ready());

    // The second turn restates a tool owned by the first one.
    channel.send_turn("restated", "again").unwrap();
    let events = ended(&mut channel);
    assert!(has(&events, "native_tool_identity_conflict"));
    // A plan belongs to its own turn and is never replayed in a later turn.
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::PlanUpdated { .. }))
    );
    assert_eq!(
        channel.send_turn("third", "no"),
        Err(ChannelError::NeedsReconciliation)
    );
    shutdown(&mut channel);
}

#[test]
fn acp_final_result_without_tools_is_the_exact_text_of_all_segments() {
    let space = Space::new();
    let mut channel = spawn(space.plan("segments"));
    ready(&mut channel);
    channel.send_turn("segments", "write").unwrap();
    let events = ended(&mut channel);
    let deltas = texts(&events);
    assert_eq!(deltas.len(), 4);
    assert_eq!(deltas[0].0, deltas[1].0);
    assert_ne!(deltas[1].0, deltas[2].0, "a new native message id");
    assert_ne!(deltas[2].0, deltas[3].0, "a thought ends the segment");
    assert_eq!(
        final_results(&events),
        [(
            ChannelTurnOutcome::Completed,
            Some("first partsecondthird".into())
        )]
    );
    shutdown(&mut channel);
}

#[test]
fn acp_reasoning_segments_and_plan_snapshots_belong_only_to_the_observed_turn() {
    let space = Space::new();
    let mut channel = spawn(space.plan("console"));
    ready(&mut channel);
    channel.send_turn("console", "input").unwrap();
    let events = collect_until(&mut channel, |events| {
        events.iter().any(|event| {
            matches!(event,
            ChannelEvent::Unassociated { payload }
                if payload["entries"][0]["content"] == "late-only")
        })
    });
    let reasoning: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::Reasoning {
                turn_key,
                item_id,
                text,
                delta,
                completed,
            } => {
                assert_eq!(turn_key, "console");
                assert!(*delta);
                assert!(!completed, "ACP has no separate thought-completion event");
                Some((item_id, text.as_str()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(reasoning.len(), 4);
    assert_eq!(reasoning[0].0, reasoning[1].0);
    assert_ne!(
        reasoning[1].0, reasoning[2].0,
        "prose splits reasoning segments"
    );
    assert_ne!(
        reasoning[2].0, reasoning[3].0,
        "new native message id splits reasoning"
    );
    assert_eq!(
        reasoning.iter().map(|(_, text)| *text).collect::<Vec<_>>(),
        ["First", " thought", "After answer", "New thought"]
    );
    let plans: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::PlanUpdated { turn_key, steps } => {
                assert_eq!(turn_key, "console");
                Some(steps)
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        plans.len(),
        4,
        "invalid plans never erase the last valid snapshot"
    );
    for (steps, status) in plans.iter().zip([
        ChannelPlanStepStatus::Pending,
        ChannelPlanStepStatus::InProgress,
        ChannelPlanStepStatus::Completed,
    ]) {
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].text, "One step");
        assert_eq!(steps[0].status, status);
    }
    assert!(
        plans[3].is_empty(),
        "an explicit empty plan clears the snapshot"
    );
    assert!(has(&events, "acp_update_malformed"));
    assert!(!events.iter().any(|event| matches!(
        event,
        ChannelEvent::ToolObserved { .. } | ChannelEvent::UsageUpdated { .. }
    )));
    assert_eq!(
        final_results(&events),
        [(ChannelTurnOutcome::Completed, Some("Answer".into()))]
    );
    let end = events
        .iter()
        .position(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
        .unwrap();
    assert!(!events[end..].iter().any(|event| matches!(
        event,
        ChannelEvent::Reasoning { .. } | ChannelEvent::PlanUpdated { .. }
    )));
    assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
    shutdown(&mut channel);
}

#[test]
fn acp_session_state_and_notices_do_not_create_content_or_diagnostics() {
    let space = Space::new();
    let mut channel = spawn(space.plan("benign-updates"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = ended(&mut channel);
    assert!(!events.iter().any(|event| matches!(
        event,
        ChannelEvent::Diagnostic { .. }
            | ChannelEvent::Unassociated { .. }
            | ChannelEvent::Reasoning { .. }
            | ChannelEvent::UsageUpdated { .. }
    )));
    assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
    assert_eq!(
        final_results(&events),
        [(ChannelTurnOutcome::Completed, Some("Known answer".into()))]
    );
    shutdown(&mut channel);
}

#[test]
fn acp_invalid_tool_identity_does_not_create_an_approval_anchor() {
    let space = Space::new();
    let mut channel = spawn(space.plan("permission-tool-invalid"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let (id, events) = requested(&mut channel);
    assert!(events.iter().any(|event| matches!(
        event,
        ChannelEvent::PermissionRequested {
            tool_item_id: None,
            ..
        }
    )));
    channel
        .answer_permission(&id, ChannelPermissionDecision::Deny)
        .unwrap();
    ended(&mut channel);
    shutdown(&mut channel);
}

#[test]
fn acp_permissions_select_only_one_time_options_and_fail_closed() {
    for (behavior, decision, selected) in [
        ("permission", ChannelPermissionDecision::AllowOnce, "once"),
        ("permission", ChannelPermissionDecision::Deny, "reject"),
        (
            "permission-cancel-kind",
            ChannelPermissionDecision::AllowOnce,
            "once",
        ),
        (
            "permission-cancel-kind",
            ChannelPermissionDecision::Deny,
            "skip",
        ),
    ] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        ready(&mut channel);
        channel.send_turn("ask", "run a command").unwrap();
        let (id, events) = requested(&mut channel);
        let request = events
            .iter()
            .find_map(|event| match event {
                ChannelEvent::PermissionRequested {
                    turn_key,
                    tool_item_id,
                    kind,
                    payload,
                    ..
                } => {
                    assert_eq!(tool_item_id.as_deref(), Some("tool-p"));
                    Some((turn_key, kind, payload))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(request.0, "ask");
        assert_eq!(request.1, "execute");
        assert_eq!(
            request.2["toolCall"]["rawInput"]["command"],
            "echo synthetic"
        );
        assert!(request.2["toolCall"].get("_meta").is_none());
        assert!(
            request.2["options"]
                .as_array()
                .unwrap()
                .iter()
                .any(|option| option["optionId"] == selected)
        );
        let write = channel.answer_permission(&id, decision).unwrap();
        assert_eq!(
            channel.answer_permission(&id, decision),
            Err(ChannelError::UnknownPermission)
        );
        let events = collect_until(&mut channel, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
                && events.iter().any(|event| {
                    matches!(event, ChannelEvent::WriteCompleted { write_id, .. } if *write_id == write)
                })
        });
        assert_eq!(
            final_results(&events),
            [(
                ChannelTurnOutcome::Completed,
                Some(format!("selected:{selected}"))
            )],
            "{behavior}/{decision:?}"
        );
        assert!(events.iter().any(|event| matches!(event,
            ChannelEvent::PermissionResolved { request_id, turn_key } if *request_id == id && turn_key == "ask")));
        assert!(!events.iter().any(|event| visible(event).contains(SECRET)));
        assert!(channel.is_ready());
        shutdown(&mut channel);
    }
}

#[test]
fn acp_denial_without_a_fail_closed_option_cancels_the_turn() {
    let space = Space::new();
    let mut channel = spawn(space.plan("permission-no-fail-closed"));
    ready(&mut channel);
    channel.send_turn("ask", "run").unwrap();
    let (id, _) = requested(&mut channel);
    channel
        .answer_permission(&id, ChannelPermissionDecision::Deny)
        .unwrap();
    let events = ended(&mut channel);
    assert!(has(&events, "acp_permission_no_fail_closed_option"));
    assert_eq!(outcome(&events), ChannelTurnOutcome::Interrupted);
    assert!(
        texts(&events)
            .iter()
            .any(|(_, text)| text == "outcome:cancelled")
    );
    assert!(final_results(&events).is_empty());
    shutdown(&mut channel);
}

#[test]
fn acp_invalid_or_ungrantable_permission_requests_are_denied_without_asking() {
    for (behavior, code, expected) in [
        (
            "permission-duplicate",
            "acp_permission_invalid_options",
            ChannelTurnOutcome::Interrupted,
        ),
        (
            "permission-empty-id",
            "acp_permission_invalid_options",
            ChannelTurnOutcome::Interrupted,
        ),
        (
            "permission-no-allow",
            "acp_permission_allow_once_unavailable",
            ChannelTurnOutcome::Completed,
        ),
    ] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        ready(&mut channel);
        channel.send_turn("ask", "run").unwrap();
        let events = ended(&mut channel);
        assert!(has(&events, code), "{behavior}: {events:?}");
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ChannelEvent::PermissionRequested { .. }))
        );
        assert_eq!(outcome(&events), expected, "{behavior}");
        if expected == ChannelTurnOutcome::Completed {
            assert_eq!(
                final_results(&events),
                [(
                    ChannelTurnOutcome::Completed,
                    Some("selected:reject".into())
                )]
            );
        }
        shutdown(&mut channel);
    }
}

#[test]
fn acp_permission_requests_outside_the_session_or_turn_are_refused() {
    let space = Space::new();
    let mut channel = spawn(space.plan("permission-stray"));
    ready(&mut channel);
    channel.send_turn("ask", "run").unwrap();
    let events = collect_until(&mut channel, |events| has(events, "acp_permission_unowned"));
    assert!(has(&events, "acp_permission_foreign_session"));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::PermissionRequested { .. }))
    );
    assert_eq!(outcome(&events), ChannelTurnOutcome::Failed);
    assert!(has(&events, "acp_turn_without_output"));
    assert!(channel.is_ready());
    shutdown(&mut channel);
}

#[test]
fn acp_interrupt_is_a_request_until_the_prompt_response_arrives() {
    for (behavior, expected) in [
        ("hold", ChannelTurnOutcome::Interrupted),
        ("hold-complete", ChannelTurnOutcome::Completed),
        // A prompt error after `session/cancel` follows the Lab stop request.
        ("hold-error", ChannelTurnOutcome::Interrupted),
    ] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        ready(&mut channel);
        let input = channel.send_turn("held", "work").unwrap();
        collect_until(&mut channel, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::AssistantText { .. }))
        });
        assert_eq!(channel.interrupt("other"), Err(ChannelError::TurnNotActive));
        let stop = channel.interrupt("held").unwrap();
        assert_ne!(stop, input);
        assert_eq!(channel.active_turn_key(), Some("held"));
        let events = collect_until(&mut channel, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
                && events.iter().any(|event| {
                    matches!(event,
                    ChannelEvent::WriteCompleted { write_id, turn_key: Some(turn), .. }
                        if *write_id == stop && turn == "held")
                })
        });
        assert_eq!(outcome(&events), expected, "{behavior}");
        assert_eq!(
            final_results(&events).len(),
            usize::from(expected == ChannelTurnOutcome::Completed)
        );
        shutdown(&mut channel);
    }

    let space = Space::new();
    let mut channel = spawn(space.plan("permission-interrupt"));
    ready(&mut channel);
    channel.send_turn("held", "work").unwrap();
    let (id, _) = requested(&mut channel);
    channel.interrupt("held").unwrap();
    let events = ended(&mut channel);
    assert_eq!(outcome(&events), ChannelTurnOutcome::Interrupted);
    assert!(events.iter().any(
        |event| matches!(event, ChannelEvent::PermissionResolved { request_id, .. } if *request_id == id)
    ));
    assert_eq!(
        channel.answer_permission(&id, ChannelPermissionDecision::AllowOnce),
        Err(ChannelError::UnknownPermission)
    );
    shutdown(&mut channel);
}

#[test]
fn acp_input_is_accepted_only_on_native_evidence_for_the_turn() {
    let accepted = |events: &[ChannelEvent]| {
        events.iter().any(|event| {
            matches!(
                event,
                ChannelEvent::InputAccepted { .. } | ChannelEvent::TurnStarted { .. }
            )
        })
    };
    // A written prompt followed only by session state is not a receipt.
    let space = Space::new();
    let mut channel = spawn(space.plan("mute"));
    ready(&mut channel);
    let write = channel.send_turn("silent", "input").unwrap();
    let mut events = collect_until(&mut channel, |events| {
        events.iter().any(|event| {
            matches!(event, ChannelEvent::WriteCompleted { write_id, outcome: WriteOutcome::Written { .. }, .. } if *write_id == write)
        })
    });
    let deadline = Instant::now() + Duration::from_millis(400);
    while Instant::now() < deadline {
        events.extend(channel.poll(128, Duration::from_millis(50)));
    }
    channel.interrupt("silent").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !space
        .methods()
        .iter()
        .any(|method| method == "session/cancel")
    {
        assert!(Instant::now() < deadline, "cancel was not delivered");
        events.extend(channel.poll(128, Duration::from_millis(50)));
    }
    events.extend(channel.poll(128, Duration::from_millis(200)));
    assert!(!accepted(&events), "{events:?}");
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
    );
    assert_eq!(channel.active_turn_key(), Some("silent"));
    assert!(!accepted(&shutdown(&mut channel)));

    // The agent echoing the input is native evidence, but never chat text.
    let space = Space::new();
    let mut channel = spawn(space.plan("echo"));
    ready(&mut channel);
    channel.send_turn("echoed", "echo this input").unwrap();
    let mut events = collect_until(&mut channel, |events| {
        events.iter().any(|event| {
            matches!(event, ChannelEvent::TurnStarted { turn_key, .. } if turn_key == "echoed")
        })
    });
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::InputAccepted { turn_key, .. } if turn_key == "echoed")));
    channel.interrupt("echoed").unwrap();
    events.extend(ended(&mut channel));
    assert_eq!(outcome(&events), ChannelTurnOutcome::Interrupted);
    assert!(!events.iter().any(|event| matches!(
        event,
        ChannelEvent::AssistantText { .. } | ChannelEvent::Unassociated { .. }
    )));
    shutdown(&mut channel);
}

#[test]
fn acp_stop_reasons_and_rejected_prompts_keep_their_native_meaning() {
    for (behavior, expected, code) in [
        (
            "stop-refusal",
            ChannelTurnOutcome::Failed,
            Some("acp_stop_refusal"),
        ),
        (
            "stop-max_tokens",
            ChannelTurnOutcome::Failed,
            Some("acp_stop_max_tokens"),
        ),
        (
            "stop-max_turn_requests",
            ChannelTurnOutcome::Failed,
            Some("acp_stop_max_turn_requests"),
        ),
        (
            "stop-surprise",
            ChannelTurnOutcome::Failed,
            Some("acp_stop_reason_unknown"),
        ),
        ("stop-cancelled", ChannelTurnOutcome::Interrupted, None),
        (
            "prompt-error",
            ChannelTurnOutcome::Failed,
            Some("acp_prompt_rejected"),
        ),
        (
            "prompt-auth",
            ChannelTurnOutcome::Failed,
            Some("acp_auth_required"),
        ),
        (
            "prompt-error-after-output",
            ChannelTurnOutcome::Failed,
            Some("acp_prompt_rejected"),
        ),
    ] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        ready(&mut channel);
        let write = channel.send_turn("turn", "input").unwrap();
        let events = collect_until(&mut channel, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
                && events.iter().any(|event| {
                    matches!(event, ChannelEvent::WriteCompleted { write_id, outcome: WriteOutcome::Written { .. }, .. } if *write_id == write)
                })
        });
        assert_eq!(outcome(&events), expected, "{behavior}");
        assert!(final_results(&events).is_empty(), "{behavior}");
        if let Some(code) = code {
            assert!(has(&events, code), "{behavior}: {events:?}");
        }
        // An error response alone, like a successful pipe write, is no
        // native receipt: such a turn was never accepted nor started.
        let rejected_unseen = matches!(behavior, "prompt-error" | "prompt-auth");
        for accepted in [
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::InputAccepted { .. })),
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::TurnStarted { .. })),
        ] {
            assert_eq!(accepted, !rejected_unseen, "{behavior}: {events:?}");
        }
        assert!(channel.is_ready(), "{behavior}");
        shutdown(&mut channel);
    }

    let space = Space::new();
    let mut channel = spawn(space.plan("prompt-malformed"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = ended(&mut channel);
    assert_eq!(outcome(&events), ChannelTurnOutcome::Failed);
    assert!(has(&events, "acp_protocol_error"));
    assert_eq!(
        channel.send_turn("next", "input"),
        Err(ChannelError::NeedsReconciliation)
    );
    shutdown(&mut channel);
}

#[test]
fn acp_authentication_and_handshake_failures_never_become_ready() {
    let cases: [AcpCase; 7] = [
        ("auth", "acp_auth_required", |_| {}),
        ("new-error", "acp_session_new_failed", |_| {}),
        ("init-error", "acp_initialize_failed", |_| {}),
        ("version-3", "acp_protocol_version_unsupported", |_| {}),
        ("bad-session", "acp_protocol_error", |_| {}),
        ("handshake-silent", "acp_handshake_timeout", |launch| {
            launch.handshake_timeout = Duration::from_millis(300)
        }),
        ("handshake-new-silent", "acp_handshake_timeout", |launch| {
            launch.handshake_timeout = Duration::from_millis(300)
        }),
    ];
    for (behavior, code, adjust) in cases {
        let space = Space::new();
        let mut plan = space.plan(behavior);
        adjust(acp(&mut plan));
        let mut channel = spawn(plan);
        let events = diagnosed(&mut channel, code);
        assert!(
            !events.iter().any(|event| matches!(
                event,
                ChannelEvent::Ready { .. } | ChannelEvent::InputReady
            )),
            "{behavior}"
        );
        assert!(!channel.is_ready());
        assert_eq!(
            channel.send_turn("turn", "input"),
            Err(ChannelError::NeedsReconciliation)
        );
        shutdown(&mut channel);
        // PrismLab never logs in on the user's behalf.
        assert!(
            !space
                .methods()
                .iter()
                .any(|method| method == "authenticate"),
            "{behavior}"
        );
    }
}

#[test]
fn acp_unoffered_client_methods_and_vendor_requests_get_method_not_found() {
    let space = Space::new();
    let mut channel = spawn(space.plan("requests"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = ended(&mut channel);
    assert_eq!(
        final_results(&events),
        [(
            ChannelTurnOutcome::Completed,
            Some("rejected:-32601,-32601,-32601,-32601,-32601".into())
        )]
    );
    let count = |code: &str| {
        events
            .iter()
            .filter(|event| matches!(event, ChannelEvent::Diagnostic { code: actual } if *actual == code))
            .count()
    };
    assert_eq!(count("acp_client_capability_not_offered"), 2);
    assert_eq!(count("acp_unsupported_request"), 2);
    assert_eq!(count("acp_vendor_request_rejected"), 1);
    assert!(!events.iter().any(|event| {
        let shown = visible(event);
        shown.contains(SECRET) || shown.contains("private.txt")
    }));
    assert!(channel.is_ready());
    shutdown(&mut channel);
}

#[test]
fn acp_vendor_payloads_are_dropped_and_never_leak_secrets() {
    let space = Space::new();
    let mut channel = spawn(space.plan("vendor"));
    let mut events = ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    events.extend(ended(&mut channel));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event,
                ChannelEvent::Diagnostic {
                    code: "acp_vendor_notification_dropped"
                }
            ))
            .count(),
        2
    );
    assert!(has(&events, "acp_vendor_request_rejected"));
    assert_eq!(
        final_results(&events),
        [(ChannelTurnOutcome::Completed, Some("vendor:-32601".into()))]
    );
    assert!(texts(&events).iter().any(|(_, text)| text == "visible"));
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::ToolOutput { item_id, text, .. } if item_id == "tool-v" && text == "tool says hi")));
    assert!(has(&events, "acp_unknown_update"));
    assert!(has(&events, "acp_unknown_notification"));
    // Unknown payloads are not exposed through Unassociated either.
    let retained: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::Unassociated { payload } => Some(payload.clone()),
            _ => None,
        })
        .collect();
    assert!(
        !retained
            .iter()
            .any(|payload| payload["sessionUpdate"] == "future_update")
    );
    assert!(
        !retained
            .iter()
            .any(|payload| payload["method"] == "custom/notice")
    );
    for event in &events {
        assert!(!visible(event).contains(SECRET), "leaked by {event:?}");
    }
    assert!(!format!("{channel:?}").contains(SECRET));
    assert!(!format!("{:?}", channel.acp_agent()).contains(SECRET));
    shutdown(&mut channel);
}

#[test]
fn acp_malformed_oversize_unexpected_and_foreign_frames_poison_the_channel() {
    let cases: [PlanCase; 5] = [
        ("malformed", "native_output_unreadable", |_| {}),
        ("oversize", "native_output_unreadable", |plan| {
            plan.limits.max_frame_bytes = 4096
        }),
        ("unexpected-id", "acp_unexpected_response", |_| {}),
        ("protocol", "acp_protocol_error", |_| {}),
        ("foreign", "acp_foreign_session_update", |_| {}),
    ];
    for (behavior, code, adjust) in cases {
        let space = Space::new();
        let mut plan = space.plan(behavior);
        adjust(&mut plan);
        let mut channel = spawn(plan);
        ready(&mut channel);
        channel.send_turn("turn", "input").unwrap();
        let events = ended(&mut channel);
        assert!(has(&events, code), "{behavior}: {events:?}");
        // Turns with prior output keep `Completed`; an empty `end_turn` fails
        // with `acp_turn_without_output` rather than pretending work happened.
        let expected = if matches!(behavior, "malformed" | "oversize") {
            ChannelTurnOutcome::Completed
        } else {
            ChannelTurnOutcome::Failed
        };
        assert_eq!(outcome(&events), expected, "{behavior}: {events:?}");
        if expected == ChannelTurnOutcome::Failed {
            assert!(
                has(&events, "acp_turn_without_output"),
                "{behavior}: {events:?}"
            );
        }
        assert!(
            !events.iter().any(|event| matches!(event,
                ChannelEvent::AssistantText { text, .. } if text.contains("foreign") || text.starts_with("xxx")))
        );
        assert_eq!(
            channel.send_turn("next", "input"),
            Err(ChannelError::NeedsReconciliation),
            "{behavior}"
        );
        shutdown(&mut channel);
    }
}

#[test]
fn acp_updates_before_a_session_exists_are_never_attributed() {
    let space = Space::new();
    let mut channel = spawn(space.plan("early-update"));
    let events = ready(&mut channel);
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::Unassociated { payload } if payload["content"]["text"] == "too early")));
    assert!(!events.iter().any(|event| matches!(
        event,
        ChannelEvent::Reasoning { .. } | ChannelEvent::PlanUpdated { .. }
    )));
    assert!(channel.is_ready());
    shutdown(&mut channel);
}

#[test]
fn acp_process_exit_mid_turn_is_not_a_turn_end_and_reaps_descendants() {
    for behavior in ["exit", "exit-orphan"] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        ready(&mut channel);
        channel.send_turn("turn", "input").unwrap();
        // The orphan would hold stdout for 25 s if the tree were not ended.
        let events = collect_until(&mut channel, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::ProcessExited(_)))
        });
        assert!(events.iter().any(|event| matches!(event,
            ChannelEvent::ProcessExited(exit) if !exit.success && exit.code == Some(3))));
        assert!(!events.iter().any(|event| matches!(
            event,
            ChannelEvent::TurnEnded { .. } | ChannelEvent::FinalResult { .. }
        )));
        assert!(!channel.is_ready());
        assert_eq!(channel.active_turn_key(), Some("turn"));
        shutdown(&mut channel);
    }
}

#[test]
fn acp_shutdown_ends_a_process_tree_that_ignores_stdin_closure() {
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
fn acp_launches_are_validated_and_debug_is_redacted() {
    let space = Space::new();
    let base = space.plan("");
    assert_eq!(base.runtime.name(), "acp");
    let shown = format!("{base:?}{:?}", base.runtime);
    assert!(shown.contains("acp"));
    let launch = match &base.runtime {
        ChannelRuntime::Acp(launch) => launch.clone(),
        _ => unreachable!(),
    };
    let detail = format!("{launch:?}");
    assert!(detail.contains("fixture-acp") && detail.contains("prismlab"));
    assert!(!detail.contains(BRIDGE_TOKEN) && !detail.contains("channel_fixture"));
    assert!(!detail.contains("127.0.0.1"));

    let invalid: [fn(&mut ChannelLaunch); 12] = [
        |plan| acp(plan).agent = "bad agent".into(),
        |plan| acp(plan).agent = String::new(),
        |plan| acp(plan).mcp_servers[0].command = PathBuf::from("relative-bridge.exe"),
        |plan| {
            let server = acp(plan).mcp_servers[0].clone();
            acp(plan).mcp_servers.push(server);
        },
        |plan| acp(plan).mcp_servers[0].env[0].0 = "BAD=NAME".into(),
        |plan| acp(plan).mcp_servers[0].args = vec!["nul\0".into()],
        |plan| acp(plan).handshake_timeout = Duration::ZERO,
        |plan| acp(plan).replay.max_events = 0,
        |plan| acp(plan).replay.timeout = Duration::from_secs(365 * 24 * 60 * 60),
        |plan| {
            plan.codex_thread_options.insert("model".into(), json!("x"));
        },
        // An exact record check only applies to an exact resume.
        |plan| acp(plan).resume_record = Some(std::env::temp_dir().join("record")),
        |plan| {
            plan.resume_native = Some(NativeSessionId::new("acp-resumed-1").unwrap());
            acp(plan).resume_record = Some(PathBuf::from("relative-record"));
        },
    ];
    for (index, mutate) in invalid.into_iter().enumerate() {
        let mut plan = base.clone();
        mutate(&mut plan);
        assert!(
            matches!(
                SessionChannel::spawn(plan, &Permit),
                Err(ChannelError::InvalidLaunch)
            ),
            "case {index}"
        );
    }
    // No process was started for any rejected plan.
    assert!(space.methods().is_empty());

    let mut codex = base.clone();
    codex.runtime = ChannelRuntime::Codex;
    codex.arguments = vec![OsString::from("codex"), OsString::new()];
    let mut channel = spawn(codex);
    collect_until(&mut channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::Ready { .. }))
    });
    assert!(channel.acp_agent().is_none());
    shutdown(&mut channel);
}
/// A launch value with a JSON-escaped quote and URL-reserved characters.
const ENV_SECRET: &str = "acp\"env/5150+tok";

fn acp_failure(behavior: &str) -> prismlab_host::NativeTurnError {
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
                assert!(!message.contains("5150"), "{behavior}: {message}");
            }
            error.clone()
        }
        other => panic!("{behavior}: TurnError must precede the end: {other:?}"),
    }
}

#[test]
fn acp_failures_report_the_error_response_else_stderr_else_the_stop_code() {
    use prismlab_host::{TurnErrorCategory, TurnErrorSource};
    let error = acp_failure("prompt-error-detail");
    assert_eq!(
        (error.code, error.source, error.category),
        (
            "acp_prompt_rejected",
            TurnErrorSource::Native,
            TurnErrorCategory::RateLimited
        )
    );
    assert_eq!(
        error.message.unwrap(),
        "Internal error (JSON-RPC -32603)\nupstream 429 Too Many Requests for key [环境变量或凭据已隐藏]"
    );
    let error = acp_failure("prompt-auth");
    assert_eq!(
        (error.code, error.category, error.message.as_deref()),
        (
            "acp_auth_required",
            TurnErrorCategory::AuthRequired,
            Some("Authentication required (JSON-RPC -32000)")
        )
    );
    let error = acp_failure("prompt-error-stderr");
    assert_eq!(
        (error.code, error.source, error.message.as_deref()),
        (
            "acp_prompt_rejected",
            TurnErrorSource::Stderr,
            Some("fatal: model provider refused the connection")
        )
    );
    for (behavior, code) in [
        ("stop-refusal", "acp_stop_refusal"),
        ("stop-max_tokens", "acp_stop_max_tokens"),
        ("stop-surprise", "acp_stop_reason_unknown"),
        ("prompt-malformed", "acp_protocol_error"),
    ] {
        let error = acp_failure(behavior);
        assert_eq!(
            (error.code, error.source, error.message),
            (code, TurnErrorSource::None, None),
            "{behavior}"
        );
    }
}
#[test]
fn acp_structured_error_data_and_error_updates_become_the_turn_reason() {
    use prismlab_host::{TurnErrorCategory, TurnErrorSource};
    let reason = "Internal error (JSON-RPC -32603)\n\
        APIError: model \"big-model\" is set not to be served by any account or key (HTTP 403)\n\
        model not allowed for this key (permission_error)";
    // A JSON-RPC error whose `data` is OpenCode's error object: only its
    // name, messages, status and response body are read, never its headers.
    let error = acp_failure("prompt-error-opencode");
    assert_eq!(
        (error.code, error.source, error.category),
        (
            "acp_prompt_rejected",
            TurnErrorSource::Native,
            TurnErrorCategory::ModelUnavailable
        )
    );
    assert_eq!(error.message.as_deref(), Some(reason));
    // The same object in a session update fails a clean `end_turn`.
    let error = acp_failure("update-error");
    assert_eq!(
        (error.code, error.category),
        (
            "acp_turn_completed_with_error",
            TurnErrorCategory::ModelUnavailable
        )
    );
    let message = error.message.unwrap();
    assert!(
        message.starts_with("APIError: model \"big-model\""),
        "{message}"
    );
    for message in [reason, message.as_str()] {
        assert!(!message.contains("HEADER-"), "{message}");
    }
    // A stop reason without text takes the error lines of the turn's text.
    let error = acp_failure("message-error");
    assert_eq!(
        (error.code, error.category, error.message.as_deref()),
        (
            "acp_stop_refusal",
            TurnErrorCategory::UpstreamTransient,
            Some("Error: provider returned 529 overloaded")
        )
    );
    // An actionable model/auth/quota error stops the turn immediately rather
    // than waiting through the agent's own retry loop.
    let space = Space::new();
    let mut channel = spawn(space.plan("update-error-retry"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = ended(&mut channel);
    shutdown(&mut channel);
    assert_eq!(outcome(&events), ChannelTurnOutcome::Failed);
    assert!(has(&events, "native_action_required"));
    let error = events
        .iter()
        .find_map(|event| match event {
            ChannelEvent::TurnError { error, .. } => Some(error),
            _ => None,
        })
        .unwrap();
    assert_eq!(error.code, "acp_error_update");
    assert_eq!(error.category, TurnErrorCategory::ModelUnavailable);
}

#[test]
fn explicit_acp_model_is_confirmed_before_new_or_restored_sessions_become_ready() {
    for (behavior, resumed) in [
        ("select-model-delayed", false),
        ("select-model-grouped", true),
        ("select-model-conflicting-legacy", false),
        ("select-model-conflicting-legacy", true),
        ("select-model-replay-update", true),
    ] {
        let space = Space::new();
        let mut plan = if resumed {
            space.resume(behavior)
        } else {
            space.plan(behavior)
        };
        acp(&mut plan).requested_model = Some("vendor/chosen".into());
        let mut channel = spawn(plan);
        assert!(matches!(
            channel.send_turn("early", "never sent"),
            Err(ChannelError::NotReady)
        ));
        let mut events = if behavior == "select-model-delayed" {
            let pending =
                collect_until(&mut channel, |_| space.recorded("acp-model.json").is_some());
            assert!(!pending.iter().any(|event| matches!(
                event,
                ChannelEvent::Ready { .. } | ChannelEvent::InputReady
            )));
            assert_eq!(channel.native_model(), None);
            assert!(matches!(
                channel.send_turn("before-ack", "never sent"),
                Err(ChannelError::NotReady)
            ));
            pending
        } else {
            Vec::new()
        };
        events.extend(ready(&mut channel));
        assert!(events.iter().any(|event| matches!(event, ChannelEvent::Ready { resumed: actual, .. } if *actual == resumed)));
        assert!(
            texts(&events).is_empty(),
            "replayed content must stay out of the current turn"
        );
        assert_eq!(
            channel.native_model().unwrap().model.as_deref(),
            Some("vendor/chosen")
        );
        assert_eq!(
            space.recorded("acp-model.json"),
            Some(json!({
                "sessionId": if resumed { "acp-resumed-1" } else { "acp-session-1" },
                "configId":"llm", "value":"vendor/chosen"
            }))
        );
        assert!(
            !space
                .methods()
                .iter()
                .any(|method| method == "session/prompt")
        );
        channel.send_turn("turn", "input").unwrap();
        assert_eq!(outcome(&ended(&mut channel)), ChannelTurnOutcome::Completed);
        assert!(!format!("{events:?}").contains(SECRET));
        shutdown(&mut channel);
    }
}

#[test]
fn unsupported_or_unconfirmed_acp_models_never_allow_prompt_or_claim_ready() {
    for (behavior, requested, diagnostic) in [
        ("", "vendor/chosen", "acp_model_selection_unsupported"),
        ("select-model", "vendor/missing", "acp_model_unavailable"),
        (
            "select-model-rejected",
            "vendor/chosen",
            "acp_model_selection_rejected",
        ),
        (
            "select-model-wrong",
            "vendor/chosen",
            "acp_model_selection_unconfirmed",
        ),
        (
            "select-model-empty",
            "vendor/chosen",
            "acp_model_selection_unconfirmed",
        ),
        (
            "select-model-foreign",
            "vendor/chosen",
            "acp_model_selection_unconfirmed",
        ),
        (
            "select-model-wrong-selector",
            "vendor/chosen",
            "acp_model_selection_unconfirmed",
        ),
        (
            "select-model-silent",
            "vendor/chosen",
            "acp_model_selection_timeout",
        ),
    ] {
        let space = Space::new();
        let mut plan = space.plan(behavior);
        acp(&mut plan).requested_model = Some(requested.into());
        if behavior == "select-model-silent" {
            acp(&mut plan).handshake_timeout = Duration::from_secs(3);
        }
        let mut channel = spawn(plan);
        let events = diagnosed(&mut channel, diagnostic);
        assert!(
            !events.iter().any(|event| matches!(
                event,
                ChannelEvent::Ready { .. } | ChannelEvent::InputReady
            )),
            "{behavior}"
        );
        assert!(channel.send_turn("blocked", "never sent").is_err());
        assert_eq!(channel.native_model(), None);
        assert!(
            !space
                .methods()
                .iter()
                .any(|method| method == "session/prompt")
        );
        assert!(!format!("{events:?}").contains(SECRET));
        shutdown(&mut channel);
    }
}

#[test]
fn inheriting_or_already_selected_acp_models_does_not_issue_configuration_requests() {
    for requested in [None, Some("vendor/original")] {
        let space = Space::new();
        let mut plan = space.resume("select-model");
        acp(&mut plan).requested_model = requested.map(str::to_owned);
        let mut channel = spawn(plan);
        ready(&mut channel);
        assert_eq!(
            channel.native_model().unwrap().model.as_deref(),
            Some("vendor/original")
        );
        assert!(
            !space
                .methods()
                .iter()
                .any(|method| method == "session/set_config_option")
        );
        shutdown(&mut channel);
    }
}

#[test]
fn removed_model_selection_during_replay_never_uses_the_stale_response() {
    let space = Space::new();
    let mut plan = space.resume("select-model-replay-unsupported");
    acp(&mut plan).requested_model = Some("vendor/chosen".into());
    let mut channel = spawn(plan);
    let events = diagnosed(&mut channel, "acp_model_selection_unsupported");
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::Ready { .. } | ChannelEvent::InputReady))
    );
    assert!(channel.send_turn("blocked", "never sent").is_err());
    assert!(
        !space
            .methods()
            .iter()
            .any(|method| method == "session/prompt")
    );
    shutdown(&mut channel);
}

#[test]
fn invalid_explicit_acp_models_are_rejected_before_spawning() {
    for model in ["", "-switch", "two words", "line\nbreak", "{model}"] {
        let space = Space::new();
        let mut plan = space.plan("");
        acp(&mut plan).requested_model = Some(model.into());
        assert!(matches!(
            SessionChannel::spawn(plan, &Permit),
            Err(ChannelError::InvalidLaunch)
        ));
        assert!(space.methods().is_empty());
    }
}

#[test]
fn acp_resume_restores_the_registered_session_without_load_or_history() {
    for behavior in ["resume-empty", "select-model-resume"] {
        let space = Space::new();
        let mut plan = space.resume(behavior);
        acp(&mut plan).resume_method = AcpResumeMethod::Resume;
        if behavior == "select-model-resume" {
            acp(&mut plan).requested_model = Some("vendor/chosen".into());
        }
        let mut channel = spawn(plan);
        let events = ready(&mut channel);
        assert!(
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::Ready { resumed: true, .. }))
        );
        assert!(texts(&events).is_empty());
        assert_eq!(
            space.recorded("acp-resume.json").unwrap()["sessionId"],
            "acp-resumed-1"
        );
        assert!(space.recorded("acp-load.json").is_none());
        assert!(space.recorded("acp-session.json").is_none());
        channel.send_turn("continued", "next").unwrap();
        assert_eq!(outcome(&ended(&mut channel)), ChannelTurnOutcome::Completed);
        shutdown(&mut channel);
    }
}

#[test]
fn acp_resume_refuses_missing_capability_bad_identity_history_and_failure() {
    for (behavior, diagnostic) in [
        ("no-resume", "acp_resume_unsupported"),
        ("resume-wrong", "acp_resume_session_mismatch"),
        ("resume-foreign", "acp_resume_session_mismatch"),
        ("resume-null", "acp_protocol_error"),
        ("resume-replay", "acp_resume_unexpected_history"),
        ("resume-error", "acp_resume_failed"),
        ("resume-silent", "acp_resume_timeout"),
    ] {
        let space = Space::new();
        let mut plan = space.resume(behavior);
        acp(&mut plan).resume_method = AcpResumeMethod::Resume;
        if behavior == "resume-silent" {
            acp(&mut plan).handshake_timeout = Duration::from_secs(3);
        }
        let mut channel = spawn(plan);
        let events = diagnosed(&mut channel, diagnostic);
        assert!(
            !events.iter().any(|event| matches!(
                event,
                ChannelEvent::Ready { .. } | ChannelEvent::InputReady
            ))
        );
        assert!(texts(&events).is_empty());
        assert!(channel.send_turn("blocked", "never sent").is_err());
        assert!(space.recorded("acp-session.json").is_none());
        assert!(
            !space
                .methods()
                .iter()
                .any(|method| method == "session/prompt")
        );
        shutdown(&mut channel);
    }
}

#[test]
fn acp_session_responses_report_the_session_model_for_new_and_loaded_sessions() {
    for (behavior, model) in [
        ("", None),
        ("model", Some("other")),
        ("config-model", Some("vendor/option-model")),
        ("bad-model", None),
    ] {
        let space = Space::new();
        let mut channel = spawn(space.plan(behavior));
        assert_eq!(channel.native_model(), None, "{behavior}");
        ready(&mut channel);
        let report = channel.native_model().unwrap();
        assert_eq!(report.model.as_deref(), model, "{behavior}");
        assert_eq!(report.provider, None);
        assert!(!format!("{report:?}").contains(SECRET));
        shutdown(&mut channel);
    }
    // A loaded session keeps the model it was recorded with.
    let space = Space::new();
    let mut channel = spawn(space.resume("model"));
    ready(&mut channel);
    assert_eq!(
        channel.native_model().unwrap().model.as_deref(),
        Some("vendor/session-model")
    );
    shutdown(&mut channel);
}

#[test]
fn saved_model_choice_is_registered_before_ready_and_changes_never_spawn() {
    for model in [None, Some("provider/original")] {
        let space = Space::new();
        let mut plan = space.plan("");
        acp(&mut plan).model_binding = Some(AcpModelBinding {
            model: model.map(str::to_owned),
        });
        let mut channel = spawn(plan.clone());
        ready(&mut channel);
        assert_eq!(
            channel.native_model().unwrap().model,
            None,
            "a launch choice is not a native report"
        );
        let file = space.private.join("acp-model-lab-session.json");
        assert!(file.is_file());
        shutdown(&mut channel);
        plan.resume_native = Some(NativeSessionId::new("acp-session-1").unwrap());
        let mut channel = spawn(plan.clone());
        ready(&mut channel);
        channel.send_turn("next", "input").unwrap();
        ended(&mut channel);
        shutdown(&mut channel);
        let methods = space.methods();
        for changed in [None, Some("provider/different")] {
            if changed == model {
                continue;
            }
            let mut changed_plan = plan.clone();
            acp(&mut changed_plan).model_binding.as_mut().unwrap().model =
                changed.map(str::to_owned);
            assert!(matches!(
                SessionChannel::spawn(changed_plan, &Permit),
                Err(ChannelError::InvalidLaunch)
            ));
            assert_eq!(space.methods(), methods);
        }
        let mut incomplete: Value =
            serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        incomplete.as_object_mut().unwrap().remove("model");
        std::fs::write(&file, incomplete.to_string()).unwrap();
        assert!(matches!(
            SessionChannel::spawn(plan.clone(), &Permit),
            Err(ChannelError::InvalidLaunch)
        ));
        std::fs::write(file, "{}").unwrap();
        assert!(matches!(
            SessionChannel::spawn(plan, &Permit),
            Err(ChannelError::InvalidLaunch)
        ));
    }
}

#[test]
fn failed_model_choice_registration_never_announces_ready_or_accepts_input() {
    let space = Space::new();
    std::fs::create_dir(space.private.join("acp-model-lab-session.json")).unwrap();
    let mut plan = space.plan("");
    acp(&mut plan).model_binding = Some(AcpModelBinding {
        model: Some("provider/model".into()),
    });
    let mut channel = spawn(plan);
    let events = diagnosed(&mut channel, "acp_model_registration_failed");
    assert!(events.iter().any(|event| matches!(
        event,
        ChannelEvent::StartupFailed {
            code: "acp_model_registration_failed",
            ..
        }
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::Ready { .. } | ChannelEvent::InputReady))
    );
    assert!(channel.send_turn("blocked", "input").is_err());
    assert!(
        !space
            .methods()
            .iter()
            .any(|method| method == "session/prompt")
    );
    shutdown(&mut channel);
}

#[test]
fn acp_prompt_result_usage_is_the_last_message_with_exclusive_buckets() {
    let usage = |agent: &str, behavior: &str| {
        let space = Space::new();
        let mut plan = space.plan(behavior);
        acp(&mut plan).agent = agent.into();
        let mut channel = spawn(plan);
        ready(&mut channel);
        channel.send_turn("turn", "input").unwrap();
        let events = ended(&mut channel);
        shutdown(&mut channel);
        events
            .iter()
            .find_map(|event| match event {
                ChannelEvent::TurnEnded { outcome, usage, .. } => Some((*outcome, usage.clone())),
                _ => None,
            })
            .unwrap()
    };
    // OpenCode reports exclusive last-message buckets: output adds the
    // separately reported thought tokens; cache buckets stay outside the input
    // count, and vendor fields are never copied. The turn's last `usage_update`
    // gives the session's running cost.
    assert_eq!(
        usage("opencode", "usage"),
        (
            ChannelTurnOutcome::Completed,
            Some(
                json!({"input":11793,"output":42,"cacheRead":1024,"totalTokens":12859,
                "session_cost_usd":0.0456,"source":"upstream","scope":"last_message","token_coverage":"last_message",
                "input_includes_cache":false})
            )
        )
    );
    // Other ACP peers have no verified accounting window here: output stays the
    // reported `outputTokens` and token coverage remains unknown.
    assert_eq!(
        usage("fixture-acp", "usage"),
        (
            ChannelTurnOutcome::Completed,
            Some(
                json!({"input":11793,"output":11,"cacheRead":1024,"totalTokens":12859,
                "session_cost_usd":0.0456,"source":"upstream","token_coverage":"unknown"})
            )
        )
    );
    // An invalid thought count makes OpenCode's output unknown, not
    // understated; an interrupted turn still reports what it used while marking
    // the cached session cost incomplete. Another currency or a negative amount
    // never replaces the USD running total.
    assert_eq!(
        usage("opencode", "usage-partial"),
        (
            ChannelTurnOutcome::Interrupted,
            Some(
                json!({"input":120,"session_cost_usd":0.0123,"cost_incomplete":true,"source":"upstream",
                "scope":"last_message","token_coverage":"last_message","input_includes_cache":false})
            )
        )
    );
    // Context-window fields alone are not usage.
    assert_eq!(
        usage("opencode", "usage-invalid"),
        (ChannelTurnOutcome::Completed, None)
    );
    assert_eq!(
        usage("opencode", "usage-cost-only"),
        (
            ChannelTurnOutcome::Completed,
            Some(
                json!({"session_cost_usd":0.5,"source":"upstream","scope":"last_message","token_coverage":"last_message"})
            )
        )
    );
    assert_eq!(usage("opencode", ""), (ChannelTurnOutcome::Completed, None));
}

#[test]
fn acp_todowrite_todos_become_the_turn_plan_unless_a_native_plan_exists() {
    let space = Space::new();
    let mut channel = spawn(space.plan("todowrite"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = ended(&mut channel);
    let plans: Vec<Vec<(String, ChannelPlanStepStatus)>> = events
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::PlanUpdated { turn_key, steps } => {
                assert_eq!(turn_key, "turn");
                Some(
                    steps
                        .iter()
                        .map(|step| (step.text.clone(), step.status))
                        .collect(),
                )
            }
            _ => None,
        })
        .collect();
    // Cancelled todos leave the plan; an unchanged list is not repeated.
    assert_eq!(
        plans,
        [
            vec![
                ("Read README".into(), ChannelPlanStepStatus::InProgress),
                ("Report".into(), ChannelPlanStepStatus::Pending),
            ],
            vec![
                ("Read README".into(), ChannelPlanStepStatus::Completed),
                ("Report".into(), ChannelPlanStepStatus::InProgress),
            ],
        ]
    );
    // The mapped calls are the plan, not tool rows; their output is dropped.
    assert!(!events.iter().any(|event| matches!(
        event,
        ChannelEvent::ToolObserved { .. } | ChannelEvent::ToolOutput { .. }
    )));
    assert!(has(&events, "acp_plan_tool_malformed"));
    assert!(events.iter().all(|event| !visible(event).contains(SECRET)));
    // They are still tool events: the result is the text after the last one.
    assert_eq!(
        final_results(&events),
        [(ChannelTurnOutcome::Completed, Some("Done.".into()))]
    );
    shutdown(&mut channel);

    // With a native plan in the turn, a todo tool stays an ordinary tool.
    let space = Space::new();
    let mut channel = spawn(space.plan("todowrite-native"));
    ready(&mut channel);
    channel.send_turn("turn", "input").unwrap();
    let events = ended(&mut channel);
    let plans: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::PlanUpdated { steps, .. } => Some(steps.len()),
            _ => None,
        })
        .collect();
    assert_eq!(plans, [1]);
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::ToolObserved { name, completed: true, payload, .. }
            if name == "other" && payload["title"] == "todowrite")));
    shutdown(&mut channel);
}
