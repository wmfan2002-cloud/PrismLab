use super::*;
use serde_json::json;
use std::collections::VecDeque;

struct TestWriter<'a> {
    steps: VecDeque<io::Result<usize>>,
    flush_error: bool,
    cancel_on_write: Option<&'a AtomicBool>,
}

impl Write for TestWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some(cancel) = self.cancel_on_write {
            cancel.store(true, Ordering::Release);
        }
        self.steps.pop_front().unwrap_or(Ok(bytes.len()))
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.flush_error {
            Err(io::ErrorKind::BrokenPipe.into())
        } else {
            Ok(())
        }
    }
}

fn writer(steps: impl IntoIterator<Item = io::Result<usize>>) -> TestWriter<'static> {
    TestWriter {
        steps: steps.into_iter().collect(),
        flush_error: false,
        cancel_on_write: None,
    }
}

#[test]
fn partial_failure_zero_write_and_flush_failure_are_indeterminate() {
    let cancel = AtomicBool::new(false);
    for (steps, expected, kind) in [
        (
            vec![Ok(2), Err(io::ErrorKind::BrokenPipe.into())],
            2,
            io::ErrorKind::BrokenPipe,
        ),
        (vec![Ok(0)], 0, io::ErrorKind::WriteZero),
        (
            vec![Err(io::ErrorKind::PermissionDenied.into())],
            0,
            io::ErrorKind::PermissionDenied,
        ),
    ] {
        assert_eq!(
            write_frame(&mut writer(steps), b"{}\n", &cancel),
            WriteOutcome::Indeterminate {
                bytes_confirmed: expected,
                kind
            }
        );
    }
    let mut flush = writer([]);
    flush.flush_error = true;
    assert_eq!(
        write_frame(&mut flush, b"{}\n", &cancel),
        WriteOutcome::Indeterminate {
            bytes_confirmed: 3,
            kind: io::ErrorKind::BrokenPipe
        }
    );
    assert_eq!(
        write_frame(
            &mut writer([Err(io::ErrorKind::Interrupted.into()), Ok(3)]),
            b"{}\n",
            &cancel
        ),
        WriteOutcome::Written { bytes: 3 }
    );
}

#[test]
fn cancellation_distinguishes_unattempted_and_partial_writes() {
    let cancel = AtomicBool::new(true);
    assert_eq!(
        write_frame(&mut writer([]), b"{}\n", &cancel),
        WriteOutcome::NotWritten
    );
    cancel.store(false, Ordering::Release);
    let mut partial = TestWriter {
        steps: [Ok(1)].into(),
        flush_error: false,
        cancel_on_write: Some(&cancel),
    };
    assert_eq!(
        write_frame(&mut partial, b"{}\n", &cancel),
        WriteOutcome::Indeterminate {
            bytes_confirmed: 1,
            kind: io::ErrorKind::Interrupted
        }
    );
}

#[test]
fn a_failed_write_closes_admission_and_receipts_every_queued_message() {
    let (sender, writes) = mpsc::sync_channel(3);
    for id in 1..=3 {
        sender
            .send(PendingWrite {
                id: WriteId(id),
                bytes: b"{}\n".to_vec(),
            })
            .unwrap();
    }
    let (events, receiver) = mpsc::sync_channel(8);
    let accepting = Arc::new(Mutex::new(true));
    write_stream(
        writer([Err(io::ErrorKind::BrokenPipe.into())]),
        writes,
        events,
        Arc::new(AtomicBool::new(false)),
        accepting.clone(),
    );
    let events: Vec<_> = receiver.into_iter().collect();
    assert!(!*accepting.lock().unwrap());
    assert!(matches!(
        events[0],
        TransportEvent::WriteCompleted {
            id: WriteId(1),
            outcome: WriteOutcome::Indeterminate {
                bytes_confirmed: 0,
                ..
            }
        }
    ));
    for (event, id) in events[1..3].iter().zip(2..=3) {
        assert_eq!(
            event,
            &TransportEvent::WriteCompleted {
                id: WriteId(id),
                outcome: WriteOutcome::NotWritten
            }
        );
    }
    assert_eq!(events[3], TransportEvent::WriterClosed);
    assert!(
        sender
            .try_send(PendingWrite {
                id: WriteId(4),
                bytes: vec![]
            })
            .is_err()
    );
}

