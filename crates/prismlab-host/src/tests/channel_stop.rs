//! Inject transport ordering deterministically after a synthetic handshake.
//! The peer holds the turn; no real Agent, tool, timing race or model is used.
use super::*;
use crate::ChannelLaunchDenied;
use prismlab_domain::{InstanceId, SessionId};
use prismlab_runtime::process::WriteId;
use serde_json::json;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static SERIAL: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        assert_eq!(self.0.parent(), Some(std::env::temp_dir().as_path()));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
struct Permit;
impl ChannelLaunchPolicy for Permit {
    fn authorize_channel(&self, _: &ChannelLaunch) -> Result<(), ChannelLaunchDenied> {
        Ok(())
    }
}

fn open() -> (Temp, SessionChannel) {
    open_runtime(false)
}

fn open_runtime(claude: bool) -> (Temp, SessionChannel) {
    let root = Temp(std::env::temp_dir().join(format!(
        "prismlab-stop-order-{}-{}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    )));
    let work = root.0.join("work");
    let private = root.0.join("private");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&private).unwrap();
    let executable = std::env::current_exe()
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
    let plan = ChannelLaunch {
        lab_session: SessionId::new("session").unwrap(),
        attempt: "attempt".into(),
        instance: InstanceId::new(if claude { "claude" } else { "codex" }).unwrap(),
        runtime: if claude {
            ChannelRuntime::Claude {
                native_session: NativeSessionId::new("10000000-0000-4000-8000-000000000001")
                    .unwrap(),
            }
        } else {
            ChannelRuntime::Codex
        },
        runtime_version: "synthetic".into(),
        executable,
        arguments: vec![
            if claude {
                "claude".into()
            } else {
                "codex-approval".into()
            },
            "hold".into(),
        ],
        environment: vec![],
        cwd: work,
        private_state: private,
        resume_native: None,
        codex_thread_options: Default::default(),
        limits: Default::default(),
    };
    let mut channel = SessionChannel::spawn(plan, &Permit).unwrap();
    let until = Instant::now() + Duration::from_secs(8);
    while !channel.is_ready() {
        assert!(Instant::now() < until);
        channel.poll(128, Duration::from_millis(20));
    }
    channel.send_turn("stopped", "Synthetic held turn").unwrap();
    while !channel.active.as_ref().is_some_and(|turn| turn.started) {
        assert!(Instant::now() < until);
        channel.poll(128, Duration::from_millis(20));
    }
    channel.output.clear();
    (root, channel)
}

fn open_idle_claude() -> (Temp, SessionChannel) {
    let root = Temp(std::env::temp_dir().join(format!(
        "prismlab-claude-settings-{}-{}",
        std::process::id(),
        SERIAL.fetch_add(1, Ordering::Relaxed)
    )));
    let work = root.0.join("work");
    let private = root.0.join("private");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&private).unwrap();
    let executable = std::env::current_exe()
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
    let plan = ChannelLaunch {
        lab_session: SessionId::new("session").unwrap(),
        attempt: "attempt".into(),
        instance: InstanceId::new("claude").unwrap(),
        runtime: ChannelRuntime::Claude {
            native_session: NativeSessionId::new("10000000-0000-4000-8000-000000000001").unwrap(),
        },
        runtime_version: "synthetic".into(),
        executable,
        arguments: vec!["claude".into(), "hold".into()],
        environment: vec![],
        cwd: work,
        private_state: private,
        resume_native: None,
        codex_thread_options: Default::default(),
        limits: Default::default(),
    };
    let mut channel = SessionChannel::spawn(plan, &Permit).unwrap();
    let until = Instant::now() + Duration::from_secs(8);
    while !channel.is_ready() {
        assert!(Instant::now() < until);
        channel.poll(128, Duration::from_millis(20));
    }
    channel.output.clear();
    (root, channel)
}

fn pending_stop(channel: &mut SessionChannel) -> WriteId {
    // Use a real admitted transport ID, as the existing Pi write tests do.
    // The inert peer ignores this frame; receipts below are explicitly injected.
    let id = channel
        .process
        .send_json(&json!({"method":"synthetic-stop"}))
        .unwrap();
    channel.writes.insert(id.get(), Some("stopped".into()));
    channel.stops.requested(id.get(), "stopped");
    id
}

fn terminal(channel: &mut SessionChannel, status: &str, message: &str) {
    channel.consume_transport(TransportEvent::Stdout(
        json!({"method":"turn/completed","params":{
        "threadId":"approval-thread","turn":{"id":"approval-turn-1","status":status,
            "error":if status == "failed" { json!({"message":message}) } else { Value::Null }}}}),
    ));
}

fn shutdown_events(channel: &mut SessionChannel) -> Vec<ChannelEvent> {
    let until = Instant::now() + Duration::from_secs(5);
    let mut events = Vec::new();
    loop {
        let report = channel.shutdown(Duration::from_millis(100));
        events.extend(report.events);
        if report.complete {
            return events;
        }
        assert!(Instant::now() < until);
    }
}

fn shutdown(channel: &mut SessionChannel) {
    let _ = shutdown_events(channel);
}

fn withhold_receipt(channel: &mut SessionChannel, id: WriteId) {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        assert!(Instant::now() < until);
        match channel.process.recv_timeout(Duration::from_millis(20)) {
            Ok(TransportEvent::WriteCompleted {
                id: actual,
                outcome,
            }) if actual == id => {
                assert!(matches!(outcome, WriteOutcome::Written { .. }));
                return; // Explicitly simulate a lost receipt, including during shutdown.
            }
            Ok(event) => channel.consume_transport(event),
            Err(RecvTimeoutError::Timeout) => {}
            Err(error) => panic!("synthetic writer exited before receipt: {error:?}"),
        }
    }
}

