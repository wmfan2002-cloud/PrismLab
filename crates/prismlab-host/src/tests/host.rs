use super::*;

#[test]
fn command_components_keep_existing_separator_characters_unambiguous() {
    assert_ne!(
        compound_id("a/b", "c", "begin"),
        compound_id("a", "b/c", "begin")
    );
    assert_ne!(
        compound_id("汉/a", "1:x", "prepare"),
        compound_id("汉", "a/1:x", "prepare")
    );
}

#[test]
fn host_errors_and_public_diagnostics_are_stable_and_redacted() {
    let cases = [
        (
            HostError::InvalidPlan,
            "invalid explicit runtime launch plan",
        ),
        (HostError::Limit, "host resource limit reached"),
        (
            HostError::LaunchDenied,
            "launch policy did not approve this program",
        ),
        (
            HostError::LaunchReplayed,
            "persisted launch was already consumed; reconcile instead of spawning again",
        ),
        (
            HostError::AlreadyActive,
            "this Lab session already has an owned writer",
        ),
        (
            HostError::UnknownSession,
            "host does not own this active session",
        ),
        (
            HostError::NotReady,
            "native session handshake is not complete",
        ),
        (
            HostError::NeedsReconciliation,
            "native channel needs reconciliation before another write",
        ),
        (
            HostError::Binding,
            "runtime channel does not match the fixed task/run/session binding",
        ),
        (
            HostError::UnsupportedDelivery,
            "this message needs a continuation or injection contract not supported by this host",
        ),
        (
            ApplicationError::Busy.into(),
            "durable application operation failed; inspect recorded state",
        ),
        (
            WorkspaceError::AlreadyOwned.into(),
            "workspace ownership could not be established",
        ),
        (
            TransportError::Spawn(std::io::ErrorKind::PermissionDenied).into(),
            "managed process transport failed",
        ),
        (
            ClaudeError::InvalidField("uuid").into(),
            "native protocol validation failed",
        ),
        (
            CodexError::TurnMismatch.into(),
            "native protocol validation failed",
        ),
        (
            BindingError::NativeSessionMismatch.into(),
            "runtime channel does not match the fixed task/run/session binding",
        ),
    ];
    for (error, expected) in cases {
        assert_eq!(error.to_string(), expected);
        assert!(std::error::Error::source(&error).is_none());
        assert!(!format!("{error:?}").is_empty());
    }
    let credentials = HostCredentials {
        dispatcher: "secret-dispatcher".into(),
        runtime: "secret-runtime".into(),
    };
    let binding = crate::PrivateStateBinding {
        environment_variable: "secret-variable".into(),
        evidence: "secret-capability-detail".into(),
    };
    let runtime = Runtime::Claude {
        native_session: NativeSessionId::new("secret-native-id").unwrap(),
        input_uuid: "secret-input-id".into(),
    };
    let diagnostics = format!("{credentials:?} {binding:?} {runtime:?}");
    assert!(!diagnostics.contains("secret"));
}

struct ReceiptPolicy;

impl Policy for ReceiptPolicy {
    fn authenticate(&self, credential: &str) -> Result<Principal, PolicyDenied> {
        let role = match credential {
            "user" => Role::User,
            "dispatcher" => Role::Dispatcher,
            "runtime" => Role::Runtime {
                task: "task".into(),
                run: "run".into(),
                instance: "worker".into(),
            },
            _ => return Err(PolicyDenied),
        };
        Ok(Principal {
            project: "project".into(),
            subject: credential.into(),
            role,
        })
    }

    fn authorize(&self, _: &Principal, _: PolicyOperation<'_>) -> Result<(), PolicyDenied> {
        Ok(())
    }
}

impl LaunchPolicy for ReceiptPolicy {
    fn authorize_launch(
        &self,
        plan: &LaunchPlan,
        _: &std::path::Path,
        _: &std::path::Path,
    ) -> Result<(), crate::LaunchDenied> {
        if plan.private_state.evidence == "synthetic-fixture-only" {
            Ok(())
        } else {
            Err(crate::LaunchDenied)
        }
    }
}

struct ReceiptDirectory(PathBuf);

impl ReceiptDirectory {
    fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("prismlab-host-receipt-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(root.join("work")).unwrap();
        std::fs::create_dir(root.join("private")).unwrap();
        Self(root)
    }
}