struct FailingReader(u8);
impl Read for FailingReader {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0 += 1;
        match self.0 {
            1 => Err(io::ErrorKind::Interrupted.into()),
            2 => {
                buffer[0] = b'{';
                Ok(1)
            }
            _ => Err(io::ErrorKind::Other.into()),
        }
    }
}

#[test]
fn read_errors_and_truncated_tail_precede_stream_closure() {
    let (sender, receiver) = mpsc::sync_channel(8);
    read_stream(
        FailingReader(0),
        Stream::Stdout,
        Some(NdjsonDecoder::new(64).unwrap()),
        sender,
    );
    assert_eq!(
        receiver.into_iter().collect::<Vec<_>>(),
        vec![
            TransportEvent::ReadError {
                stream: Stream::Stdout,
                kind: io::ErrorKind::Other
            },
            TransportEvent::FrameError(FrameError::TruncatedFrame),
            TransportEvent::StreamClosed(Stream::Stdout),
        ]
    );
}

#[test]
fn stderr_backpressure_does_not_consume_stdout_or_write_receipt_capacity() {
    let (stdout, out_rx) = mpsc::sync_channel(1);
    let (stderr, err_rx) = mpsc::sync_channel(1);
    let (writes, write_rx) = mpsc::sync_channel(1);
    stderr
        .send(TransportEvent::Stderr(b"noise".to_vec()))
        .unwrap();
    assert!(matches!(
        stderr.try_send(TransportEvent::Stderr(vec![0])),
        Err(TrySendError::Full(_))
    ));
    stdout
        .try_send(TransportEvent::Stdout(json!({"ready":true})))
        .unwrap();
    writes.try_send(TransportEvent::WriterClosed).unwrap();
    let receivers = [out_rx, err_rx, write_rx];
    let mut next = 1;
    assert!(matches!(
        next_event(&receivers, &mut next, Duration::ZERO),
        Ok(TransportEvent::Stderr(_))
    ));
    stderr.try_send(TransportEvent::Stderr(vec![0])).unwrap();
    assert_eq!(
        next_event(&receivers, &mut next, Duration::ZERO),
        Ok(TransportEvent::WriterClosed)
    );
    assert!(matches!(
        next_event(&receivers, &mut next, Duration::ZERO),
        Ok(TransportEvent::Stdout(_))
    ));
    assert!(matches!(
        next_event(&receivers, &mut next, Duration::ZERO),
        Ok(TransportEvent::Stderr(_))
    ));
    assert_eq!(
        next_event(&receivers, &mut next, Duration::ZERO),
        Err(RecvTimeoutError::Timeout)
    );
    drop((stdout, stderr, writes));
    assert_eq!(
        next_event(&receivers, &mut next, Duration::ZERO),
        Err(RecvTimeoutError::Disconnected)
    );
}

/// Holds back the real group termination request, as a preempted owner thread
/// could; whatever the owner did to the peer before that request has this
/// long to take effect.
#[derive(Debug)]
struct DelayedKill(Box<dyn ChildWrapper>);

impl ChildWrapper for DelayedKill {
    fn inner(&self) -> &dyn ChildWrapper {
        self.0.as_ref()
    }
    fn inner_mut(&mut self) -> &mut dyn ChildWrapper {
        self.0.as_mut()
    }
    fn into_inner(self: Box<Self>) -> Box<dyn ChildWrapper> {
        self.0
    }
    #[cfg(windows)]
    fn process_handle(&self) -> Option<std::os::windows::io::BorrowedHandle<'_>> {
        self.0.process_handle()
    }
    fn start_kill(&mut self) -> io::Result<()> {
        thread::sleep(Duration::from_secs(1));
        self.0.start_kill()
    }
}