#[test]
fn a_native_failure_waits_for_the_stop_write_fact_before_its_only_terminal() {
    for receipt in [
        WriteOutcome::NotWritten,
        WriteOutcome::Written { bytes: 8 },
        WriteOutcome::Indeterminate {
            bytes_confirmed: 0,
            kind: std::io::ErrorKind::BrokenPipe,
        },
    ] {
        let (_root, mut channel) = open();
        let stop = pending_stop(&mut channel);
        terminal(&mut channel, "failed", "original native failure");
        assert!(channel.finished_turns.contains("stopped"));
        assert!(channel.active_turn_key().is_none());
        assert!(
            !channel.output.iter().any(|event| matches!(
                event,
                ChannelEvent::TurnError { .. } | ChannelEvent::TurnEnded { .. }
            )),
            "a pending write is not enough to classify the failure: {:?}",
            channel.output
        );
        assert_eq!(
            channel.send_turn("next", "Must wait"),
            Err(ChannelError::TurnActive)
        );
        assert_eq!(
            channel.interrupt("stopped"),
            Err(ChannelError::TurnNotActive)
        );
        // Neither late stderr nor a duplicate native terminal may replace the
        // frozen failure, reopen the turn, or publish its terminal early.
        channel.consume_transport(TransportEvent::Stderr(b"error: later noise\n".to_vec()));
        terminal(&mut channel, "failed", "duplicate must not win");
        channel.consume_transport(TransportEvent::WriteCompleted {
            id: stop,
            outcome: receipt,
        });
        let events: Vec<_> = channel.output.drain(..).collect();
        let ends = events
            .iter()
            .filter_map(|event| match event {
                ChannelEvent::TurnEnded {
                    turn_key, outcome, ..
                } => {
                    assert_eq!(turn_key, "stopped");
                    Some(*outcome)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let expected = if matches!(receipt, WriteOutcome::NotWritten) {
            ChannelTurnOutcome::Failed
        } else {
            ChannelTurnOutcome::Interrupted
        };
        assert_eq!(ends, vec![expected]);
        let errors = events
            .iter()
            .filter_map(|event| match event {
                ChannelEvent::TurnError { error, .. } => Some(error),
                _ => None,
            })
            .collect::<Vec<_>>();
        if expected == ChannelTurnOutcome::Failed {
            assert_eq!(errors.len(), 1);
            assert_eq!(
                errors[0].message.as_deref(),
                Some("original native failure")
            );
        } else {
            assert!(errors.is_empty());
        }
        let write_position = events
            .iter()
            .position(|event| {
                matches!(event,
            ChannelEvent::WriteCompleted { write_id, .. } if *write_id == stop.get())
            })
            .unwrap();
        let end_position = events
            .iter()
            .position(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
            .unwrap();
        assert!(write_position < end_position);
        assert!(channel.stops.turns.is_empty());
        assert!(channel.stops.writes.is_empty());
        shutdown(&mut channel);
    }
}

#[test]
fn definite_native_outcomes_do_not_wait_or_change_after_late_unwritten_stops() {
    for (native, expected) in [
        ("completed", ChannelTurnOutcome::Completed),
        ("interrupted", ChannelTurnOutcome::Interrupted),
    ] {
        let (_root, mut channel) = open();
        let stop = pending_stop(&mut channel);
        terminal(&mut channel, native, "");
        channel.consume_transport(TransportEvent::WriteCompleted {
            id: stop,
            outcome: WriteOutcome::NotWritten,
        });
        let ends = channel
            .output
            .iter()
            .filter_map(|event| match event {
                ChannelEvent::TurnEnded { outcome, .. } => Some(*outcome),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(ends, vec![expected]);
        assert!(channel.stops.turns.is_empty());
        assert!(channel.stops.writes.is_empty());
        assert!(
            !channel
                .output
                .iter()
                .any(|event| matches!(event, ChannelEvent::TurnError { .. }))
        );
        shutdown(&mut channel);
    }
}

#[test]
fn pending_failure_ignores_unrelated_receipts_and_retires_all_stop_evidence() {
    for first in [WriteOutcome::Written { bytes: 8 }, WriteOutcome::NotWritten] {
        let (_root, mut channel) = open();
        let one = pending_stop(&mut channel);
        let two = pending_stop(&mut channel);
        let unrelated = channel
            .process
            .send_json(&json!({"method":"synthetic-unrelated"}))
            .unwrap();
        channel
            .writes
            .insert(unrelated.get(), Some("other-turn".into()));
        terminal(&mut channel, "failed", "original failure");
        channel.consume_transport(TransportEvent::WriteCompleted {
            id: unrelated,
            outcome: WriteOutcome::Written { bytes: 8 },
        });
        assert!(channel.pending_failure.is_some());
        assert!(
            !channel
                .output
                .iter()
                .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
        );
        channel.consume_transport(TransportEvent::WriteCompleted {
            id: one,
            outcome: first,
        });
        assert_eq!(
            channel.pending_failure.is_some(),
            matches!(first, WriteOutcome::NotWritten)
        );
        channel.consume_transport(TransportEvent::WriteCompleted {
            id: two,
            outcome: WriteOutcome::NotWritten,
        });
        let ends = channel
            .output
            .iter()
            .filter_map(|event| match event {
                ChannelEvent::TurnEnded {
                    turn_key, outcome, ..
                } => {
                    assert_eq!(turn_key, "stopped");
                    Some(*outcome)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            ends,
            vec![if matches!(first, WriteOutcome::NotWritten) {
                ChannelTurnOutcome::Failed
            } else {
                ChannelTurnOutcome::Interrupted
            }]
        );
        assert!(channel.pending_failure.is_none());
        assert!(channel.stops.turns.is_empty());
        assert!(channel.stops.observed.is_empty());
        assert!(channel.stops.writes.is_empty());
        shutdown(&mut channel);
    }
}

#[test]
fn claude_native_failed_result_and_usage_keep_their_meaning_while_stop_settles() {
    let (_root, mut channel) = open_runtime(true);
    let stop = pending_stop(&mut channel);
    withhold_receipt(&mut channel, stop);
    channel.output.clear();
    channel.consume_transport(TransportEvent::Stdout(json!({
        "type":"result","session_id":"10000000-0000-4000-8000-000000000001",
        "subtype":"error_during_execution","is_error":true,"result":"native failed result",
        "errors":["native failure"],"usage":{"input_tokens":7,"output_tokens":2}
    })));
    assert!(channel.pending_failure.is_some());
    assert!(
        !channel
            .output
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
    );
    channel.consume_transport(TransportEvent::WriteCompleted {
        id: stop,
        outcome: WriteOutcome::Written { bytes: 8 },
    });
    let events: Vec<_> = channel.output.drain(..).collect();
    let native = events
        .iter()
        .enumerate()
        .filter_map(|(i, event)| match event {
            ChannelEvent::FinalResult {
                turn_key,
                outcome,
                result,
            } => {
                assert_eq!(turn_key, "stopped");
                assert_eq!(*outcome, ChannelTurnOutcome::Failed);
                assert_eq!(result.as_deref(), Some("native failed result"));
                Some(i)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(native.len(), 1);
    let end = events.iter().position(|event| matches!(event,
        ChannelEvent::TurnEnded { turn_key, outcome: ChannelTurnOutcome::Interrupted, usage: Some(usage) }
            if turn_key == "stopped" && usage["tokens"]["input_tokens"] == 7 && usage["tokens"]["output_tokens"] == 2
    )).unwrap();
    assert!(native[0] < end);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnError { .. }))
    );
    assert!(channel.stops.observed.is_empty());
    shutdown(&mut channel);
}

#[test]
fn a_writer_that_closes_without_the_pending_receipt_requires_reconciliation() {
    let (_root, mut channel) = open();
    let stop = pending_stop(&mut channel);
    withhold_receipt(&mut channel, stop);
    terminal(&mut channel, "failed", "native failure");
    channel.consume_transport(TransportEvent::WriterClosed);
    assert!(channel.poisoned);
    assert!(
        !channel
            .output
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
    );
    assert!(channel.output.iter().any(|event| matches!(
        event,
        ChannelEvent::Diagnostic {
            code: "native_write_requires_reconciliation"
        }
    )));
    assert_eq!(
        channel.send_turn("next", "Must not replay"),
        Err(ChannelError::NeedsReconciliation)
    );
    let closed = shutdown_events(&mut channel);
    assert!(
        closed
            .iter()
            .any(|event| matches!(event, ChannelEvent::ProcessExited(_)))
    );
    assert!(
        !closed
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
    );
    assert!(
        channel.pending_failure.is_some(),
        "closure cannot invent the missing write fact"
    );
}

#[test]
fn claude_apply_runtime_settings_validates_before_sending_and_marks_restart_on_mid_failure() {
    let (_root, mut channel) = open_idle_claude();
    let err = channel
        .apply_runtime_settings(&crate::RuntimeSettingsUpdate {
            model: Some("   ".into()),
            model_changed: true,
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err, ChannelError::InvalidInput);

    // Exhaust request_id right after the first frame (set_model) succeeds.
    channel.next_request = u64::try_from(i64::MAX).unwrap();
    let outcome = channel
        .apply_runtime_settings(&crate::RuntimeSettingsUpdate {
            model: Some("claude-sonnet-4-5".into()),
            model_changed: true,
            reasoning_effort: Some("high".into()),
            reasoning_effort_changed: true,
            fast_mode: Some(true),
            fast_mode_changed: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(outcome.model, Some(crate::LiveSettingStatus::AppliedNow));
    assert_eq!(
        outcome.reasoning_effort,
        Some(crate::LiveSettingStatus::RequiresRestart)
    );
    assert_eq!(
        outcome.fast_mode,
        Some(crate::LiveSettingStatus::RequiresRestart)
    );
    assert_eq!(
        outcome.reason.as_deref(),
        Some("claude_live_setting_write_failed")
    );
    shutdown(&mut channel);
}
