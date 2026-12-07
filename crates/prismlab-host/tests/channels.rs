use prismlab_domain::{InstanceId, NativeSessionId, SessionId};
use prismlab_host::{
    ChannelError, ChannelEvent, ChannelLaunch, ChannelLaunchDenied, ChannelLaunchPolicy,
    ChannelPermissionDecision, ChannelPlanStep, ChannelPlanStepStatus, ChannelRuntime,
    ChannelTurnOutcome, NativeModelReport, NativeTurnError, SessionChannel, TurnErrorCategory,
    TurnErrorSource,
};
use prismlab_runtime::process::{ProcessLimits, WriteOutcome};
use serde_json::{Map, json};
use std::{
    ffi::OsString,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static SERIAL: AtomicU64 = AtomicU64::new(0);

#[path = "support/codex_approval_tests.rs"]
mod codex_approval_tests;
#[path = "support/codex_question_tests.rs"]
mod codex_question_tests;
#[path = "support/pinned_tests.rs"]
mod pinned_tests;
#[path = "support/reasoning_tests.rs"]
mod reasoning_tests;

#[test]
fn passive_mcp_startup_waits_for_exact_thread_ownership_without_queries() {
    use prismlab_runtime::codex::McpStartupStatus;
    let space = Space::new();
    let mut channel =
        SessionChannel::spawn(space.plan("codex", "tool-startup"), &Permit(true)).unwrap();
    let events = collect_until(&mut channel, |events| {
        events.iter().any(|event| {
            matches!(
                event,
                ChannelEvent::McpStartupStatus {
                    status: McpStartupStatus::Ready,
                    ..
                }
            )
        })
    });
    let ready = events
        .iter()
        .position(|event| matches!(event, ChannelEvent::Ready { .. }))
        .unwrap();
    let reported: Vec<_> = events
        .iter()
        .enumerate()
        .filter_map(|(index, event)| {
            if let ChannelEvent::McpStartupStatus {
                native_session,
                name,
                status,
            } = event
            {
                assert!(index > ready, "no observation before identity confirmation");
                assert_eq!(native_session.as_str(), "channel-thread");
                assert_eq!(name, "research_docs");
                Some(*status)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        reported,
        [McpStartupStatus::Starting, McpStartupStatus::Ready]
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::Unassociated { .. }))
    );
    assert!(channel.is_ready());
    assert!(!format!("{events:?}").contains("PRIVATE_MCP"));
    channel
        .send_turn("turn", "ordinary input remains available")
        .unwrap();
    ended(&mut channel);
    shutdown(&mut channel);
}

struct Space {
    root: PathBuf,
    work: PathBuf,
    private: PathBuf,
}
impl Space {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-channel-{}-{}",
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
    fn plan(&self, runtime: &str, behavior: &str) -> ChannelLaunch {
        let exe = std::env::current_exe()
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
            });
        ChannelLaunch {
            lab_session: SessionId::new("lab-session").unwrap(),
            attempt: "attempt-1".into(),
            instance: InstanceId::new("instance").unwrap(),
            runtime: if runtime == "codex" {
                ChannelRuntime::Codex
            } else {
                ChannelRuntime::Claude {
                    native_session: NativeSessionId::new("10000000-0000-4000-8000-000000000001")
                        .unwrap(),
                }
            },
            runtime_version: "synthetic-fixture".into(),
            executable: exe,
            arguments: vec![OsString::from(runtime), OsString::from(behavior)],
            environment: vec![],
            cwd: self.work.clone(),
            private_state: self.private.clone(),
            resume_native: None,
            codex_thread_options: Map::new(),
            limits: ProcessLimits::default(),
        }
    }
}
impl Drop for Space {
    fn drop(&mut self) {
        assert_eq!(self.root.parent(), Some(std::env::temp_dir().as_path()));
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
struct Permit(bool);
impl ChannelLaunchPolicy for Permit {
    fn authorize_channel(&self, _: &ChannelLaunch) -> Result<(), ChannelLaunchDenied> {
        if self.0 {
            Ok(())
        } else {
            Err(ChannelLaunchDenied)
        }
    }
}

fn collect_until(
    channel: &mut SessionChannel,
    predicate: impl Fn(&[ChannelEvent]) -> bool,
) -> Vec<ChannelEvent> {
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut events = vec![];
    while !predicate(&events) {
        assert!(Instant::now() < deadline, "channel timed out: {events:?}");
        events.extend(channel.poll(128, Duration::from_millis(50)));
    }
    events
}
fn input_ready(channel: &mut SessionChannel) -> Vec<ChannelEvent> {
    collect_until(channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::InputReady))
    })
}
fn ended(channel: &mut SessionChannel) -> Vec<ChannelEvent> {
    collect_until(channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
    })
}
fn ended_with_control_receipt(
    channel: &mut SessionChannel,
    control_write: u64,
    key: &str,
) -> Vec<ChannelEvent> {
    let events = collect_until(channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
            && events.iter().any(|event| {
                matches!(event, ChannelEvent::WriteCompleted { write_id, .. }
                    if *write_id == control_write)
            })
    });
    assert!(
        events.iter().any(|event| matches!(event,
            ChannelEvent::WriteCompleted {
                write_id,
                turn_key: Some(turn),
                outcome: WriteOutcome::Written { bytes },
            } if *write_id == control_write && turn == key && *bytes > 0
        )),
        "control receipts retain their own write ID and the active turn"
    );
    events
}
fn shutdown(channel: &mut SessionChannel) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let report = channel.shutdown(Duration::from_millis(200));
        if report.complete {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "shutdown did not finish: {report:?}"
        );
    }
}

#[test]
fn both_protocols_keep_two_conversation_turns_separate() {
    for runtime in ["codex", "claude"] {
        let space = Space::new();
        let mut channel = SessionChannel::spawn(space.plan(runtime, ""), &Permit(true)).unwrap();
        assert_eq!(
            channel.send_turn("early", "message"),
            Err(ChannelError::NotReady)
        );
        let initial = input_ready(&mut channel);
        if runtime == "claude" {
            assert!(
                channel.native_session().is_none(),
                "control handshake is not a native session confirmation"
            );
            assert!(
                !initial
                    .iter()
                    .any(|event| matches!(event, ChannelEvent::Ready { .. }))
            );
        }
        for key in ["lab-first", "lab-second"] {
            channel.send_turn(key, "synthetic input").unwrap();
            assert_eq!(
                channel.send_turn("overlap", "no"),
                Err(ChannelError::TurnActive)
            );
            let events = ended(&mut channel);
            assert!(events.iter().any(|event| matches!(event, ChannelEvent::InputAccepted { turn_key, .. } if turn_key == key)));
            assert!(events.iter().any(|event| matches!(event, ChannelEvent::TurnStarted { turn_key, .. } if turn_key == key)));
            assert!(events.iter().any(|event| matches!(event, ChannelEvent::AssistantText { turn_key, text, delta:true, .. } if turn_key == key && text == "Hello")));
            assert!(events.iter().any(|event| matches!(event, ChannelEvent::AssistantText { turn_key, text, delta:false, .. } if turn_key == key && text.starts_with("Hello "))));
            assert!(events.iter().any(|event| matches!(event, ChannelEvent::TurnEnded { turn_key, outcome:ChannelTurnOutcome::Completed, .. } if turn_key == key)));
            let final_results = events
                .iter()
                .filter_map(|event| match event {
                    ChannelEvent::FinalResult {
                        turn_key,
                        outcome,
                        result,
                    } => Some((turn_key.as_str(), *outcome, result.as_deref())),
                    _ => None,
                })
                .collect::<Vec<_>>();
            if runtime == "claude" {
                assert_eq!(
                    final_results,
                    [(key, ChannelTurnOutcome::Completed, Some("Hello"))]
                );
                assert!(!events.iter().any(|event| matches!(event,
                    ChannelEvent::AssistantText { message_id, .. }
                        if message_id == &format!("result-{key}"))));
            } else {
                assert!(final_results.is_empty());
            }
            assert!(!events.iter().any(|event| matches!(event, ChannelEvent::AssistantText { text, .. } if text.contains("not a public transcript"))));
            assert!(channel.native_session().is_some());
            assert!(channel.active_turn_key().is_none());
        }
        assert_eq!(
            channel.send_turn("lab-first", "duplicate"),
            Err(ChannelError::DuplicateTurn)
        );
        assert_eq!(
            channel.send_turn("empty", "  "),
            Err(ChannelError::InvalidInput)
        );
        shutdown(&mut channel);
    }
}