#[test]
fn forced_shutdown_terminates_before_input_closure_can_end_the_peer_normally() {
    // The fixture's "echo" mode exits 0 as soon as stdin reaches EOF, like an
    // agent with an active turn may. Closing input before requesting group
    // termination let it exit normally inside that window, so a forced
    // shutdown reported a native success.
    let fixture = std::env::current_exe()
        .unwrap()
        .parent()
        .and_then(|deps| deps.parent())
        .unwrap()
        .join("examples")
        .join(format!("process_fixture{}", std::env::consts::EXE_SUFFIX));
    assert!(
        fixture.is_file(),
        "build the process_fixture example before running these tests"
    );
    let spec = ProcessSpec::new(fixture, env!("CARGO_MANIFEST_DIR")).arg("echo");
    let child = spawn_child(&spec, Stdio::piped()).unwrap();
    let mut process = ManagedProcess::own(
        Box::new(DelayedKill(child)),
        ProcessLimits::default(),
        false,
    )
    .unwrap();
    process.send_json(&json!({"alive": true})).unwrap();
    // The echoed line proves the peer is running and blocked reading stdin.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        assert!(Instant::now() < deadline, "fixture did not echo its input");
        if let Ok(TransportEvent::Stdout(frame)) = process.recv_timeout(WAIT_SLICE)
            && frame["event"] == "echo"
        {
            break;
        }
    }
    let report = loop {
        assert!(Instant::now() < deadline, "forced shutdown did not finish");
        let report = process.shutdown(Duration::from_secs(5));
        if report.leader_exit.is_some()
            && report.stdout_closed
            && report.stderr_closed
            && report.writer_closed
        {
            break report;
        }
    };
    assert!(report.termination_error.is_none() && report.wait_error.is_none());
    assert!(!report.leader_exit.unwrap().success, "{report:?}");
}

#[test]
fn invalid_paths_and_zero_limits_are_rejected_before_spawning() {
    let cwd = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let spec = ProcessSpec::new(cwd.join("fixture.exe"), &cwd);
    for limits in [
        ProcessLimits {
            max_frame_bytes: 0,
            ..ProcessLimits::default()
        },
        ProcessLimits {
            write_queue_capacity: 0,
            ..ProcessLimits::default()
        },
        ProcessLimits {
            event_queue_capacity: 0,
            ..ProcessLimits::default()
        },
    ] {
        assert_eq!(
            validate_spec(&spec, limits),
            Err(TransportError::InvalidLimit)
        );
    }
    assert_eq!(
        validate_spec(
            &ProcessSpec::new("fixture.exe", &cwd),
            ProcessLimits::default()
        ),
        Err(TransportError::ProgramMustBeAbsolute)
    );
    assert_eq!(
        validate_spec(
            &ProcessSpec::new(cwd.join("fixture.exe"), "relative"),
            ProcessLimits::default()
        ),
        Err(TransportError::WorkingDirectoryMustBeAbsolute)
    );
    #[cfg(windows)]
    {
        for program in ["fixture.cmd", "fixture.bat"] {
            assert_eq!(
                validate_spec(
                    &ProcessSpec::new(cwd.join(program), &cwd),
                    ProcessLimits::default()
                ),
                Ok(())
            );
        }
        assert_eq!(
            validate_spec(
                &ProcessSpec::new(cwd.join("fixture"), &cwd),
                ProcessLimits::default()
            ),
            Err(TransportError::UnsupportedProgram)
        );
    }
}

