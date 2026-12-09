//! Actual OS pipes and bounded synthetic subprocesses, with no native agent.

use std::{
    env,
    ffi::OsString,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use prismlab_runtime::{
    FrameError,
    codex::{
        ApprovalDecision, ClientInfo, CodexEvent, CodexProtocol, NotificationKind, RequestId,
        TurnOutcome,
    },
    process::{
        ManagedProcess, ProcessExit, ProcessLimits, ProcessSpec, Stream, TransportError,
        TransportEvent, WriteOutcome,
    },
};
use serde_json::{Value, json};

const DEADLINE: Duration = Duration::from_secs(10);

fn fixture_path() -> PathBuf {
    let test_executable = env::current_exe().unwrap();
    let profile_directory = test_executable.parent().unwrap().parent().unwrap();
    let fixture = profile_directory
        .join("examples")
        .join(format!("process_fixture{}", env::consts::EXE_SUFFIX));
    assert!(
        fixture.is_file(),
        "cargo test must build the process_fixture example before running these tests"
    );
    fixture
}

fn workspace() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn spec(mode: &str) -> ProcessSpec {
    ProcessSpec::new(fixture_path(), workspace()).arg(OsString::from(mode))
}

fn spawn(mode: &str) -> ManagedProcess {
    ManagedProcess::spawn(spec(mode), ProcessLimits::default()).unwrap()
}

fn receive(process: &mut ManagedProcess, deadline: Instant) -> TransportEvent {
    let remaining = deadline.saturating_duration_since(Instant::now());
    assert!(
        !remaining.is_zero(),
        "synthetic process exceeded its deadline"
    );
    process
        .recv_timeout(remaining)
        .expect("expected a transport event before the deadline")
}

fn next_stdout(process: &mut ManagedProcess) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        match receive(process, deadline) {
            TransportEvent::Stdout(value) => return value,
            TransportEvent::FrameError(error) => panic!("unexpected frame error: {error:?}"),
            TransportEvent::ReadError { stream, kind } => {
                panic!("unexpected {stream:?} read error: {kind:?}");
            }
            TransportEvent::StreamClosed(Stream::Stdout) => {
                panic!("stdout closed before its expected frame");
            }
            _ => {}
        }
    }
}

fn collect_closed(process: &mut ManagedProcess) -> Vec<TransportEvent> {
    let deadline = Instant::now() + DEADLINE;
    let mut events = Vec::new();
    let (mut stdout_closed, mut stderr_closed, mut writer_closed) = (false, false, false);
    while !(stdout_closed && stderr_closed && writer_closed) {
        let event = receive(process, deadline);
        match &event {
            TransportEvent::StreamClosed(Stream::Stdout) => {
                assert!(!stdout_closed, "stdout EOF must only be observed once");
                stdout_closed = true;
            }
            TransportEvent::StreamClosed(Stream::Stderr) => {
                assert!(!stderr_closed, "stderr EOF must only be observed once");
                stderr_closed = true;
            }
            TransportEvent::WriterClosed => {
                assert!(!writer_closed, "writer closure must only be observed once");
                writer_closed = true;
            }
            TransportEvent::ReadError { stream, kind } => {
                panic!("unexpected {stream:?} read error: {kind:?}");
            }
            _ => {}
        }
        events.push(event);
    }
    events
}

fn wait_exit(process: &mut ManagedProcess) -> ProcessExit {
    let deadline = Instant::now() + DEADLINE;
    loop {
        if let Some(exit) = process.try_wait().unwrap() {
            return exit;
        }
        assert!(Instant::now() < deadline, "process exit was not observed");
        thread::sleep(Duration::from_millis(5));
    }
}

fn stdout_frames(events: &[TransportEvent]) -> Vec<&Value> {
    events
        .iter()
        .filter_map(|event| match event {
            TransportEvent::Stdout(value) => Some(value),
            _ => None,
        })
        .collect()
}

fn stderr_bytes(events: &[TransportEvent]) -> Vec<u8> {
    events
        .iter()
        .filter_map(|event| match event {
            TransportEvent::Stderr(bytes) => Some(bytes.as_slice()),
            _ => None,
        })
        .flatten()
        .copied()
        .collect()
}

