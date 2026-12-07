//! Observation-only write failures must not poison ordinary native input.
use super::*;
use crate::{ChannelLaunchDenied, ChannelLaunchPolicy, ChannelRuntime};
use prismlab_domain::{InstanceId, NativeSessionId, SessionId};
use prismlab_runtime::process::TransportEvent;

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
fn failed_catalogue_write_receipts_do_not_become_control_or_input_failures() {
    for outcome in [
        WriteOutcome::NotWritten,
        WriteOutcome::Indeterminate {
            bytes_confirmed: 0,
            kind: std::io::ErrorKind::BrokenPipe,
        },
    ] {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = Temp(std::env::temp_dir().join(format!(
            "prismlab-pi-skills-{}-{unique}",
            std::process::id()
        )));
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
                "skills-silent".into(),
                "--mode".into(),
                "rpc".into(),
                "--session-id".into(),
                uuid.into(),
                "-e".into(),
                extension.into_os_string(),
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
        // A real transport id, with a deterministic injected receipt. The
        // synthetic peer never answers catalogue requests in this scenario.
        let write = channel
            .process
            .send_json(&json!({"id":"probe","type":"get_commands"}))
            .unwrap();
        channel.driver.pi().commands_write = Some(write.get());
        channel.consume_transport(TransportEvent::WriteCompleted { id: write, outcome });
        assert!(!channel.poisoned);
        let events: Vec<_> = channel.output.drain(..).collect();
        assert!(events.iter().any(|event| matches!(
            event,
            ChannelEvent::PiSkillsReported {
                report: NativeSkillsReport::Failed {
                    reason: NativeSkillsFailure::TransportUnavailable
                },
                ..
            }
        )));
        assert!(!events.iter().any(|event| matches!(event, ChannelEvent::WriteCompleted {write_id,..} if *write_id == write.get())));
        channel
            .send_turn("turn", "original input remains usable")
            .unwrap();
        let mut ended = false;
        while !ended {
            assert!(Instant::now() < until);
            ended = channel
                .poll(128, Duration::from_millis(20))
                .iter()
                .any(|event| {
                    matches!(
                        event,
                        ChannelEvent::TurnEnded {
                            outcome: ChannelTurnOutcome::Completed,
                            ..
                        }
                    )
                });
        }
        while !channel.shutdown(Duration::from_millis(200)).complete {
            assert!(Instant::now() < until);
        }
    }
}
