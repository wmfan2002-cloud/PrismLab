//! Deterministic failure of stop's second write, after a real abort enqueue.
use super::*;
use crate::{ChannelLaunch, ChannelLaunchDenied, ChannelLaunchPolicy, ChannelRuntime, PiRpcLaunch};
use prismlab_domain::{InstanceId, NativeSessionId, SessionId};
use prismlab_runtime::process::TransportError;
use std::{
    path::PathBuf,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Permit;
impl ChannelLaunchPolicy for Permit {
    fn authorize_channel(&self, _: &ChannelLaunch) -> Result<(), ChannelLaunchDenied> {
        Ok(())
    }
}
struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        assert_eq!(self.0.parent(), Some(std::env::temp_dir().as_path()));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_second_stop_write_queue_full_retains_question_and_reports_bounded_close() {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = Temp(
        std::env::temp_dir().join(format!("prismlab-pi-stop-{}-{unique}", std::process::id())),
    );
    let work = root.0.join("work");
    let private = root.0.join("private");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&private).unwrap();
    let extension = private.join("extension.ts");
    std::fs::write(&extension, "export default function() {}\n").unwrap();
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
    let uuid = "11111111-2222-4333-8444-555555555555";
    let plan = ChannelLaunch {
        lab_session: SessionId::new("session").unwrap(),
        attempt: "attempt".into(),
        instance: InstanceId::new("pi").unwrap(),
        runtime: ChannelRuntime::PiRpc(PiRpcLaunch::new(
            NativeSessionId::new(uuid).unwrap(),
            extension.clone(),
        )),
        runtime_version: "synthetic".into(),
        executable,
        arguments: vec![
            "pi".into(),
            "question-select".into(),
            "--mode".into(),
            "rpc".into(),
            "--session-id".into(),
            uuid.into(),
            "-e".into(),
            extension.into_os_string(),
        ],
        environment: vec![],
        cwd: work.clone(),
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
    channel.send_turn("turn", "ask").unwrap();
    while !channel.driver.pi().questions.contains_key("question-1") {
        assert!(Instant::now() < until);
        channel.poll(128, Duration::from_millis(20));
    }
    let error = ChannelError::Transport(TransportError::QueueFull);
    assert_eq!(
        channel.interrupt_with_question_writer("turn", |_, frame| {
            assert_eq!(
                *frame,
                json!({"type":"extension_ui_response","id":"question-1","cancelled":true})
            );
            Err(error)
        }),
        Err(error)
    );
    let abort_write = *channel.stops.writes.keys().next().unwrap();
    assert_eq!(
        channel.writes[&abort_write], None,
        "the failed operation did not return this control write ID"
    );
    assert!(channel.stops.turns.contains("turn"));
    assert!(channel.driver.pi().questions["question-1"].input.is_some());
    assert!(!channel.driver.pi().questions["question-1"].answered);
    let mut events = channel.poll(128, Duration::ZERO);
    while !work.join("pi-abort.json").exists() {
        assert!(Instant::now() < until);
        events.extend(channel.poll(128, Duration::from_millis(20)));
    }
    assert!(events.iter().any(
        |event| matches!(event, ChannelEvent::QuestionStopFailed { turn_key } if turn_key == "turn")
    ));
    assert!(!events.iter().any(|event| matches!(
        event,
        ChannelEvent::QuestionClosed { .. } | ChannelEvent::TurnEnded { .. }
    )));
    assert!(!work.join("pi-ui-response.json").exists());
    let until = Instant::now() + Duration::from_secs(5);
    while !channel.shutdown(Duration::from_millis(200)).complete {
        assert!(Instant::now() < until);
    }
}