#[test]
fn claude_final_result_preserves_complete_text_status_and_existing_fallback() {
    const RESULT: &str =
        " \n{\"protocol\":\"test.final.v1\",\"summary\":\"complete final result\"}\n ";
    for (behavior, outcome, result) in [
        (
            "final-only-success",
            ChannelTurnOutcome::Completed,
            Some(RESULT),
        ),
        (
            "final-only-failure",
            ChannelTurnOutcome::Failed,
            Some(RESULT),
        ),
        ("final-only-missing", ChannelTurnOutcome::Completed, None),
    ] {
        let space = Space::new();
        let mut channel =
            SessionChannel::spawn(space.plan("claude", behavior), &Permit(true)).unwrap();
        input_ready(&mut channel);
        channel
            .send_turn("final-turn", "return the final frame")
            .unwrap();
        let events = ended(&mut channel);
        let finals = events
            .iter()
            .enumerate()
            .filter_map(|(index, event)| match event {
                ChannelEvent::FinalResult {
                    turn_key,
                    outcome,
                    result,
                } => Some((index, turn_key.as_str(), *outcome, result.as_deref())),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(finals.len(), 1);
        assert_eq!(
            (finals[0].1, finals[0].2, finals[0].3),
            ("final-turn", outcome, result)
        );
        let end = events
            .iter()
            .position(|event| {
                matches!(event,
                ChannelEvent::TurnEnded { turn_key, outcome: actual, usage }
                    if turn_key == "final-turn" && *actual == outcome
                    && usage.as_ref() == Some(&json!({
                        "source":"upstream", "scope":"turn_total", "token_coverage":"main_loop", "input_includes_cache":false,
                        "tokens":{"input_tokens":3,"output_tokens":2},"cost_usd":null,
                        "session_cost_usd":0.0
                    })))
            })
            .expect("the final result retains the native status and usage");
        assert!(finals[0].0 < end);
        let fallback = events.iter().find_map(|event| match event {
            ChannelEvent::AssistantText {
                turn_key,
                message_id,
                text,
                delta: false,
            } if turn_key == "final-turn" && message_id == "result-final-turn" => {
                Some(text.as_str())
            }
            _ => None,
        });
        assert_eq!(fallback, result);
        if result.is_none() {
            assert!(
                !events
                    .iter()
                    .any(|event| matches!(event, ChannelEvent::AssistantText { .. }))
            );
        }
        assert!(!format!("{:?}", events[finals[0].0]).contains("complete final result"));
        shutdown(&mut channel);
    }
}

#[test]
fn claude_replayed_results_before_echo_and_after_end_remain_unassociated() {
    let space = Space::new();
    let mut plan = space.plan("claude", "final-history");
    plan.resume_native =
        Some(NativeSessionId::new("10000000-0000-4000-8000-000000000001").unwrap());
    let mut channel = SessionChannel::spawn(plan, &Permit(true)).unwrap();
    input_ready(&mut channel);
    for key in ["resumed-first", "resumed-second"] {
        channel.send_turn(key, "use only this input").unwrap();
        let events = collect_until(&mut channel, |events| {
            events.iter().any(|event| {
                matches!(event,
                ChannelEvent::Unassociated { payload }
                    if payload["result"] == "late result after native end")
            })
        });
        for text in [
            "old result before input echo",
            "late result after native end",
        ] {
            assert!(events.iter().any(|event| matches!(event,
                ChannelEvent::Unassociated { payload } if payload["result"] == text)));
        }
        let finals = events
            .iter()
            .filter_map(|event| match event {
                ChannelEvent::FinalResult {
                    turn_key,
                    outcome,
                    result,
                } => Some((turn_key.as_str(), *outcome, result.as_deref())),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            finals,
            [(key, ChannelTurnOutcome::Completed, Some("Hello"))]
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
                .count(),
            1
        );
        assert!(channel.active_turn_key().is_none());
        assert!(channel.is_ready());
    }
    shutdown(&mut channel);
}

#[test]
fn claude_assistant_and_stream_frames_do_not_publish_final_results() {
    let space = Space::new();
    let mut channel = SessionChannel::spawn(space.plan("claude", "hold"), &Permit(true)).unwrap();
    input_ready(&mut channel);
    channel
        .send_turn("nonfinal", "wait for a native result")
        .unwrap();
    let events = collect_until(&mut channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::AssistantText { delta: false, .. }))
    });
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::AssistantText { delta: true, .. }))
    );
    assert!(!events.iter().any(|event| matches!(
        event,
        ChannelEvent::FinalResult { .. } | ChannelEvent::TurnEnded { .. }
    )));
    assert_eq!(channel.active_turn_key(), Some("nonfinal"));
    channel.interrupt("nonfinal").unwrap();
    let events = ended(&mut channel);
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::FinalResult {
            turn_key, outcome: ChannelTurnOutcome::Failed, result: None
        } if turn_key == "nonfinal")));
    shutdown(&mut channel);
}

#[test]
fn codex_tool_output_keeps_item_identity_deltas_and_terminal_snapshot() {
    let space = Space::new();
    let mut channel = SessionChannel::spawn(space.plan("codex", "tools"), &Permit(true)).unwrap();
    input_ready(&mut channel);
    channel.send_turn("lab-tools", "synthetic tools").unwrap();
    let events = ended(&mut channel);
    let deltas = events
        .iter()
        .filter_map(|event| match event {
            ChannelEvent::ToolOutput {
                turn_key,
                item_id,
                name,
                text,
                delta: true,
            } if turn_key == "lab-tools"
                && item_id == "command-1"
                && name == "commandExecution" =>
            {
                Some(text.as_str())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(deltas, ["first\n", "second\n"]);
    assert!(
        events.iter().any(|event| matches!(event,
        ChannelEvent::ToolObserved { turn_key, item_id, completed: true, payload, duration_ms: Some(37), .. }
            if turn_key == "lab-tools" && item_id == "command-1"
            && payload["exitCode"] == 2 && payload["aggregatedOutput"] == "final native snapshot"))
    );
    // Only a completed native item carries the runtime's own duration.
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::ToolObserved { item_id, completed: false, duration_ms: None, .. }
            if item_id == "command-1")));
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::ToolObserved { name, duration_ms: None, .. } if name == "futureTool")));
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::ToolOutput { item_id, name, text, .. }
            if item_id == "file-1" && name == "fileChange" && text == "native patch output\n")));
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::ToolObserved { name, .. } if name == "futureTool")));
    shutdown(&mut channel);
}

#[test]
fn idle_native_peers_close_cleanly_but_active_turns_are_not_relabelled_success() {
    for runtime in ["codex", "claude"] {
        for behavior in ["", "hold"] {
            let space = Space::new();
            let mut channel =
                SessionChannel::spawn(space.plan(runtime, behavior), &Permit(true)).unwrap();
            input_ready(&mut channel);
            channel.send_turn("last-turn", "synthetic input").unwrap();
            if behavior.is_empty() {
                ended(&mut channel);
            } else {
                collect_until(&mut channel, |events| {
                    events
                        .iter()
                        .any(|event| matches!(event, ChannelEvent::TurnStarted { .. }))
                });
            }
            // One batch may end before a slow process exit is observed; the
            // owner keeps calling until complete. The grace period started by
            // the first call is not renewed by later ones.
            let deadline = Instant::now() + Duration::from_secs(30);
            let mut events = vec![];
            let report = loop {
                let mut report = channel.shutdown(Duration::from_secs(2));
                events.append(&mut report.events);
                if report.complete {
                    break report;
                }
                assert!(
                    Instant::now() < deadline,
                    "{runtime}/{behavior}: {report:?}"
                );
            };
            assert_eq!(
                report.leader_exit.unwrap().success,
                behavior.is_empty(),
                "{runtime}/{behavior}: {report:?}"
            );
            assert!(events.iter().any(|event| matches!(event,
                ChannelEvent::ProcessExited(exit) if exit.success == behavior.is_empty())));
            assert!(!channel.is_ready());
        }
    }
}