impl Drop for ReceiptDirectory {
    fn drop(&mut self) {
        assert_eq!(self.0.parent(), Some(std::env::temp_dir().as_path()));
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn busy_host_receipt_retry_retains_ticket_and_never_replays_the_input() {
    use prismlab_domain::{InstanceId, ProjectId, RunId, TaskId};
    use std::time::Instant;

    let directory = ReceiptDirectory::new();
    let lease = WorkspaceLease::acquire(
        &directory.0.join("work"),
        &directory.0.join("private"),
        ProjectId::new("project").unwrap(),
    )
    .unwrap();
    let mut host = Host::open(lease, ReceiptPolicy, ReceiptPolicy, HostLimits::default()).unwrap();
    let task = TaskId::new("task").unwrap();
    let session = SessionId::new("session").unwrap();
    let commands = [
        Command::Create {
            coordinator: None,
            requirements: Requirements {
                goal: "synthetic receipt test".into(),
                work_scope: "fixture".into(),
                deliverables: vec!["evidence".into()],
                acceptance_criteria: vec!["exactly one input".into()],
                fine_rules: None,
            },
        },
        Command::Authorize {
            authorization: "grant".into(),
            revision: 1,
            instance: "worker".into(),
            target: Target::NewRun,
        },
        Command::Dispatch {
            run: "run".into(),
            authorization: "grant".into(),
            retry: None,
        },
    ];
    let mut message_id = 0;
    for (version, command) in commands.into_iter().enumerate() {
        let result = host
            .application_mut()
            .execute(
                "user",
                CommandRequest {
                    id: format!("command-{version}"),
                    task_id: task.clone(),
                    expected_version: Some(version as u64),
                    command,
                },
            )
            .unwrap();
        if let Some(id) = result.outbox_ids.first() {
            message_id = *id;
        }
    }
    let mut executable = std::env::current_exe().unwrap();
    executable.pop();
    executable.pop();
    executable.push("examples");
    executable.push(if cfg!(windows) {
        "host_fixture.exe"
    } else {
        "host_fixture"
    });
    assert!(
        executable.is_file(),
        "build the host_fixture example before this test"
    );
    let plan = LaunchPlan {
        session: session.clone(),
        attempt: "attempt".into(),
        task,
        run: RunId::new("run").unwrap(),
        instance: InstanceId::new("worker").unwrap(),
        runtime: Runtime::Codex,
        runtime_version: "synthetic-1".into(),
        executable,
        arguments: vec!["codex-write-barrier".into()],
        environment: vec![],
        private_state: crate::PrivateStateBinding {
            environment_variable: "PRISMLAB_FIXTURE_STATE".into(),
            evidence: "synthetic-fixture-only".into(),
        },
        resume_verification: None,
    };
    assert!(!format!("{plan:?}").contains("synthetic-fixture-only"));
    host.launch(
        plan,
        HostCredentials {
            dispatcher: "dispatcher".into(),
            runtime: "runtime".into(),
        },
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !host.sessions[&session].ready || !host.sessions[&session].writes.is_empty() {
        host.pump(&session, 32, Duration::from_millis(20)).unwrap();
        assert!(Instant::now() < deadline);
    }
    assert!(!format!("{host:?}").contains(directory.0.to_str().unwrap()));
    let claim = host
        .application_mut()
        .claim_message("dispatcher", message_id, "input".into(), 0, 100)
        .unwrap();
    host.deliver(&session, &claim, 1).unwrap();

    // The fixture emits nothing until release-input exists; all handshake writes
    // are already persisted. The next event is therefore this input's receipt.
    let lock = rusqlite::Connection::open(host.workspace().database_path()).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE;").unwrap();
    assert!(matches!(
        host.pump(&session, 1, Duration::from_secs(5)),
        Err(HostError::Application(ApplicationError::Busy))
    ));
    let active = &host.sessions[&session];
    assert_eq!(active.writes.len(), 1);
    assert!(active.writes.values().next().unwrap().is_some());
    assert!(matches!(
        active.retained_events.front(),
        Some(TransportEvent::WriteCompleted {
            outcome: WriteOutcome::Written { .. },
            ..
        })
    ));
    assert_eq!(host.retained_event_count(&session).unwrap(), 1);
    assert!(matches!(
        host.retry_write_receipts(&session),
        Err(HostError::Application(ApplicationError::Busy))
    ));
    assert_eq!(host.retained_event_count(&session).unwrap(), 1);
    lock.execute_batch("ROLLBACK;").unwrap();
    assert_eq!(
        host.application().outbox(message_id).unwrap().state,
        DeliveryState::Writing
    );
    assert_eq!(host.retry_write_receipts(&session).unwrap(), 1);
    assert_eq!(
        host.application().outbox(message_id).unwrap().state,
        DeliveryState::Written
    );
    assert!(
        matches!(host.application().attempts(message_id).unwrap()[0].receipt, Some(WriteReceipt::Written { bytes }) if bytes > 0)
    );
    assert!(host.sessions[&session].writes.is_empty());
    assert_eq!(host.retained_event_count(&session).unwrap(), 0);
    assert_eq!(host.retry_write_receipts(&session).unwrap(), 0);
    assert!(host.sessions[&session].failed);
    assert!(matches!(
        host.deliver(&session, &claim, 1),
        Err(HostError::NeedsReconciliation)
    ));

    // Test-only FIFO sentinel on the owned synthetic pipe proves no new input
    // was queued by either failed or successful persistence retries.
    host.sessions
        .get_mut(&session)
        .unwrap()
        .send_control(serde_json::json!({"method":"fixture/input-count"}))
        .unwrap();
    let private = host.workspace().session_directory(&session).unwrap();
    std::fs::write(private.join("release-input"), "release").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let checkpoint = loop {
        if let Ok(text) = std::fs::read_to_string(private.join("input-count-checkpoint"))
            && let Ok(count) = text.parse::<u64>()
        {
            break count;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(checkpoint, 1);
    assert_eq!(host.application().attempts(message_id).unwrap().len(), 1);
    loop {
        let report = host.shutdown(&session, Duration::from_millis(100)).unwrap();
        if report.leader_exit.is_some()
            && report.stdout_closed
            && report.stderr_closed
            && report.writer_closed
        {
            break;
        }
        assert!(Instant::now() < deadline);
    }
    host.release(&session).unwrap();
}
