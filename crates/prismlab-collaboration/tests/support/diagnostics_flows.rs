//! Real synthetic channel frames cross the diagnostic projection, without
//! invoking an installed Agent or reading its configuration.

use super::*;
use prismlab_domain::{InstanceId, SessionId};
use prismlab_host::{
    ChannelLaunch, ChannelLaunchDenied, ChannelLaunchPolicy, ChannelRuntime, SessionChannel,
};
use prismlab_runtime::process::ProcessLimits;
use std::{
    ffi::OsString,
    time::{Duration, Instant},
};

struct FixturePermission;
impl ChannelLaunchPolicy for FixturePermission {
    fn authorize_channel(&self, _: &ChannelLaunch) -> Result<(), ChannelLaunchDenied> {
        Ok(())
    }
}

fn native_display_events(
    fixture: &Fixture,
    runtime: &str,
    behavior: &str,
    turn: &str,
) -> Vec<ChannelEvent> {
    let executable = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples")
        .join(format!("channel_fixture{}", std::env::consts::EXE_SUFFIX));
    let plan = ChannelLaunch {
        lab_session: SessionId::new("diagnostic-session").unwrap(),
        attempt: "diagnostic-attempt".into(),
        instance: InstanceId::new("diagnostic-main").unwrap(),
        runtime: if runtime == "codex" {
            ChannelRuntime::Codex
        } else {
            ChannelRuntime::Claude {
                native_session: NativeSessionId::new("10000000-0000-4000-8000-000000000001")
                    .unwrap(),
            }
        },
        runtime_version: "synthetic-fixture".into(),
        executable,
        arguments: vec![OsString::from(runtime), OsString::from(behavior)],
        environment: vec![],
        cwd: fixture.root.join("work"),
        private_state: fixture.root.join("private"),
        resume_native: None,
        codex_thread_options: serde_json::Map::new(),
        limits: ProcessLimits::default(),
    };
    let mut channel = SessionChannel::spawn(plan, &FixturePermission).unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    while !channel.is_ready() {
        assert!(
            Instant::now() < deadline,
            "synthetic channel handshake timed out"
        );
        channel.poll(128, Duration::from_millis(20));
    }
    channel
        .send_turn(turn, "synthetic diagnostic regression")
        .unwrap();
    let mut result = vec![];
    let mut ended = false;
    while !ended {
        assert!(
            Instant::now() < deadline,
            "synthetic turn timed out: {result:?}"
        );
        for event in channel.poll(128, Duration::from_millis(20)) {
            if let ChannelEvent::PermissionRequested { request_id, .. } = &event {
                channel
                    .answer_permission(request_id, ChannelPermissionDecision::AllowOnce)
                    .unwrap();
            }
            ended |= matches!(event, ChannelEvent::TurnEnded { .. });
            if matches!(
                event,
                ChannelEvent::AssistantText { .. }
                    | ChannelEvent::Reasoning { .. }
                    | ChannelEvent::PlanUpdated { .. }
                    | ChannelEvent::ToolObserved { .. }
                    | ChannelEvent::ToolOutput { .. }
                    | ChannelEvent::PermissionRequested { .. }
                    | ChannelEvent::PermissionResolved { .. }
                    | ChannelEvent::Diagnostic { .. }
            ) {
                result.push(event);
            }
        }
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while !channel.shutdown(Duration::from_millis(200)).complete {
        assert!(Instant::now() < deadline, "synthetic channel did not close");
    }
    result
}

fn lab_messages(owner: &ProjectController) -> Vec<ChatMessage> {
    owner
        .conversation
        .messages(None, None, 256)
        .unwrap()
        .items
        .into_iter()
        .filter(|message| {
            message.author == MessageAuthor::Lab && message.kind == MessageKind::Status
        })
        .collect()
}

#[test]
fn benign_codex_and_child_claude_frames_do_not_create_lab_status_messages() {
    for (runtime, behavior) in [("codex", "benign-notifications"), ("claude", "child-tools")] {
        let (fixture, harness, mut owner) = running(
            if runtime == "codex" {
                AgentRuntime::Codex
            } else {
                AgentRuntime::Claude
            },
            AgentRuntime::Codex,
        );
        let peer = harness.peer("main");
        let turn = peer.lock().unwrap().turns[0].0.clone();
        let before = lab_messages(&owner);
        let events = native_display_events(&fixture, runtime, behavior, &turn);
        let requests = events
            .iter()
            .filter(|event| matches!(event, ChannelEvent::PermissionRequested { .. }))
            .count();
        peer.lock().unwrap().events.extend(events);
        tick(&mut owner, 4);
        // Automatic mode records each native request it approved once; any
        // other new Lab status line would be noise.
        let (approved, other): (Vec<_>, Vec<_>) = lab_messages(&owner)
            .into_iter()
            .filter(|message| !before.contains(message))
            .partition(|message| message.text.starts_with("自动模式自动批准"));
        assert!(other.is_empty(), "{runtime} emitted chat noise");
        assert_eq!(approved.len(), requests, "{runtime}");
        if runtime == "claude" {
            let activity = owner
                .conversation
                .activity(&format!("act:{turn}:child-read-1"))
                .unwrap();
            assert_eq!(activity.kind, ActivityKind::Read);
            assert_eq!(activity.status, ActivityStatus::Completed);
            assert!(activity.approval_id.is_some());
            let messages = owner.conversation.messages(None, None, 256).unwrap();
            assert!(
                messages
                    .items
                    .iter()
                    .all(|message| !message.text.contains("CHILD_PRIVATE"))
            );
        }
        owner.shutdown().unwrap();
    }
}

#[test]
fn informational_diagnostics_never_write_and_attention_is_once_per_turn() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let before = lab_messages(&owner).len();
    let rev = owner.conversation.feed_rev().unwrap();
    for _ in 0..80 {
        peer.lock()
            .unwrap()
            .events
            .push_back(ChannelEvent::Diagnostic {
                code: "native_unknown_notification",
            });
        peer.lock()
            .unwrap()
            .events
            .push_back(ChannelEvent::Diagnostic {
                code: "native_stderr_output",
            });
        peer.lock()
            .unwrap()
            .events
            .push_back(ChannelEvent::Diagnostic {
                code: "pi_assistant_event_unassociated",
            });
    }
    tick(&mut owner, 10);
    assert_eq!(lab_messages(&owner).len(), before);
    assert_eq!(owner.conversation.feed_rev().unwrap(), rev);
    for code in [
        "native_protocol_error",
        "native_protocol_error",
        "acp_protocol_error",
    ] {
        peer.lock()
            .unwrap()
            .events
            .push_back(ChannelEvent::Diagnostic { code });
    }
    tick(&mut owner, 1);
    let messages = lab_messages(&owner);
    assert_eq!(messages.len(), before + 1);
    let notice = messages.last().unwrap();
    assert!(notice.text.contains("待核对") && !notice.text.contains("native_"));
    assert_eq!(
        notice.turn_id.as_deref(),
        Some(peer.lock().unwrap().turns[0].0.as_str())
    );
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    owner
        .send(
            "next-diagnostic-turn",
            owner.state().unwrap().version,
            "next",
        )
        .unwrap();
    tick(&mut owner, 3);
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::Diagnostic {
            code: "native_protocol_error",
        });
    tick(&mut owner, 1);
    assert_eq!(lab_messages(&owner).len(), before + 2);
    owner.shutdown().unwrap();
}