#[test]
fn claude_tool_results_bind_the_original_tool_use_and_are_not_chat_input() {
    let space = Space::new();
    let mut channel = SessionChannel::spawn(space.plan("claude", "tools"), &Permit(true)).unwrap();
    input_ready(&mut channel);
    for key in ["lab-first", "lab-second"] {
        channel.send_turn(key, "synthetic tools").unwrap();
        let events = ended(&mut channel);
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, ChannelEvent::InputAccepted { .. }))
                .count(),
            1
        );
        assert!(events.iter().any(|event| matches!(event,
            ChannelEvent::ToolObserved { turn_key, name, completed: true, payload, duration_ms: None, .. }
                if turn_key == key && name == "Bash" && payload["is_error"] == true)));
        assert!(events.iter().any(|event| matches!(event,
            ChannelEvent::Unassociated { payload } if payload["tool_use_id"] == "unowned-tool")));
        if key == "lab-second" {
            assert!(events.iter().any(|event| matches!(event,
                ChannelEvent::ToolObserved { turn_key, item_id, payload, .. }
                    if turn_key == "lab-first" && item_id == "tool-1-a"
                    && payload["content"] == "late original tool result")));
        }
        assert!(
            events
                .iter()
                .all(|event| !format!("{event:?}").contains("native tool error"))
        );
    }
    shutdown(&mut channel);
}

#[test]
fn codex_lab_mcp_approval_is_bound_to_observed_item_not_free_description() {
    for decision in [
        ChannelPermissionDecision::AllowOnce,
        ChannelPermissionDecision::Deny,
    ] {
        let space = Space::new();
        let mut channel =
            SessionChannel::spawn(space.plan("codex", "mcp-known"), &Permit(true)).unwrap();
        input_ready(&mut channel);
        channel.send_turn("lab-mcp", "synthetic tool").unwrap();
        let events = collect_until(&mut channel, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::PermissionRequested { .. }))
        });
        let request = events
            .iter()
            .find_map(|event| match event {
                ChannelEvent::PermissionRequested {
                    request_id,
                    turn_key,
                    tool_item_id,
                    kind,
                    payload,
                } if turn_key == "lab-mcp" && kind == "mcp__prismlab__lab_submit" => {
                    assert_eq!(payload["summary"], "ready");
                    assert_eq!(tool_item_id.as_deref(), Some("mcp-1"));
                    assert!(payload.get("_meta").is_none());
                    Some(request_id.clone())
                }
                _ => None,
            })
            .expect("exact native tool parameters must reach the existing approval gate");
        let receipt = channel.answer_permission(&request, decision).unwrap();
        let events = ended_with_control_receipt(&mut channel, receipt, "lab-mcp");
        assert!(events.iter().any(|event| matches!(event,
            ChannelEvent::ToolObserved { name, completed: true, payload, .. }
                if name == "mcpToolCall" && payload["status"] == if decision == ChannelPermissionDecision::AllowOnce { "completed" } else { "failed" })));
        shutdown(&mut channel);
    }
}

#[test]
fn codex_unmatched_or_ambiguous_mcp_tools_cannot_be_approved() {
    for behavior in [
        "mcp-ambiguous",
        "mcp-unknown-ambiguous",
        "mcp-foreign-server",
        "mcp-unsupported-tool",
        "mcp-mismatch",
        "mcp-missing-item",
    ] {
        let space = Space::new();
        let mut channel =
            SessionChannel::spawn(space.plan("codex", behavior), &Permit(true)).unwrap();
        input_ready(&mut channel);
        channel.send_turn("lab-mcp", "synthetic tool").unwrap();
        let events = ended(&mut channel);
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ChannelEvent::PermissionRequested { .. }))
        );
        assert!(events.iter().any(|event| matches!(
            event,
            ChannelEvent::Diagnostic {
                code: "native_mcp_approval_not_supported"
            }
        )));
        shutdown(&mut channel);
    }
}

#[test]
fn codex_continuation_and_revision_approvals_keep_exact_tool_and_arguments() {
    for (behavior, tool, arguments) in [
        (
            "mcp-continue",
            "lab_continue_task",
            json!({"task_id":"existing-task","expected_version":"7",
            "revision":2,"instance_id":"selected-executor","reason":"complete requested checks"}),
        ),
        (
            "mcp-deliver-revision",
            "lab_deliver_revision",
            json!({"task_id":"existing-task","expected_version":"7",
            "revision":2,"run_id":"existing-run","reason":"apply the clarified acceptance criteria"}),
        ),
        (
            "mcp-adopt-revision",
            "lab_adopt_revision",
            json!({"revision":2}),
        ),
    ] {
        for decision in [
            ChannelPermissionDecision::AllowOnce,
            ChannelPermissionDecision::Deny,
        ] {
            let space = Space::new();
            let mut channel =
                SessionChannel::spawn(space.plan("codex", behavior), &Permit(true)).unwrap();
            input_ready(&mut channel);
            channel
                .send_turn("continue", "synthetic continuation")
                .unwrap();
            let events = collect_until(&mut channel, |events| {
                events
                    .iter()
                    .any(|event| matches!(event, ChannelEvent::PermissionRequested { .. }))
            });
            let request = events
                .iter()
                .find_map(|event| match event {
                    ChannelEvent::PermissionRequested {
                        request_id,
                        kind,
                        payload,
                        ..
                    } if kind == &format!("mcp__prismlab__{tool}") => {
                        assert_eq!(payload, &arguments);
                        Some(request_id.clone())
                    }
                    _ => None,
                })
                .expect("the known continuation tool must reach its real approval gate");
            let receipt = channel.answer_permission(&request, decision).unwrap();
            ended_with_control_receipt(&mut channel, receipt, "continue");
            shutdown(&mut channel);
        }
    }
}