#[cfg(windows)]
#[test]
fn npm_and_pnpm_cmd_shims_unwrap_without_shell_and_preserve_paths_with_spaces() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "prismlab shim paths {} {nonce}",
        std::process::id()
    ));
    let npm_dir = root.join("npm bin with spaces");
    let pnpm_dir = root.join("pnpm bin with spaces");
    std::fs::create_dir_all(npm_dir.join("node_modules/npm/bin")).unwrap();
    std::fs::create_dir_all(pnpm_dir.join("node_modules/pnpm/bin")).unwrap();
    for directory in [&npm_dir, &pnpm_dir] {
        std::fs::write(directory.join("node.exe"), b"fixture").unwrap();
    }
    std::fs::write(
        npm_dir.join("npm.cmd"),
        "@ECHO off\r\nSETLOCAL\r\nSET \"_prog=%~dp0\\node.exe\"\r\n\"%_prog%\" \"%~dp0\\node_modules\\npm\\bin\\npm-cli.js\" %*\r\n",
    ).unwrap();
    std::fs::write(
        pnpm_dir.join("pnpm.cmd"),
        "@ECHO off\r\n\"%~dp0\\node.exe\" \"%~dp0\\node_modules\\pnpm\\bin\\pnpm.cjs\" %*\r\n",
    )
    .unwrap();

    for (shim, expected_script) in [
        (
            npm_dir.join("npm.cmd"),
            npm_dir
                .join("node_modules")
                .join("npm")
                .join("bin")
                .join("npm-cli.js"),
        ),
        (
            pnpm_dir.join("pnpm.cmd"),
            pnpm_dir
                .join("node_modules")
                .join("pnpm")
                .join("bin")
                .join("pnpm.cjs"),
        ),
    ] {
        let caller_args = [
            OsString::from("--version"),
            OsString::from("value with spaces"),
        ];
        let (program, args) =
            startup::unwrap_windows_cmd(&shim, &caller_args, &[], &[], false).unwrap();
        assert_eq!(program, shim.parent().unwrap().join("node.exe"));
        assert_eq!(std::path::Path::new(&args[0]), expected_script.as_path());
        assert_eq!(args[1..], caller_args);
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn cmd_shims_strip_a_leading_utf8_bom() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("prismlab shim bom {nonce}"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("node.exe"), b"fixture").unwrap();
    let shim = root.join("bom.cmd");
    std::fs::write(&shim, "\u{feff}node \"%~dp0\\cli.js\" %*\r\n").unwrap();

    let (program, args) = startup::unwrap_windows_cmd(&shim, &[], &[], &[], true).unwrap();

    assert_eq!(program, root.join("node.exe"));
    assert_eq!(
        std::path::Path::new(&args[0]),
        root.join("cli.js").as_path()
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn rem_and_double_colon_comment_lines_are_never_parsed_as_commands() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("prismlab shim comments {nonce}"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("evil.exe"), b"fixture").unwrap();

    for (index, comment) in [
        "  @REM disabled & \"%~dp0\\evil.exe\" %*\r\n",
        "  @:: disabled & \"%~dp0\\evil.exe\" %*\r\n",
    ]
    .into_iter()
    .enumerate()
    {
        let shim = root.join(format!("comment-{index}.cmd"));
        std::fs::write(&shim, comment).unwrap();
        assert_eq!(
            startup::unwrap_windows_cmd(&shim, &[], &[], &[], true),
            Err(TransportError::UnsupportedProgram)
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn bare_node_prefers_co_located_exe_and_never_selects_extensionless_node() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("prismlab shim node {nonce}"));
    let with_exe = root.join("with exe");
    let extensionless = root.join("extensionless only");
    std::fs::create_dir_all(&with_exe).unwrap();
    std::fs::create_dir_all(&extensionless).unwrap();
    std::fs::write(with_exe.join("node.exe"), b"exe fixture").unwrap();
    std::fs::write(with_exe.join("node"), b"extensionless fixture").unwrap();
    std::fs::write(extensionless.join("node"), b"extensionless fixture").unwrap();
    let local_shim = with_exe.join("cli.cmd");
    let no_exe_shim = extensionless.join("cli.cmd");
    for shim in [&local_shim, &no_exe_shim] {
        std::fs::write(shim, "node \"%~dp0\\cli.js\" %*\r\n").unwrap();
    }

    let (program, _) = startup::unwrap_windows_cmd(&local_shim, &[], &[], &[], true).unwrap();
    assert_eq!(program, with_exe.join("node.exe"));
    assert_eq!(
        startup::unwrap_windows_cmd(&no_exe_shim, &[], &[], &[], true),
        Err(TransportError::UnsupportedProgram)
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn duplicate_path_overrides_use_the_last_value() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("prismlab shim duplicate path {nonce}"));
    let first = root.join("first");
    let last = root.join("last");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&last).unwrap();
    std::fs::write(first.join("node.exe"), b"first fixture").unwrap();
    std::fs::write(last.join("node.exe"), b"last fixture").unwrap();
    let shim = root.join("cli.cmd");
    std::fs::write(&shim, "node \"%~dp0\\cli.js\" %*\r\n").unwrap();
    let first_path = std::env::join_paths([first.as_os_str()]).unwrap();
    let last_path = std::env::join_paths([last.as_os_str()]).unwrap();
    let overrides = [
        (OsString::from("PATH"), first_path),
        (OsString::from("PATH"), last_path),
    ];

    let (program, _) = startup::unwrap_windows_cmd(&shim, &[], &overrides, &[], true).unwrap();

    assert_eq!(program, last.join("node.exe"));
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn unrecognized_cmd_shim_is_refused_without_executing_batch_syntax() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root =
        std::env::temp_dir().join(format!("prismlab non shim {} {nonce}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let shim = root.join("not a recognized shim.cmd");
    std::fs::write(&shim, "@echo off\r\necho hello & del important.txt\r\n").unwrap();
    assert_eq!(
        startup::unwrap_windows_cmd(&shim, &[], &[], &[], false),
        Err(TransportError::UnsupportedProgram)
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(windows)]
#[test]
fn shell_reentry_and_external_exe_cmd_shims_are_refused() {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!(
        "prismlab-shell-reentry-{}-{nonce}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    for (filename, content) in [
        ("cmd-reentry.cmd", "@echo off\r\ncmd.exe /c echo %*\r\n"),
        (
            "ps-reentry.cmd",
            "@echo off\r\npowershell.exe -NoProfile -Command %*\r\n",
        ),
        (
            "external-exe.cmd",
            "@echo off\r\n\"C:\\Windows\\System32\\cmd.exe\" /c %*\r\n",
        ),
        (
            "escape-exe.cmd",
            "@echo off\r\n\"%~dp0\\..\\other\\tool.exe\" %*\r\n",
        ),
    ] {
        let shim = root.join(filename);
        std::fs::write(&shim, content).unwrap();
        assert_eq!(
            startup::unwrap_windows_cmd(&shim, &[], &[], &[], false),
            Err(TransportError::UnsupportedProgram),
            "{filename} must be refused"
        );
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn byte_limits_apply_before_queueing_and_diagnostics_redact_content() {
    assert_eq!(
        encode_frame(&json!([]), 64),
        Err(TransportError::InvalidFrame)
    );
    assert_eq!(
        encode_frame(&json!({}), 1),
        Err(TransportError::FrameTooLarge)
    );
    assert_eq!(encode_frame(&json!({}), 2).unwrap(), b"{}\n");
    assert_eq!(
        encode_frame(&json!({"s":"\n"}), 9),
        Err(TransportError::FrameTooLarge)
    );
    let mut buffer = FrameBuffer {
        bytes: vec![],
        limit: 1,
    };
    buffer.flush().unwrap();
    let secret = "PRIVATE_TOKEN";
    let spec = ProcessSpec::new(secret, secret)
        .arg(secret)
        .env(secret, secret);
    assert!(!format!("{spec:?}").contains(secret));
    for event in [
        TransportEvent::Stdout(json!({"secret": secret})),
        TransportEvent::Stderr(secret.as_bytes().to_vec()),
        TransportEvent::ReadError {
            stream: Stream::Stderr,
            kind: io::ErrorKind::Other,
        },
        TransportEvent::FrameError(FrameError::InvalidJson),
        TransportEvent::StreamClosed(Stream::Stdout),
        TransportEvent::WriteCompleted {
            id: WriteId(1),
            outcome: WriteOutcome::NotWritten,
        },
        TransportEvent::WriterClosed,
    ] {
        assert!(!format!("{event:?}").contains(secret));
    }
    assert_eq!(WriteId(1).get(), 1);
    for error in [
        TransportError::InvalidLimit,
        TransportError::ProgramMustBeAbsolute,
        TransportError::WorkingDirectoryMustBeAbsolute,
        TransportError::UnsupportedProgram,
        TransportError::Spawn(io::ErrorKind::NotFound),
        TransportError::WorkerStart(io::ErrorKind::Other),
        TransportError::PipesUnavailable,
        TransportError::InputClosed,
        TransportError::QueueFull,
        TransportError::InvalidFrame,
        TransportError::FrameTooLarge,
        TransportError::SequenceExhausted,
        TransportError::Control(io::ErrorKind::PermissionDenied),
        TransportError::Wait(io::ErrorKind::Other),
    ] {
        assert!(!error.to_string().is_empty());
        assert!(error.source().is_none());
    }
}