#[test]
fn acp_recovery_unknown_and_missing_have_distinct_actionable_messages() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    for code in [
        "acp_resume_unconfirmed",
        "acp_resume_not_found",
        "acp_resume_session_mismatch",
    ] {
        peer.lock()
            .unwrap()
            .events
            .push_back(ChannelEvent::Diagnostic { code });
    }
    tick(&mut owner, 1);
    let messages = lab_messages(&owner);
    assert!(
        messages
            .iter()
            .any(|message| message.text.contains("没有足够证据确认"))
    );
    assert!(
        messages
            .iter()
            .any(|message| message.text.contains("报告登记会话不存在"))
    );
    assert!(
        messages
            .iter()
            .any(|message| message.text.contains("未能按登记身份恢复"))
    );
    owner.shutdown().unwrap();
}

#[test]
fn actionable_worker_diagnostic_stays_in_its_run_and_does_not_change_business_state() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let peer = harness.peer("worker");
    let turn_id = peer.lock().unwrap().turns[0].0.clone();
    let turn = owner.conversation.turn(&turn_id).unwrap();
    let before = owner.state().unwrap();
    let version = owner
        .application
        .task(&TaskId::new(turn.task_id.as_ref().unwrap()).unwrap())
        .unwrap()
        .version;
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::Diagnostic {
            code: "native_turn_error",
        });
    tick(&mut owner, 1);
    assert_eq!(owner.state().unwrap(), before);
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(turn.task_id.as_ref().unwrap()).unwrap())
            .unwrap()
            .version,
        version
    );
    let main = owner
        .conversation
        .feed(&FeedQuery {
            scope: FeedScope::Main,
            cursor: FeedCursor::Latest,
            limit: 500,
        })
        .unwrap();
    assert!(
        main.messages
            .iter()
            .all(|item| !item.message.text.contains("原生 Agent 未能完成本轮请求"))
    );
    let run = owner
        .conversation
        .feed(&FeedQuery {
            scope: FeedScope::Run {
                task_id: turn.task_id.unwrap(),
                run_id: turn.run_id.unwrap(),
            },
            cursor: FeedCursor::Latest,
            limit: 500,
        })
        .unwrap();
    assert!(
        run.messages.iter().any(
            |item| item.message.turn_id.as_deref() == Some(turn_id.as_str())
                && item.message.text.contains("原生 Agent 未能完成本轮请求")
        )
    );
    owner.shutdown().unwrap();
}