#[test]
fn codex_mcp_item_must_still_be_open_and_unique_when_allowing() {
    for (behavior, expected) in [
        (
            "mcp-completed-before-answer",
            ChannelError::UnknownPermission,
        ),
        (
            "mcp-ambiguous-before-answer",
            ChannelError::NeedsReconciliation,
        ),
    ] {
        let space = Space::new();
        let mut channel =
            SessionChannel::spawn(space.plan("codex", behavior), &Permit(true)).unwrap();
        input_ready(&mut channel);
        channel.send_turn("lab-mcp", "synthetic tool").unwrap();
        let events = collect_until(&mut channel, |events| {
            events.iter().any(|event| {
                matches!(event,
                ChannelEvent::ToolObserved { item_id, completed, .. }
                    if (item_id == "mcp-1" && *completed) || item_id == "mcp-2")
            })
        });
        let request = events
            .iter()
            .find_map(|event| match event {
                ChannelEvent::PermissionRequested { request_id, .. } => Some(request_id.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            channel.answer_permission(&request, ChannelPermissionDecision::AllowOnce),
            Err(expected)
        );
        let receipt = channel
            .answer_permission(&request, ChannelPermissionDecision::Deny)
            .unwrap();
        ended_with_control_receipt(&mut channel, receipt, "lab-mcp");
        shutdown(&mut channel);
    }
}

#[test]
fn both_protocols_request_one_explicit_permission_and_allow_or_deny_once() {
    for (runtime, decision) in [
        ("codex", ChannelPermissionDecision::Deny),
        ("claude", ChannelPermissionDecision::AllowOnce),
    ] {
        let space = Space::new();
        let mut channel =
            SessionChannel::spawn(space.plan(runtime, "permission"), &Permit(true)).unwrap();
        input_ready(&mut channel);
        let input_write = channel.send_turn("turn", "read synthetic").unwrap();
        let events = collect_until(&mut channel, |events| {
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
        assert!(events.iter().any(|event| matches!(event,
            ChannelEvent::PermissionRequested { tool_item_id: Some(item), .. }
                if item == if runtime == "claude" { "tool-1" } else { "command-1" }
        )));
        let permission_write = channel.answer_permission(&id, decision).unwrap();
        assert_ne!(permission_write, input_write);
        assert_eq!(
            channel.answer_permission(&id, decision),
            Err(ChannelError::UnknownPermission)
        );
        let end = ended_with_control_receipt(&mut channel, permission_write, "turn");
        let resolved = end
            .iter()
            .position(|event| {
                matches!(event,
                    ChannelEvent::PermissionResolved { request_id, turn_key }
                        if request_id == &id && turn_key == "turn"
                )
            })
            .expect("the native permission resolution must be correlated after a local answer");
        let subsequent_output = end.iter().position(|event| matches!(event,
            ChannelEvent::AssistantText { message_id, .. } if message_id == "permission-result"
        )).unwrap();
        let ended = end
            .iter()
            .position(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
            .unwrap();
        assert!(
            resolved < subsequent_output && subsequent_output < ended,
            "native resolution must be reported when received, not inferred at turn end"
        );
        assert!(
            channel.is_ready(),
            "permission resolution must leave the same conversation usable: {end:?}"
        );
        shutdown(&mut channel);
    }
}

#[test]
fn interrupts_are_requests_until_the_matching_native_turn_ends() {
    for runtime in ["codex", "claude"] {
        let space = Space::new();
        let mut channel =
            SessionChannel::spawn(space.plan(runtime, "hold"), &Permit(true)).unwrap();
        input_ready(&mut channel);
        let input_write = channel.send_turn("held", "synthetic input").unwrap();
        collect_until(&mut channel, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::TurnStarted { .. }))
        });
        assert_eq!(channel.interrupt("other"), Err(ChannelError::TurnNotActive));
        let interrupt_write = channel.interrupt("held").unwrap();
        assert_ne!(interrupt_write, input_write);
        assert_eq!(channel.active_turn_key(), Some("held"));
        let events = ended_with_control_receipt(&mut channel, interrupt_write, "held");
        // Codex reports `interrupted`; Claude's interrupt ends in an error
        // result, which after this Lab stop request is an interruption.
        assert!(events.iter().any(|event| matches!(
            event,
            ChannelEvent::TurnEnded {
                outcome: ChannelTurnOutcome::Interrupted,
                ..
            }
        )));
        shutdown(&mut channel);
    }
}

/// HOST_CONTRACTS §7: after a Lab stop request a native success that won the
/// race stays `Completed`, while a native error result is `Interrupted`.
#[test]
fn a_stop_race_keeps_native_success_and_records_a_native_failure_as_interrupted() {
    for (runtime, behavior, expected) in [
        ("claude", "interrupt-success", ChannelTurnOutcome::Completed),
        (
            "claude",
            "interrupt-failure",
            ChannelTurnOutcome::Interrupted,
        ),
        (
            "codex",
            "interrupt-failure",
            ChannelTurnOutcome::Interrupted,
        ),
    ] {
        let space = Space::new();
        let mut channel =
            SessionChannel::spawn(space.plan(runtime, behavior), &Permit(true)).unwrap();
        input_ready(&mut channel);
        channel.send_turn("racing", "synthetic input").unwrap();
        collect_until(&mut channel, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::TurnStarted { .. }))
        });
        channel.interrupt("racing").unwrap();
        let events = ended(&mut channel);
        assert!(
            events.iter().any(|event| matches!(event,
                ChannelEvent::TurnEnded { turn_key, outcome, .. }
                    if turn_key == "racing" && *outcome == expected
            )),
            "{runtime} {behavior}: {events:?}"
        );
        // A failure reason belongs only to a turn that still ends failed.
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ChannelEvent::TurnError { .. })),
            "{runtime} {behavior}: {events:?}"
        );
        shutdown(&mut channel);
    }
}

/// The same native failures without a stop request remain failures.
#[test]
fn native_failures_without_a_stop_request_stay_failed() {
    for (runtime, behavior) in [("claude", "final-only-failure"), ("codex", "turn-failure")] {
        let space = Space::new();
        let mut channel =
            SessionChannel::spawn(space.plan(runtime, behavior), &Permit(true)).unwrap();
        input_ready(&mut channel);
        channel.send_turn("failing", "synthetic input").unwrap();
        let events = ended(&mut channel);
        assert!(
            events.iter().any(|event| matches!(event,
                ChannelEvent::TurnEnded { turn_key, outcome: ChannelTurnOutcome::Failed, .. }
                    if turn_key == "failing"
            )),
            "{runtime} {behavior}: {events:?}"
        );
        assert!(
            events.iter().any(|event| matches!(event,
                ChannelEvent::TurnError { turn_key, .. } if turn_key == "failing")),
            "{runtime} {behavior}: {events:?}"
        );
        shutdown(&mut channel);
    }
}

/// CONFIG DESIGN §6.2: the observed model is what the handshake reported
/// (Codex thread result, Claude `system/init`), bounded; never inferred.
#[test]
fn handshakes_report_the_native_model_selection_once_observed() {
    let space = Space::new();
    let mut plan = space.plan("codex", "model-echo");
    plan.codex_thread_options
        .insert("model".into(), json!("requested-model"));
    plan.codex_thread_options
        .insert("modelProvider".into(), json!("prismlab"));
    let mut channel = SessionChannel::spawn(plan, &Permit(true)).unwrap();
    assert_eq!(channel.native_model(), None, "nothing before the handshake");
    input_ready(&mut channel);
    assert_eq!(
        channel.native_model(),
        Some(NativeModelReport {
            reasoning_effort: None,
            model: Some("requested-model".into()),
            provider: Some("prismlab".into()),
        })
    );
    shutdown(&mut channel);
    for (behavior, expected) in [
        ("", NativeModelReport::default()),
        ("model-invalid", NativeModelReport::default()),
    ] {
        let space = Space::new();
        let mut channel =
            SessionChannel::spawn(space.plan("codex", behavior), &Permit(true)).unwrap();
        input_ready(&mut channel);
        assert_eq!(channel.native_model(), Some(expected), "{behavior}");
        shutdown(&mut channel);
    }
    let space = Space::new();
    let mut channel =
        SessionChannel::spawn(space.plan("claude", "model-echo"), &Permit(true)).unwrap();
    input_ready(&mut channel);
    assert_eq!(channel.native_model(), None, "init arrives with the input");
    channel.send_turn("first", "synthetic input").unwrap();
    ended(&mut channel);
    assert_eq!(
        channel.native_model(),
        Some(NativeModelReport {
            reasoning_effort: None,
            model: Some("fixture-claude-model".into()),
            provider: None,
        })
    );
    shutdown(&mut channel);
}

#[test]
fn rejects_unapproved_or_overriding_launches_and_redacts_debug() {
    let space = Space::new();
    let mut plan = space.plan("codex", "");
    assert!(matches!(
        SessionChannel::spawn(plan.clone(), &Permit(false)),
        Err(ChannelError::LaunchDenied)
    ));
    plan.codex_thread_options
        .insert("threadId".into(), json!("external-session"));
    assert!(matches!(
        SessionChannel::spawn(plan, &Permit(true)),
        Err(ChannelError::InvalidLaunch)
    ));
    let mut plan = space.plan("codex", "");
    plan.private_state = plan.cwd.clone();
    assert!(matches!(
        SessionChannel::spawn(plan, &Permit(true)),
        Err(ChannelError::InvalidLaunch)
    ));
    assert!(!format!("{:?}", space.plan("codex", "sensitive-argument")).contains("sensitive"));
    assert!(
        !format!(
            "{:?}",
            ChannelEvent::AssistantText {
                turn_key: "t".into(),
                message_id: "m".into(),
                text: "sensitive-output".into(),
                delta: false
            }
        )
        .contains("sensitive-output")
    );
}