#[test]
fn literal_arguments_cwd_and_one_explicit_environment_value_reach_the_process() {
    let arguments = [
        "with spaces",
        "quote\"and\\backslash",
        "修订完成",
        "& echo not-a-command | > nowhere ; $(not-a-command)",
        "%PRISMLAB_SYNTHETIC_MARKER%",
        "$PRISMLAB_SYNTHETIC_MARKER",
        "",
        "line\nnext\t\u{8}",
    ];
    let mut command = spec("inspect").env("PRISMLAB_SYNTHETIC_MARKER", "synthetic-only");
    for argument in arguments {
        command = command.arg(OsString::from(argument));
    }
    let mut process = ManagedProcess::spawn(command, ProcessLimits::default()).unwrap();
    process.close_stdin();
    let events = collect_closed(&mut process);
    let frames = stdout_frames(&events);
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["args"], json!(arguments));
    assert_eq!(frames[0]["marker"], "synthetic-only");
    assert_eq!(
        PathBuf::from(frames[0]["cwd"].as_str().unwrap())
            .canonicalize()
            .unwrap(),
        workspace().canonicalize().unwrap()
    );
    assert!(wait_exit(&mut process).success);
}

#[test]
fn queued_frames_flush_in_order_and_report_pipe_writes_separately_from_echoes() {
    let mut process = spawn("echo");
    let inputs = [
        json!({"sequence":1,"text":"first"}),
        json!({"sequence":2,"text":"修订完成\nsecond"}),
        json!({"sequence":3,"text":"last"}),
    ];
    let ids = inputs
        .iter()
        .map(|value| process.send_json(value).unwrap())
        .collect::<Vec<_>>();
    assert_ne!(ids[0], ids[1]);
    assert_ne!(ids[1], ids[2]);
    process.close_stdin();
    assert!(process.send_json(&json!({"late":true})).is_err());
    let events = collect_closed(&mut process);
    let frames = stdout_frames(&events);
    let echoed = frames
        .iter()
        .map(|frame| serde_json::from_str::<Value>(frame["line"].as_str().unwrap()).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(echoed, inputs);
    let writes = events
        .iter()
        .filter_map(|event| match event {
            TransportEvent::WriteCompleted { id, outcome } => Some((id, outcome)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(writes.len(), inputs.len());
    for (((id, outcome), expected_id), input) in writes.iter().zip(&ids).zip(&inputs) {
        assert_eq!(*id, expected_id);
        assert_eq!(
            **outcome,
            WriteOutcome::Written {
                bytes: serde_json::to_vec(input).unwrap().len() + 1,
            }
        );
    }
    assert!(wait_exit(&mut process).success);
}

#[test]
fn fragmented_utf8_is_decoded_without_mixing_stderr_or_delivering_an_eof_tail() {
    let mut process = spawn("fragments");
    process.close_stdin();
    let events = collect_closed(&mut process);
    assert_eq!(
        stdout_frames(&events),
        [&json!({"message":"修订完成"}), &json!({"sequence":2})]
    );
    assert_eq!(
        stderr_bytes(&events),
        "synthetic stderr: 修订\r\n".as_bytes()
    );
    let errors = events
        .iter()
        .filter_map(|event| match event {
            TransportEvent::FrameError(error) => Some(*error),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(errors, [FrameError::TruncatedFrame]);
    assert!(wait_exit(&mut process).success);
}

#[test]
fn frame_errors_preserve_valid_prefix_and_suffix_through_the_actual_pipe() {
    let limits = ProcessLimits {
        max_frame_bytes: 64,
        ..ProcessLimits::default()
    };
    let mut process = ManagedProcess::spawn(spec("invalid-frames"), limits).unwrap();
    process.close_stdin();
    let events = collect_closed(&mut process);
    assert_eq!(stdout_frames(&events), [&json!({}), &json!({"after":true})]);
    let errors = events
        .iter()
        .filter_map(|event| match event {
            TransportEvent::FrameError(error) => Some(*error),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        errors,
        [
            FrameError::InvalidJson,
            FrameError::ExpectedObject,
            FrameError::InvalidUtf8,
            FrameError::TooLarge,
        ]
    );
    assert!(wait_exit(&mut process).success);
}

#[test]
fn a_full_stderr_pipe_does_not_prevent_stdout_completion_with_a_tiny_event_queue() {
    let limits = ProcessLimits {
        event_queue_capacity: 1,
        ..ProcessLimits::default()
    };
    let mut process = ManagedProcess::spawn(spec("flood-stderr"), limits).unwrap();
    process.close_stdin();
    let events = collect_closed(&mut process);
    assert_eq!(
        stdout_frames(&events),
        [
            &json!({"event":"flood-start"}),
            &json!({"event":"flood-end"})
        ]
    );
    assert_eq!(stderr_bytes(&events), vec![b'x'; 256 * 1024]);
    assert!(wait_exit(&mut process).success);
}

#[test]
fn nonzero_exit_remains_distinct_from_protocol_output_and_stream_closure() {
    let mut process = spawn("exit");
    process.close_stdin();
    let events = collect_closed(&mut process);
    assert_eq!(
        stdout_frames(&events),
        [&json!({"event":"exiting","code":23})]
    );
    assert_eq!(stderr_bytes(&events), b"synthetic nonzero exit\n");
    let exit = wait_exit(&mut process);
    assert!(!exit.success);
    assert_eq!(exit.code, Some(23));
    assert_eq!(process.try_wait().unwrap().unwrap().code, Some(23));
}

#[test]
fn a_pipe_closed_after_a_prefix_cannot_report_the_large_frame_as_written() {
    let limits = ProcessLimits {
        max_frame_bytes: 8 * 1024 * 1024,
        ..ProcessLimits::default()
    };
    let mut process = ManagedProcess::spawn(spec("read-prefix-exit"), limits).unwrap();
    assert_eq!(next_stdout(&mut process), json!({"event":"ready"}));
    let id = process
        .send_json(&json!({"synthetic":"x".repeat(4 * 1024 * 1024)}))
        .unwrap();
    process.close_stdin();
    let events = collect_closed(&mut process);
    assert_eq!(stdout_frames(&events), [&json!({"event":"prefix-read"})]);
    let outcome = events.iter().find_map(|event| match event {
        TransportEvent::WriteCompleted {
            id: observed,
            outcome,
        } if *observed == id => Some(outcome),
        _ => None,
    });
    assert!(matches!(outcome, Some(WriteOutcome::Indeterminate { .. })));
    assert!(wait_exit(&mut process).success);
}

#[test]
fn a_full_write_queue_rejects_new_work_and_resolves_every_previously_accepted_write() {
    let limits = ProcessLimits {
        max_frame_bytes: 8 * 1024 * 1024,
        write_queue_capacity: 1,
        ..ProcessLimits::default()
    };
    let mut process = ManagedProcess::spawn(spec("idle"), limits).unwrap();
    assert_eq!(next_stdout(&mut process)["event"], "idle");
    let input = json!({"synthetic":"x".repeat(4 * 1024 * 1024)});
    let mut accepted = Vec::new();
    let mut rejected = false;
    for _ in 0..8 {
        match process.send_json(&input) {
            Ok(id) => accepted.push(id),
            Err(TransportError::QueueFull) => {
                rejected = true;
                break;
            }
            Err(error) => panic!("expected queue backpressure, not {error:?}"),
        }
    }
    assert!(!accepted.is_empty());
    assert!(
        rejected,
        "a blocked writer must not allow an unbounded queue"
    );
    process.terminate().unwrap();
    process.close_stdin();
    let events = collect_closed(&mut process);
    let writes = events
        .iter()
        .filter_map(|event| match event {
            TransportEvent::WriteCompleted { id, outcome } => Some((id, outcome)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(writes.len(), accepted.len());
    for ((id, outcome), expected) in writes.iter().zip(&accepted) {
        assert_eq!(*id, expected);
        assert!(matches!(
            outcome,
            WriteOutcome::NotWritten | WriteOutcome::Indeterminate { .. }
        ));
    }
    assert!(!wait_exit(&mut process).success);
}

#[test]
fn native_interrupt_uses_stdin_and_the_process_can_exit_gracefully() {
    let mut process = spawn("wait");
    assert_eq!(next_stdout(&mut process), json!({"event":"ready"}));
    assert!(process.try_wait().unwrap().is_none());
    process.send_json(&json!({"method":"interrupt"})).unwrap();
    process.close_stdin();
    let events = collect_closed(&mut process);
    assert_eq!(stdout_frames(&events), [&json!({"event":"interrupted"})]);
    assert!(wait_exit(&mut process).success);
}

#[test]
fn group_termination_closes_descendant_pipes_without_stopping_an_unrelated_process() {
    let mut tree = spawn("spawn-descendant");
    let mut depth_one = false;
    let mut depth_two = false;
    let mut grandchild_ready = false;
    for _ in 0..3 {
        let frame = next_stdout(&mut tree);
        match (frame["event"].as_str(), frame["depth"].as_u64()) {
            (Some("descendant"), Some(1)) => depth_one = true,
            (Some("descendant"), Some(2)) => depth_two = true,
            (Some("idle"), _) => grandchild_ready = true,
            _ => panic!("unexpected descendant fixture frame"),
        }
        assert!(frame["pid"].as_u64().unwrap() > 0);
    }
    assert!(depth_one && depth_two && grandchild_ready);
    let mut unrelated = spawn("wait");
    assert_eq!(next_stdout(&mut unrelated), json!({"event":"ready"}));

    tree.terminate().unwrap();
    assert!(tree.send_json(&json!({"late":true})).is_err());
    tree.close_stdin();
    collect_closed(&mut tree);
    assert!(!wait_exit(&mut tree).success);

    assert!(unrelated.try_wait().unwrap().is_none());
    unrelated.send_json(&json!({"method":"interrupt"})).unwrap();
    unrelated.close_stdin();
    let events = collect_closed(&mut unrelated);
    assert_eq!(stdout_frames(&events), [&json!({"event":"interrupted"})]);
    assert!(wait_exit(&mut unrelated).success);
}

#[test]
fn explicit_shutdown_reaps_the_process_and_drains_pipe_workers() {
    let mut process = spawn("idle");
    assert_eq!(next_stdout(&mut process)["event"], "idle");
    let report = process.shutdown(DEADLINE);
    assert!(!report.timed_out);
    assert!(report.termination_error.is_none());
    assert!(report.wait_error.is_none());
    assert!(report.leader_exit.is_some());
    assert!(report.stdout_closed && report.stderr_closed && report.writer_closed);
    assert!(process.send_json(&json!({"late":true})).is_err());
}

#[test]
fn graceful_shutdown_flushes_input_and_preserves_native_success_and_failure() {
    for (mode, expected_code) in [("echo", 0), ("exit", 23)] {
        let mut process = spawn(mode);
        let write = if mode == "echo" {
            Some(process.send_json(&json!({"last":"input"})).unwrap())
        } else {
            assert_eq!(next_stdout(&mut process)["code"], 23);
            None
        };
        let report = process.shutdown_after_input_close(Duration::from_secs(2));
        assert!(!report.timed_out && !report.batch_limit_reached);
        assert!(report.termination_error.is_none() && report.wait_error.is_none());
        assert!(report.stdout_closed && report.stderr_closed && report.writer_closed);
        assert_eq!(
            report.leader_exit,
            Some(ProcessExit {
                success: expected_code == 0,
                code: Some(expected_code),
            })
        );
        #[cfg(unix)]
        assert!(matches!(
            nix::sys::wait::waitpid(
                nix::unistd::Pid::from_raw(process.id() as i32),
                Some(nix::sys::wait::WaitPidFlag::WNOHANG)
            ),
            Err(nix::errno::Errno::ECHILD)
        ));
        if let Some(id) = write {
            assert!(report.events.iter().any(|event| matches!(event,
                TransportEvent::WriteCompleted { id: actual, outcome: WriteOutcome::Written { .. } }
                    if *actual == id)));
            assert_eq!(stdout_frames(&report.events).len(), 1);
        }
        assert_eq!(
            process.send_json(&json!({"late":true})),
            Err(TransportError::InputClosed)
        );
    }
}

#[test]
fn graceful_shutdown_still_terminates_a_peer_that_ignores_input_closure() {
    let mut process = spawn("idle");
    assert_eq!(next_stdout(&mut process)["event"], "idle");
    let started = Instant::now();
    let report = process.shutdown_after_input_close(Duration::from_secs(1));
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(report.termination_error.is_none() && report.wait_error.is_none());
    assert!(!report.leader_exit.unwrap().success);
    assert!(report.stdout_closed && report.stderr_closed && report.writer_closed);
}

#[test]
fn graceful_shutdown_preserves_bounded_batches_and_all_final_receipts() {
    let capacity = 2;
    let mut process = ManagedProcess::spawn(
        spec("echo"),
        ProcessLimits {
            event_queue_capacity: capacity,
            ..ProcessLimits::default()
        },
    )
    .unwrap();
    let ids: Vec<_> = (0..4)
        .map(|n| process.send_json(&json!({"n":n})).unwrap())
        .collect();
    let deadline = Instant::now() + DEADLINE;
    let mut events = Vec::new();
    loop {
        assert!(Instant::now() < deadline);
        let report = process.shutdown_after_input_close(Duration::from_secs(2));
        assert!(report.events.len() <= capacity);
        assert!(report.termination_error.is_none() && report.wait_error.is_none());
        events.extend(report.events);
        if report.stdout_closed && report.stderr_closed && report.writer_closed {
            assert!(report.leader_exit.unwrap().success);
            break;
        }
        assert!(report.batch_limit_reached);
    }
    assert_eq!(stdout_frames(&events).len(), ids.len());
    for expected in ids {
        assert_eq!(events.iter().filter(|event| matches!(event,
            TransportEvent::WriteCompleted { id, outcome: WriteOutcome::Written { .. } } if *id == expected
        )).count(), 1);
    }
}

#[test]
fn shutdown_bounds_each_event_batch_and_subsequent_batches_preserve_remaining_output() {
    let capacity = 2;
    let limits = ProcessLimits {
        max_frame_bytes: 64,
        event_queue_capacity: capacity,
        ..ProcessLimits::default()
    };
    let mut process = ManagedProcess::spawn(spec("invalid-frames"), limits).unwrap();
    process.close_stdin();
    // This transcript fits in the OS pipe even while the small event queues fill.
    // Observe normal exit first so termination cannot truncate its known output.
    assert!(wait_exit(&mut process).success);
    let deadline = Instant::now() + DEADLINE;
    let mut events = Vec::new();
    let mut limited_batches = 0;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "shutdown batches did not finish");
        let report = process.shutdown(remaining);
        assert!(!report.timed_out);
        assert!(report.termination_error.is_none());
        assert!(report.wait_error.is_none());
        assert!(report.events.len() <= capacity);
        if report.batch_limit_reached {
            assert_eq!(report.events.len(), capacity);
            limited_batches += 1;
        }
        events.extend(report.events);
        if report.stdout_closed && report.stderr_closed && report.writer_closed {
            assert!(report.leader_exit.unwrap().success);
            break;
        }
        assert!(report.batch_limit_reached);
    }
    assert!(limited_batches > 0);
    assert_eq!(stdout_frames(&events), [&json!({}), &json!({"after":true})]);
    let errors = events
        .iter()
        .filter_map(|event| match event {
            TransportEvent::FrameError(error) => Some(*error),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        errors,
        [
            FrameError::InvalidJson,
            FrameError::ExpectedObject,
            FrameError::InvalidUtf8,
            FrameError::TooLarge,
        ]
    );
    for closure in [
        TransportEvent::StreamClosed(Stream::Stdout),
        TransportEvent::StreamClosed(Stream::Stderr),
        TransportEvent::WriterClosed,
    ] {
        assert_eq!(events.iter().filter(|event| **event == closure).count(), 1);
    }
}

#[test]
fn observing_leader_exit_keeps_ownership_of_descendants_that_still_hold_the_pipes() {
    let mut process = spawn("exit-leaving-descendant");
    let frames = [next_stdout(&mut process), next_stdout(&mut process)];
    assert!(frames.iter().any(|value| value["event"] == "descendant"));
    assert!(frames.iter().any(|value| value["event"] == "idle"));
    assert!(wait_exit(&mut process).success);
    let report = process.shutdown(DEADLINE);
    assert!(!report.timed_out);
    assert!(report.termination_error.is_none());
    assert!(report.wait_error.is_none());
    assert!(report.leader_exit.unwrap().success);
    assert!(report.stdout_closed && report.stderr_closed && report.writer_closed);
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn unix_leader_observation_preserves_wait_ownership_until_explicit_shutdown_reaps_it() {
    use nix::{
        errno::Errno,
        sys::wait::{Id, WaitPidFlag, WaitStatus, waitid, waitpid},
        unistd::Pid,
    };

    let mut process = spawn("exit-leaving-descendant");
    let pid = Pid::from_raw(i32::try_from(process.id()).unwrap());
    let frames = [next_stdout(&mut process), next_stdout(&mut process)];
    assert!(frames.iter().any(|value| value["event"] == "descendant"));
    assert!(frames.iter().any(|value| value["event"] == "idle"));
    assert!(wait_exit(&mut process).success);
    assert_eq!(
        waitid(
            Id::Pid(pid),
            WaitPidFlag::WEXITED | WaitPidFlag::WNOHANG | WaitPidFlag::WNOWAIT
        ),
        Ok(WaitStatus::Exited(pid, 0)),
        "observing leader exit must retain the owned child as the process-group identity anchor"
    );

    let report = process.shutdown(DEADLINE);
    assert!(!report.timed_out);
    assert!(report.termination_error.is_none());
    assert!(report.wait_error.is_none());
    assert!(report.leader_exit.unwrap().success);
    assert!(report.stdout_closed && report.stderr_closed && report.writer_closed);
    assert_eq!(
        waitpid(pid, Some(WaitPidFlag::WNOHANG)),
        Err(Errno::ECHILD),
        "explicit shutdown must reap the owned leader after terminating its group"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_leader_observation_reaps_via_the_owned_process_group_wrapper() {
    use nix::{
        errno::Errno,
        sys::wait::{WaitPidFlag, waitpid},
        unistd::Pid,
    };

    let mut process = spawn("exit-leaving-descendant");
    let pid = Pid::from_raw(i32::try_from(process.id()).unwrap());
    let frames = [next_stdout(&mut process), next_stdout(&mut process)];
    assert!(frames.iter().any(|value| value["event"] == "descendant"));
    assert!(frames.iter().any(|value| value["event"] == "idle"));
    assert!(wait_exit(&mut process).success);
    assert_eq!(
        waitpid(pid, Some(WaitPidFlag::WNOHANG)),
        Err(Errno::ECHILD),
        "Darwin's safe process-group wait must reap the leader exactly once"
    );

    let report = process.shutdown(DEADLINE);
    assert!(!report.timed_out);
    assert!(report.termination_error.is_none());
    assert!(report.wait_error.is_none());
    assert!(report.leader_exit.unwrap().success);
    assert!(report.stdout_closed && report.stderr_closed && report.writer_closed);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_shutdown_after_unobserved_leader_exit_reaps_zombie_group_without_eperm() {
    let mut process = spawn("exit");
    process.close_stdin();
    let _ = collect_closed(&mut process);
    // Allow the exited leader to settle into a zombie state without calling
    // try_wait(), then force shutdown directly to exercise XNU EPERM recovery.
    thread::sleep(Duration::from_millis(50));
    let report = process.shutdown(DEADLINE);
    assert!(!report.timed_out);
    assert!(report.termination_error.is_none());
    assert!(report.wait_error.is_none());
    assert_eq!(
        report.leader_exit,
        Some(ProcessExit {
            success: false,
            code: Some(23),
        })
    );
    assert!(report.stdout_closed && report.stderr_closed && report.writer_closed);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_resource_sampling_reports_only_the_owned_group() {
    let mut process = ManagedProcess::spawn(
        ProcessSpec::new("/bin/sleep", workspace()).arg("5"),
        ProcessLimits::default(),
    )
    .unwrap();
    let owned = process.owned_process();
    let deadline = Instant::now() + Duration::from_secs(3);
    let first = loop {
        let reading = owned.sample();
        if reading.memory_bytes.is_some() {
            break reading;
        }
        assert!(
            Instant::now() < deadline,
            "owned macOS process was not observed"
        );
        thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(first.source, "macos_process_group_ps");
    assert_eq!(first.process_count, 1);
    assert_eq!(first.uncertain_process_count, 0);
    assert!(first.processes[0].root);

    thread::sleep(Duration::from_millis(650));
    let second = owned.sample();
    assert_eq!(
        second.state,
        prismlab_runtime::process::ProcessResourceState::Observed
    );
    assert!(second.cpu_percent.is_some());
    assert!(second.sample_interval_ms.unwrap_or_default() >= 500);
    assert!(second.memory_bytes.is_some());

    let report = process.shutdown(DEADLINE);
    assert!(report.leader_exit.is_some());
    assert!(report.termination_error.is_none());
    assert!(report.wait_error.is_none());
}

#[test]
fn missing_program_and_missing_working_directory_fail_before_delivery() {
    let missing = workspace().join("nonexistent-prismlab-process-fixture");
    assert!(!missing.exists());
    assert!(
        ManagedProcess::spawn(
            ProcessSpec::new(missing.clone(), workspace()),
            ProcessLimits::default()
        )
        .is_err()
    );
    assert!(
        ManagedProcess::spawn(
            ProcessSpec::new(fixture_path(), missing),
            ProcessLimits::default()
        )
        .is_err()
    );
}

fn next_codex(process: &mut ManagedProcess, codec: &mut CodexProtocol) -> CodexEvent {
    codec.ingest(next_stdout(process)).unwrap()
}

#[test]
fn codex_handshake_approval_and_interrupt_cross_real_pipes_without_implying_process_exit() {
    let mut process = spawn("codex-script");
    let mut codec = CodexProtocol::new();
    let initialize = codec
        .initialize(
            RequestId::Integer(1),
            ClientInfo {
                name: "synthetic-test".into(),
                title: None,
                version: "0.0".into(),
            },
        )
        .unwrap();
    process.send_json(initialize.as_value()).unwrap();
    assert!(matches!(
        next_codex(&mut process, &mut codec),
        CodexEvent::InitializationAccepted { .. }
    ));
    process
        .send_json(codec.initialized().unwrap().as_value())
        .unwrap();
    let start_thread = codec
        .start_thread(RequestId::Integer(2), "synthetic-workspace")
        .unwrap();
    process.send_json(start_thread.as_value()).unwrap();
    assert!(matches!(
        next_codex(&mut process, &mut codec),
        CodexEvent::ThreadEstablished { .. }
    ));
    let start_turn = codec
        .start_turn(RequestId::Integer(3), "Synthetic fixture task")
        .unwrap();
    process.send_json(start_turn.as_value()).unwrap();
    assert!(matches!(
        next_codex(&mut process, &mut codec),
        CodexEvent::TurnStartAccepted { .. }
    ));
    assert!(matches!(
        next_codex(&mut process, &mut codec),
        CodexEvent::ApprovalRequested { .. }
    ));
    let decline = codec
        .respond_approval(
            &RequestId::String("approval-1".into()),
            ApprovalDecision::Decline,
        )
        .unwrap();
    process.send_json(decline.as_value()).unwrap();
    assert!(matches!(
        next_codex(&mut process, &mut codec),
        CodexEvent::RequestResolved { .. }
    ));
    let interrupt = codec.interrupt(RequestId::Integer(4)).unwrap();
    process.send_json(interrupt.as_value()).unwrap();
    assert!(matches!(
        next_codex(&mut process, &mut codec),
        CodexEvent::InterruptAccepted { .. }
    ));
    assert!(codec.active_turn_id().is_some());
    assert!(matches!(
        next_codex(&mut process, &mut codec),
        CodexEvent::Notification {
            kind: NotificationKind::TurnCompleted(TurnOutcome::Interrupted),
            ..
        }
    ));
    assert!(codec.active_turn_id().is_none());
    assert!(process.try_wait().unwrap().is_none());
    process.close_stdin();
    collect_closed(&mut process);
    assert!(wait_exit(&mut process).success);
}