#[test]
fn native_reasoning_streams_and_snapshots_share_an_item_without_becoming_prose() {
    for runtime in ["claude", "codex"] {
        let space = Space::new();
        let mut channel =
            SessionChannel::spawn(space.plan(runtime, "console"), &Permit(true)).unwrap();
        input_ready(&mut channel);
        for key in ["console-first", "console-second"] {
            channel.send_turn(key, "synthetic console").unwrap();
            let events = ended(&mut channel);
            let mut value = String::new();
            let mut identity = None;
            let mut saw_delta = false;
            let mut saw_snapshot = false;
            for event in &events {
                if let ChannelEvent::Reasoning {
                    turn_key,
                    item_id,
                    text,
                    delta,
                    completed,
                } = event
                {
                    assert_eq!(turn_key, key);
                    if let Some(id) = &identity {
                        assert_eq!(item_id, id);
                    } else {
                        identity = Some(item_id.clone());
                    }
                    if *delta {
                        value.push_str(text);
                        saw_delta = true;
                    } else {
                        if !text.is_empty() {
                            assert_eq!(
                                &value, text,
                                "snapshot replaces the already emitted stream"
                            );
                            saw_snapshot = true;
                        }
                        value.clone_from(text);
                    }
                    if *completed {
                        assert!(!value.is_empty());
                    }
                }
            }
            assert!(saw_delta && saw_snapshot);
            assert_eq!(value, "Inspect the inputs.\nChoose the smallest change.");
            assert!(!events.iter().any(|event| matches!(event,
                ChannelEvent::AssistantText { text, .. } if text.contains("Inspect the inputs"))));
            assert_console_private_data_dropped(&events);
            assert!(channel.is_ready());
        }
        shutdown(&mut channel);
    }
}

fn assert_console_private_data_dropped(events: &[ChannelEvent]) {
    for event in events {
        assert!(!format!("{event:?}").contains("PRIVATE_"));
        let value = match event {
            ChannelEvent::Reasoning { text, .. } | ChannelEvent::AssistantText { text, .. } => {
                text.clone()
            }
            ChannelEvent::Unassociated { payload }
            | ChannelEvent::ToolObserved { payload, .. }
            | ChannelEvent::UsageUpdated { usage: payload, .. } => payload.to_string(),
            ChannelEvent::PlanUpdated { steps, .. } => steps
                .iter()
                .map(|step| step.text.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            _ => String::new(),
        };
        assert!(
            !value.contains("PRIVATE_"),
            "raw private payload crossed the channel"
        );
    }
}

#[test]
fn codex_plan_usage_are_owned_allowlisted_and_per_turn() {
    for behavior in [
        "console",
        "console-invalid-usage",
        "console-foreign",
        "console-invalid-display",
    ] {
        let space = Space::new();
        let mut channel =
            SessionChannel::spawn(space.plan("codex", behavior), &Permit(true)).unwrap();
        input_ready(&mut channel);
        channel
            .send_turn("console-turn", "synthetic console")
            .unwrap();
        let events = ended(&mut channel);
        let plans = events
            .iter()
            .filter_map(|event| match event {
                ChannelEvent::PlanUpdated { turn_key, steps } => {
                    assert_eq!(turn_key, "console-turn");
                    Some(steps)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(plans.len(), 1);
        assert_eq!(
            plans[0],
            &vec![
                ChannelPlanStep {
                    text: "Read".into(),
                    status: ChannelPlanStepStatus::Completed
                },
                ChannelPlanStep {
                    text: "Implement".into(),
                    status: ChannelPlanStepStatus::InProgress
                },
                ChannelPlanStep {
                    text: "Test".into(),
                    status: ChannelPlanStepStatus::Pending
                },
            ]
        );
        let usage = events
            .iter()
            .filter_map(|event| match event {
                ChannelEvent::UsageUpdated { turn_key, usage } => {
                    assert_eq!(turn_key, "console-turn");
                    Some(usage)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            usage[0],
            &json!({"source":"upstream","scope":"turn_total","token_coverage":"native_turn","input_includes_cache":true,
                "input_tokens":120,"output_tokens":30,"cache_read_input_tokens":null,"cache_creation_input_tokens":null,
                "cost_usd":null,"cost_source":"unknown"})
        );
        if behavior == "console-invalid-usage" {
            assert_eq!(
                usage[1],
                &json!({"source":"upstream","scope":"turn_total","token_coverage":"native_turn","input_includes_cache":true,
                    "input_tokens":999,"output_tokens":null,"cache_read_input_tokens":null,"cache_creation_input_tokens":null,
                    "cost_usd":null,"cost_source":"unknown"})
            );
        }
        assert_console_private_data_dropped(&events);
        assert!(events.iter().any(|event| matches!(
            event,
            ChannelEvent::Diagnostic {
                code: "native_unknown_notification"
            }
        )));
        if behavior == "console-foreign" {
            assert!(events.iter().any(|event| matches!(
                event,
                ChannelEvent::Diagnostic {
                    code: "native_protocol_error"
                }
            )));
            assert!(!events.iter().any(|event| matches!(event,
                ChannelEvent::Reasoning { item_id, .. } if item_id == "reason-other")));
        } else {
            assert!(
                channel.is_ready(),
                "invalid optional console data cannot fault the channel"
            );
            assert!(events.iter().any(|event| matches!(
                event,
                ChannelEvent::TurnEnded {
                    outcome: ChannelTurnOutcome::Completed,
                    ..
                }
            )));
        }
        if behavior == "console-invalid-display" {
            assert_eq!(
                events
                    .iter()
                    .filter(|event| matches!(
                        event,
                        ChannelEvent::Diagnostic {
                            code: "native_console_update_dropped"
                        }
                    ))
                    .count(),
                4
            );
        }
        shutdown(&mut channel);
    }
}

#[test]
fn claude_cost_without_token_usage_is_still_reported() {
    let space = Space::new();
    let mut channel =
        SessionChannel::spawn(space.plan("claude", "console-cost-only"), &Permit(true)).unwrap();
    input_ready(&mut channel);
    channel.send_turn("cost-turn", "synthetic console").unwrap();
    let events = ended(&mut channel);
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::TurnEnded { usage: Some(usage), .. }
            if usage == &json!({"source":"upstream","scope":"turn_total","token_coverage":"main_loop","input_includes_cache":false,
                "tokens":null,"cost_usd":null,"session_cost_usd":0.05}))));
    shutdown(&mut channel);
}

#[test]
fn console_event_debug_redacts_ids_text_and_usage() {
    let steps = vec![ChannelPlanStep {
        text: "PRIVATE_STEP".into(),
        status: ChannelPlanStepStatus::Pending,
    }];
    assert!(!format!("{steps:?}").contains("PRIVATE_"));
    for event in [
        ChannelEvent::Reasoning {
            turn_key: "PRIVATE_TURN".into(),
            item_id: "PRIVATE_ITEM".into(),
            text: "PRIVATE_REASONING".into(),
            delta: true,
            completed: false,
        },
        ChannelEvent::PlanUpdated {
            turn_key: "PRIVATE_TURN".into(),
            steps,
        },
        ChannelEvent::UsageUpdated {
            turn_key: "PRIVATE_TURN".into(),
            usage: json!({"private":"PRIVATE_USAGE"}),
        },
    ] {
        assert!(!format!("{event:?}").contains("PRIVATE_"));
    }
}

#[test]
fn codex_benign_notifications_do_not_produce_diagnostics_or_transcript_payloads() {
    let space = Space::new();
    let mut channel =
        SessionChannel::spawn(space.plan("codex", "benign-notifications"), &Permit(true)).unwrap();
    input_ready(&mut channel);
    channel.send_turn("benign", "synthetic").unwrap();
    let events = ended(&mut channel);
    assert!(!events.iter().any(|event| matches!(
        event,
        ChannelEvent::Diagnostic { .. } | ChannelEvent::Unassociated { .. }
    )));
    assert_console_private_data_dropped(&events);
    assert!(channel.is_ready());
    shutdown(&mut channel);
}

#[test]
fn claude_child_tools_keep_start_approval_result_while_child_prose_is_excluded() {
    let space = Space::new();
    let mut channel =
        SessionChannel::spawn(space.plan("claude", "child-tools"), &Permit(true)).unwrap();
    input_ready(&mut channel);
    channel.send_turn("child-tool-turn", "synthetic").unwrap();
    let mut events = collect_until(&mut channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::PermissionRequested { .. }))
    });
    let request = events
        .iter()
        .find_map(|event| match event {
            ChannelEvent::PermissionRequested {
                request_id,
                tool_item_id,
                turn_key,
                ..
            } => {
                assert_eq!(tool_item_id.as_deref(), Some("child-read-1"));
                assert_eq!(turn_key, "child-tool-turn");
                Some(request_id.clone())
            }
            _ => None,
        })
        .unwrap();
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::ToolObserved { turn_key, item_id, name, completed:false, payload, .. }
            if turn_key == "child-tool-turn" && item_id == "child-read-1" && name == "Read"
                && payload["input"]["file_path"] == "synthetic-child.txt")));
    let write = channel
        .answer_permission(&request, ChannelPermissionDecision::AllowOnce)
        .unwrap();
    events.extend(ended_with_control_receipt(
        &mut channel,
        write,
        "child-tool-turn",
    ));
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::ToolObserved { turn_key, item_id, name, completed:true, payload, .. }
            if turn_key == "child-tool-turn" && item_id == "child-read-1" && name == "Read"
                && payload["content"] == "synthetic child result")));
    assert!(events.iter().any(|event| matches!(event,
        ChannelEvent::AssistantText { message_id, text, delta:true, .. }
            if message_id == "msg-1" && text == "Root continued")));
    assert!(!events.iter().any(|event| matches!(
        event,
        ChannelEvent::Diagnostic { .. }
            | ChannelEvent::Unassociated { .. }
            | ChannelEvent::Reasoning { .. }
    )));
    assert_console_private_data_dropped(&events);
    shutdown(&mut channel);
}

#[test]
fn claude_mixed_thinking_packets_reuse_stream_ids_and_complete_before_turn_end() {
    for behavior in [
        "thinking-packets",
        "thinking-packets-no-uuid",
        "thinking-batch",
        "thinking-snapshots",
        "thinking-snapshot-batch",
    ] {
        let space = Space::new();
        let mut channel =
            SessionChannel::spawn(space.plan("claude", behavior), &Permit(true)).unwrap();
        input_ready(&mut channel);
        for (sequence, key) in [(1, "thinking-one"), (2, "thinking-two")] {
            channel.send_turn(key, "synthetic").unwrap();
            let events = ended(&mut channel);
            let mut items = std::collections::BTreeMap::<String, (String, usize)>::new();
            let end = events
                .iter()
                .position(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
                .unwrap();
            for (position, event) in events.iter().enumerate() {
                if let ChannelEvent::Reasoning {
                    turn_key,
                    item_id,
                    text,
                    delta,
                    completed,
                } = event
                {
                    assert_eq!(turn_key, key);
                    assert!(position < end);
                    let item = items.entry(item_id.clone()).or_default();
                    assert!(
                        item.1 == 0 || (!delta && *completed),
                        "after stop only an authoritative snapshot can correct the text"
                    );
                    if *delta {
                        item.0.push_str(text);
                    } else {
                        item.0.clone_from(text);
                    }
                    item.1 += usize::from(*completed);
                    assert!(!text.contains("LATE_DELTA"));
                }
            }
            assert_eq!(items.len(), 2);
            for ordinal in [0, 1] {
                let item = items
                    .get(&format!("thinking:thoughts-{sequence}:{ordinal}"))
                    .unwrap();
                assert_eq!(item.0, format!("thought {} without newline", ordinal + 1));
                let completions = if behavior.starts_with("thinking-snapshot")
                    || (ordinal == 1 && behavior.starts_with("thinking-packets"))
                {
                    1
                } else {
                    2
                };
                assert_eq!(
                    item.1, completions,
                    "stop flushes and final snapshot corrects exactly once"
                );
            }
            assert_console_private_data_dropped(&events);
        }
        shutdown(&mut channel);
    }
}

#[test]
fn empty_reasoning_produces_no_events_and_native_completion_preserves_pending_text() {
    for runtime in ["claude", "codex"] {
        let space = Space::new();
        let mut channel =
            SessionChannel::spawn(space.plan(runtime, "empty-reasoning"), &Permit(true)).unwrap();
        input_ready(&mut channel);
        channel.send_turn("empty", "synthetic").unwrap();
        let events = ended(&mut channel);
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ChannelEvent::Reasoning { .. }))
        );
        shutdown(&mut channel);
    }
    let space = Space::new();
    let mut channel =
        SessionChannel::spawn(space.plan("codex", "reasoning-end"), &Permit(true)).unwrap();
    input_ready(&mut channel);
    channel.send_turn("reason-end", "synthetic").unwrap();
    let events = ended(&mut channel);
    let reasoning = events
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
        .collect::<Vec<_>>();
    assert_eq!(
        reasoning,
        [
            ("delta-only", "tail without newline", true, false),
            ("delta-only", "", true, true),
            ("snapshot-only", "snapshot without newline", false, true),
        ]
    );
    shutdown(&mut channel);
}

#[test]
fn claude_split_then_whole_snapshot_updates_existing_plaintext_ordinals() {
    let space = Space::new();
    let mut channel =
        SessionChannel::spawn(space.plan("claude", "thinking-mixed"), &Permit(true)).unwrap();
    input_ready(&mut channel);
    channel.send_turn("mixed", "synthetic").unwrap();
    let events = ended(&mut channel);
    let mut items = std::collections::BTreeMap::<String, String>::new();
    let mut finals = std::collections::BTreeMap::<String, usize>::new();
    for event in &events {
        if let ChannelEvent::Reasoning {
            item_id,
            text,
            delta,
            completed,
            ..
        } = event
        {
            if *delta {
                items.entry(item_id.clone()).or_default().push_str(text);
            } else {
                items.insert(item_id.clone(), text.clone());
            }
            if *completed && !delta {
                *finals.entry(item_id.clone()).or_default() += 1;
            }
        }
    }
    assert_eq!(
        items,
        std::collections::BTreeMap::from([
            ("thinking:thoughts-1:0".into(), "A-final".into()),
            ("thinking:thoughts-1:1".into(), "B-final".into()),
        ])
    );
    assert_eq!(
        finals["thinking:thoughts-1:0"], 2,
        "split then a newer whole snapshot both apply"
    );
    assert_eq!(finals["thinking:thoughts-1:1"], 1);
    assert_console_private_data_dropped(&events);
    shutdown(&mut channel);
}

#[test]
fn codex_usage_without_turn_or_from_history_does_not_fault_or_expose_payloads() {
    for resume in [false, true] {
        let space = Space::new();
        let mut plan = space.plan("codex", "usage-replay");
        if resume {
            plan.resume_native = Some(NativeSessionId::new("owned-exact-thread").unwrap());
        }
        let mut channel = SessionChannel::spawn(plan, &Permit(true)).unwrap();
        let mut events = input_ready(&mut channel);
        for key in ["fresh-one", "fresh-two"] {
            channel.send_turn(key, "synthetic").unwrap();
            events.extend(ended(&mut channel));
            assert!(channel.is_ready());
        }
        assert!(!events.iter().any(|event| matches!(
            event,
            ChannelEvent::UsageUpdated { .. }
                | ChannelEvent::Diagnostic {
                    code: "native_protocol_error"
                }
        )));
        assert!(events.iter().any(|event| matches!(event,
            ChannelEvent::Unassociated { payload } if payload == &json!({"type":"codex_unassociated_usage"}))));
        assert_console_private_data_dropped(&events);
        shutdown(&mut channel);
    }
}

#[test]
fn exact_codex_resume_and_unaccepted_turn_failure_keep_their_meaning() {
    let space = Space::new();
    let mut plan = space.plan("codex", "rejected");
    plan.resume_native = Some(NativeSessionId::new("owned-exact-thread").unwrap());
    let mut channel = SessionChannel::spawn(plan, &Permit(true)).unwrap();
    let mut events = input_ready(&mut channel);
    if !events
        .iter()
        .any(|event| matches!(event, ChannelEvent::Ready { .. }))
    {
        events.extend(collect_until(&mut channel, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::Ready { .. }))
        }));
    }
    assert_eq!(
        channel.native_session().unwrap().as_str(),
        "owned-exact-thread"
    );
    channel.send_turn("failed", "synthetic").unwrap();
    let events = ended(&mut channel);
    assert!(!events.iter().any(|event| matches!(
        event,
        ChannelEvent::InputAccepted { .. } | ChannelEvent::TurnStarted { .. }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ChannelEvent::TurnEnded {
            outcome: ChannelTurnOutcome::Failed,
            ..
        }
    )));
    shutdown(&mut channel);
}

#[test]
fn codex_resume_status_before_response_keeps_failed_history_and_accepts_new_input() {
    let space = Space::new();
    let mut plan = space.plan("codex", "resume-status-valid");
    plan.resume_native = Some(NativeSessionId::new("owned-exact-thread").unwrap());
    plan.codex_thread_options
        .insert("model".into(), json!("new-authorized-model"));
    let mut channel = SessionChannel::spawn(plan, &Permit(true)).unwrap();
    let mut events = input_ready(&mut channel);
    assert!(
        channel.is_ready(),
        "a pre-response status poisoned the channel: {events:?}"
    );
    assert_eq!(
        channel.native_session().unwrap().as_str(),
        "owned-exact-thread"
    );
    assert_eq!(
        channel.native_model().unwrap().model.as_deref(),
        Some("new-authorized-model")
    );
    assert!(!events.iter().any(|event| matches!(
        event,
        ChannelEvent::TurnStarted { .. }
            | ChannelEvent::TurnEnded { .. }
            | ChannelEvent::AssistantText { .. }
            | ChannelEvent::TurnError { .. }
            | ChannelEvent::Diagnostic {
                code: "native_protocol_error"
            }
    )));
    for key in ["retry-one", "retry-two"] {
        channel
            .send_turn(key, "new bounded synthetic input")
            .unwrap();
        let turn = ended(&mut channel);
        assert!(turn.iter().any(|event| matches!(event,
            ChannelEvent::InputAccepted { turn_key, .. } if turn_key == key)));
        assert!(turn.iter().any(|event| matches!(event,
            ChannelEvent::TurnEnded { turn_key, outcome: ChannelTurnOutcome::Completed, .. }
                if turn_key == key)));
        events.extend(turn);
        assert!(channel.is_ready());
    }
    assert!(!format!("{events:?}").contains("synthetic previous upstream EOF"));
    shutdown(&mut channel);
}

#[test]
fn codex_resume_status_protocol_errors_cannot_be_hidden_by_a_later_successful_response() {
    for (behavior, resume) in [
        ("resume-status-foreign", true),
        ("resume-status-malformed", true),
        ("resume-status-unsolicited", false),
    ] {
        let space = Space::new();
        let mut plan = space.plan("codex", behavior);
        if resume {
            plan.resume_native = Some(NativeSessionId::new("owned-exact-thread").unwrap());
        }
        let mut channel = SessionChannel::spawn(plan, &Permit(true)).unwrap();
        let events = collect_until(&mut channel, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::ProcessExited(_)))
        });
        assert!(
            events.iter().any(|event| matches!(
                event,
                ChannelEvent::Diagnostic {
                    code: "native_protocol_error"
                }
            )),
            "{behavior}: {events:?}"
        );
        assert!(
            !events.iter().any(|event| matches!(
                event,
                ChannelEvent::InputReady | ChannelEvent::Ready { .. }
            )),
            "{behavior}: {events:?}"
        );
        assert!(
            channel.native_session().is_some(),
            "the late response still retains native identity for reconciliation"
        );
        assert_eq!(
            channel.send_turn("blocked", "do not send"),
            Err(ChannelError::NeedsReconciliation)
        );
        shutdown(&mut channel);
    }
}

#[test]
fn foreign_native_output_is_retained_unassociated_and_blocks_more_work() {
    let space = Space::new();
    let mut channel = SessionChannel::spawn(space.plan("codex", "foreign"), &Permit(true)).unwrap();
    input_ready(&mut channel);
    channel.send_turn("first", "synthetic").unwrap();
    let events = ended(&mut channel);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::Unassociated { .. }))
    );
    assert!(!events.iter().any(|event| matches!(event, ChannelEvent::AssistantText { text, .. } if text == "must not be attached")));
    assert_eq!(
        channel.send_turn("second", "no"),
        Err(ChannelError::NeedsReconciliation)
    );
    assert!(channel.poll(0, Duration::ZERO).is_empty());
    shutdown(&mut channel);
}

#[test]
fn process_exit_is_reported_after_its_last_messages_without_manual_shutdown() {
    let space = Space::new();
    let mut channel = SessionChannel::spawn(space.plan("codex", "exit"), &Permit(true)).unwrap();
    input_ready(&mut channel);
    channel.send_turn("last", "synthetic").unwrap();
    let events = collect_until(&mut channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::ProcessExited(_)))
    });
    let end = events
        .iter()
        .position(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
        .unwrap();
    let exit = events
        .iter()
        .position(|event| matches!(event, ChannelEvent::ProcessExited(_)))
        .unwrap();
    assert!(end < exit);
    assert!(!channel.is_ready());
    shutdown(&mut channel);
}
/// Contains a JSON-escaped quote and backslash and URL-reserved characters,
/// so each spelling of the launch value is exercised.
const ENV_SECRET: &str = "fx\\sec\"ret/9876+tok";
const HIDDEN: &str = "[环境变量或凭据已隐藏]";

fn failed_turn(runtime: &str, behavior: &str) -> (Vec<ChannelEvent>, NativeTurnError) {
    let space = Space::new();
    let mut plan = space.plan(runtime, behavior);
    plan.environment = vec![(
        OsString::from("SYNTHETIC_SECRET"),
        OsString::from(ENV_SECRET),
    )];
    let mut channel = SessionChannel::spawn(plan, &Permit(true)).unwrap();
    input_ready(&mut channel);
    channel.send_turn("failing", "synthetic").unwrap();
    let events = ended(&mut channel);
    shutdown(&mut channel);
    let end = events
        .iter()
        .position(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
        .unwrap();
    assert!(matches!(
        &events[end],
        ChannelEvent::TurnEnded {
            outcome: ChannelTurnOutcome::Failed,
            ..
        }
    ));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, ChannelEvent::TurnError { .. }))
            .count(),
        1
    );
    let error = match &events[end - 1] {
        ChannelEvent::TurnError { turn_key, error } => {
            assert_eq!(turn_key, "failing");
            error.clone()
        }
        other => panic!("TurnError must precede the failed end: {other:?}"),
    };
    assert!(!format!("{:?}", events[end - 1]).contains("9876"));
    if let Some(message) = &error.message {
        assert!(!message.contains("9876") && !message.contains("%2B"));
        assert!(!message.chars().any(|ch| ch.is_control() && ch != '\n'));
    }
    (events, error)
}

#[test]
fn codex_failures_report_the_native_reason_else_stderr_else_a_code() {
    let (events, error) = failed_turn("codex", "error-native");
    assert_eq!(
        (error.code, error.source, error.category, error.truncated),
        (
            "codex_turn_failed",
            TurnErrorSource::Native,
            TurnErrorCategory::ModelUnavailable,
            false
        )
    );
    assert_eq!(
        error.message.unwrap(),
        format!(
            "my-workbuddy-free: 非法模型 (key {HIDDEN}, url k={HIDDEN}) (invalid_request_error)"
        )
    );
    // The existing fixed attention diagnostic stays.
    assert!(events.iter().any(|event| matches!(
        event,
        ChannelEvent::Diagnostic {
            code: "native_turn_error"
        }
    )));
    // A completed status that still carries an error is a failure.
    let (_, error) = failed_turn("codex", "completed-with-error");
    assert_eq!(error.code, "codex_turn_completed_with_error");
    assert_eq!(error.category, TurnErrorCategory::ModelUnavailable);
    let (_, error) = failed_turn("codex", "error-stderr");
    assert_eq!(
        (error.code, error.source, error.category),
        (
            "codex_turn_failed",
            TurnErrorSource::Stderr,
            TurnErrorCategory::UpstreamTransient
        )
    );
    assert_eq!(
        error.message.unwrap(),
        format!(
            "ERROR codex_core::client: unexpected status 503 Service Unavailable (key {HIDDEN})"
        )
    );
    let (_, error) = failed_turn("codex", "error-none");
    assert_eq!(
        (error.code, error.source, error.category, error.message),
        (
            "codex_turn_failed",
            TurnErrorSource::None,
            TurnErrorCategory::Other,
            None
        )
    );
    let (_, error) = failed_turn("codex", "rejected");
    assert_eq!(error.code, "codex_turn_start_rejected");
    assert_eq!(error.message.as_deref(), Some("synthetic reject"));
}

#[test]
fn claude_failures_report_the_result_text_else_stderr_else_a_code() {
    let (_, error) = failed_turn("claude", "error-native");
    assert_eq!(
        (error.code, error.source, error.category),
        (
            "claude_result_error",
            TurnErrorSource::Native,
            TurnErrorCategory::ModelUnavailable
        )
    );
    assert_eq!(
        error.message.unwrap(),
        format!("API Error: 400 model: claude-x not found (key {HIDDEN}) (invalid_request_error)")
    );
    let (_, error) = failed_turn("claude", "error-stderr");
    assert_eq!(
        (error.code, error.source, error.category),
        (
            "claude_error_during_execution",
            TurnErrorSource::Stderr,
            TurnErrorCategory::UpstreamTransient
        )
    );
    assert_eq!(
        error.message.unwrap(),
        format!("Error: connect ECONNREFUSED 127.0.0.1:443 (key {HIDDEN})")
    );
    let (_, error) = failed_turn("claude", "error-none");
    assert_eq!(
        (error.code, error.source, error.message),
        ("claude_error_during_execution", TurnErrorSource::None, None)
    );
    // A refusal arrives as a clean success frame; it is still a failure.
    let (events, error) = failed_turn("claude", "refusal");
    assert_eq!(error.code, "claude_refusal");
    assert_eq!(error.message.as_deref(), Some("I can't help with that."));
    assert!(events.iter().any(|event| matches!(
        event,
        ChannelEvent::FinalResult {
            outcome: ChannelTurnOutcome::Failed,
            ..
        }
    )));
}

#[test]
fn completed_turns_have_no_turn_error() {
    let space = Space::new();
    let mut channel = SessionChannel::spawn(space.plan("codex", ""), &Permit(true)).unwrap();
    input_ready(&mut channel);
    channel.send_turn("fine", "synthetic").unwrap();
    let events = ended(&mut channel);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnError { .. }))
    );
    shutdown(&mut channel);
}

fn codex_usage(behavior: &str, resume: bool, turns: &[&str]) -> Vec<Vec<serde_json::Value>> {
    let space = Space::new();
    let mut plan = space.plan("codex", behavior);
    if resume {
        plan.resume_native = Some(NativeSessionId::new("owned-exact-thread").unwrap());
    }
    let mut channel = SessionChannel::spawn(plan, &Permit(true)).unwrap();
    input_ready(&mut channel);
    let mut result = vec![];
    for key in turns {
        channel.send_turn(key, "synthetic").unwrap();
        let events = ended(&mut channel);
        result.push(
            events
                .iter()
                .filter_map(|event| match event {
                    ChannelEvent::UsageUpdated { turn_key, usage } if turn_key == key => {
                        Some(usage.clone())
                    }
                    _ => None,
                })
                .collect(),
        );
    }
    shutdown(&mut channel);
    result
}

fn turn_tokens(input: u64, output: u64) -> serde_json::Value {
    json!({"source":"upstream","scope":"turn_total","token_coverage":"native_turn","input_includes_cache":true,
        "input_tokens":input,"output_tokens":output,"cache_read_input_tokens":null,"cache_creation_input_tokens":null,
        "cost_usd":null,"cost_source":"unknown"})
}

#[test]
fn codex_turn_usage_is_the_thread_total_minus_the_turn_baseline() {
    // A new thread starts at 0; the next turn starts at the previous total.
    // Repeated identical reports are not new consumption.
    let turns = codex_usage("usage-turns", false, &["one", "two"]);
    assert_eq!(
        turns[0],
        [
            turn_tokens(100, 10),
            turn_tokens(100, 10),
            turn_tokens(250, 30),
            turn_tokens(250, 30)
        ]
    );
    assert_eq!(turns[1], [turn_tokens(150, 15), turn_tokens(150, 15)]);
    // A resume replay (after or before the resume response) is only the
    // baseline; without one, the first report's `total - last` is.
    for behavior in ["usage-resume", "usage-resume-early", "usage-silent"] {
        let turns = codex_usage(behavior, true, &["resumed"]);
        let mut expected = turn_tokens(200, 30);
        if behavior == "usage-silent" {
            expected["token_coverage"] = json!("unknown");
        }
        assert_eq!(turns[0], [expected.clone(), expected], "{behavior}");
    }
    // Preserve the legacy display on reset, but flag the observed regression.
    let turns = codex_usage("usage-reset", true, &["reset"]);
    let mut reset = turn_tokens(50, 5);
    reset["token_coverage"] = json!("unknown");
    reset["token_counter_regressed"] = json!(true);
    assert_eq!(turns[0], [reset.clone(), reset]);
}

#[test]
fn codex_observed_token_regression_stays_marked_when_the_counter_recovers() {
    let turns = codex_usage("usage-regress", false, &["regressed"]);
    let mut lowered = turn_tokens(80, 10);
    lowered["token_coverage"] = json!("unknown");
    lowered["token_counter_regressed"] = json!(true);
    let mut recovered = turn_tokens(120, 15);
    recovered["token_coverage"] = json!("unknown");
    recovered["token_counter_regressed"] = json!(true);
    assert_eq!(
        turns[0],
        [
            turn_tokens(90, 10),
            turn_tokens(90, 10),
            lowered.clone(),
            lowered,
            recovered.clone(),
            recovered,
        ]
    );
}

#[test]
fn claude_reports_turn_tokens_and_the_session_cumulative_cost() {
    let space = Space::new();
    let mut channel =
        SessionChannel::spawn(space.plan("claude", "cost-turns"), &Permit(true)).unwrap();
    input_ready(&mut channel);
    for (key, cumulative) in [("first", 0.258), ("second", 0.271)] {
        channel.send_turn(key, "synthetic").unwrap();
        let events = ended(&mut channel);
        assert!(events.iter().any(|event| matches!(event,
            ChannelEvent::TurnEnded { turn_key, usage: Some(usage), .. }
                if turn_key == key && usage == &json!({"source":"upstream","scope":"turn_total","token_coverage":"main_loop",
                    "input_includes_cache":false,
                    "tokens":{"input_tokens":1200,"output_tokens":300},
                    "cost_usd":null,"session_cost_usd":cumulative}))));
    }
    shutdown(&mut channel);
}
