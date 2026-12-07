mod support;
use prismlab_application::*;
use prismlab_domain::{InstanceId, RunId};
use rusqlite::Connection;
use std::sync::atomic::Ordering;
use support::*;

fn intent(file: &FileDb) -> SessionIntent {
    SessionIntent {
        project: "project".into(),
        instance: "worker".into(),
        runtime: "synthetic".into(),
        runtime_version: "1.0-test".into(),
        private_state_dir: file.0.with_extension("native-state"),
        creation_attempt: "create-attempt".into(),
        run_binding: None,
    }
}

fn identity(file: &FileDb, session: &str) -> SessionIdentity {
    let intent = intent(file);
    SessionIdentity {
        project: intent.project,
        session: session.into(),
        instance: intent.instance,
        runtime: intent.runtime,
        private_state_dir: intent.private_state_dir,
        native_session_id: "native-exact".into(),
    }
}

fn receipt(file: &FileDb, session: &str) -> SessionReceipt {
    SessionReceipt {
        identity: identity(file, session),
        attempt: "create-attempt".into(),
        runtime_version: "1.0-test".into(),
    }
}

fn request(
    app: &Application<TestPolicy>,
    id: &str,
    session: &str,
    command: SessionCommand,
) -> SessionCommandRequest {
    let decision = matches!(
        command,
        SessionCommand::Prepare(_)
            | SessionCommand::BeginCreation
            | SessionCommand::RetryCreation { .. }
            | SessionCommand::BeginResume { .. }
    );
    SessionCommandRequest {
        id: id.into(),
        session_id: session.into(),
        expected_version: decision.then(|| app.session(session).map_or(0, |r| r.version)),
        command,
    }
}

fn execute_session(
    app: &mut Application<TestPolicy>,
    id: &str,
    session: &str,
    command: SessionCommand,
) -> SessionCommandResult {
    let request = request(app, id, session, command);
    app.execute_session("dispatch", request).unwrap()
}

fn prepare(app: &mut Application<TestPolicy>, file: &FileDb, session: &str) {
    execute_session(
        app,
        &format!("prepare-{session}"),
        session,
        SessionCommand::Prepare(intent(file)),
    );
}

fn active(app: &mut Application<TestPolicy>, file: &FileDb, session: &str) {
    prepare(app, file, session);
    execute_session(
        app,
        &format!("begin-{session}"),
        session,
        SessionCommand::BeginCreation,
    );
    execute_session(
        app,
        &format!("confirm-{session}"),
        session,
        SessionCommand::ConfirmCreated(receipt(file, session)),
    );
}

#[test]
fn intent_start_and_exact_native_confirmation_are_separate_durable_steps() {
    let file = FileDb::new();
    let mut app = file.app();
    prepare(&mut app, &file, "session");
    assert_eq!(
        app.session("session").unwrap().current_attempt().state,
        SessionAttemptState::Planned
    );
    assert_eq!(
        app.session_registration("session"),
        Err(ApplicationError::SessionNotConfirmed)
    );
    assert_eq!(app.session("session").unwrap().identity(), None);
    drop(app);
    let mut app = file.app();
    let started = execute_session(&mut app, "begin", "session", SessionCommand::BeginCreation);
    assert_eq!(
        started.record.current_attempt().state,
        SessionAttemptState::Starting
    );
    let confirmed = execute_session(
        &mut app,
        "confirm",
        "session",
        SessionCommand::ConfirmCreated(receipt(&file, "session")),
    );
    assert_eq!(
        confirmed.record.current_attempt().state,
        SessionAttemptState::Active
    );
    let registration = app.session_registration("session").unwrap();
    assert_eq!(registration.native_session_id().as_str(), "native-exact");
    assert_eq!(registration.instance_id().as_str(), "worker");
    let saved = app.session("session").unwrap();
    drop(app);
    let app = file.app();
    assert_eq!(app.session("session").unwrap(), saved);
    assert_eq!(app.session_audit("session").unwrap().len(), 3);
}

#[test]
fn only_trusted_dispatcher_and_policy_can_prepare_or_start_sessions() {
    let file = FileDb::new();
    let policy = TestPolicy::default();
    let denied = policy.deny.clone();
    let mut app = Application::new(file.open(), policy);
    let prepare = request(
        &app,
        "prepare",
        "session",
        SessionCommand::Prepare(intent(&file)),
    );
    for actor in ["user", "worker", "coordinator", "runtime"] {
        assert_eq!(
            app.execute_session(actor, prepare.clone()),
            Err(ApplicationError::Forbidden)
        );
    }
    denied.store(true, Ordering::SeqCst);
    assert_eq!(
        app.execute_session("dispatch", prepare.clone()),
        Err(ApplicationError::PolicyDenied)
    );
    denied.store(false, Ordering::SeqCst);
    app.execute_session("dispatch", prepare).unwrap();
    let begin = request(&app, "begin", "session", SessionCommand::BeginCreation);
    denied.store(true, Ordering::SeqCst);
    assert_eq!(
        app.execute_session("dispatch", begin.clone()),
        Err(ApplicationError::PolicyDenied)
    );
    denied.store(false, Ordering::SeqCst);
    app.execute_session("dispatch", begin).unwrap();
    denied.store(true, Ordering::SeqCst);
    execute_session(
        &mut app,
        "confirm",
        "session",
        SessionCommand::ConfirmCreated(receipt(&file, "session")),
    );
    assert_eq!(
        app.session("session").unwrap().current_attempt().state,
        SessionAttemptState::Active
    );
}

#[test]
fn confirmation_cannot_import_unstarted_external_or_mismatched_native_sessions() {
    let file = FileDb::new();
    let mut app = file.app();
    let confirm = request(
        &app,
        "unknown",
        "session",
        SessionCommand::ConfirmCreated(receipt(&file, "session")),
    );
    assert_eq!(
        app.execute_session("dispatch", confirm),
        Err(ApplicationError::NotFound)
    );
    prepare(&mut app, &file, "session");
    let confirm = request(
        &app,
        "before-start",
        "session",
        SessionCommand::ConfirmCreated(receipt(&file, "session")),
    );
    assert_eq!(
        app.execute_session("dispatch", confirm),
        Err(ApplicationError::BindingMismatch)
    );
    execute_session(&mut app, "begin", "session", SessionCommand::BeginCreation);
    for (index, changed) in [
        "attempt", "project", "session", "instance", "runtime", "version", "path",
    ]
    .into_iter()
    .enumerate()
    {
        let mut receipt = receipt(&file, "session");
        match changed {
            "attempt" => receipt.attempt = "other".into(),
            "project" => receipt.identity.project = "other".into(),
            "session" => receipt.identity.session = "other".into(),
            "instance" => receipt.identity.instance = "other".into(),
            "runtime" => receipt.identity.runtime = "other".into(),
            "version" => receipt.runtime_version = "other".into(),
            "path" => receipt.identity.private_state_dir.push("other"),
            _ => unreachable!(),
        }
        let request = request(
            &app,
            &format!("mismatch-{index}"),
            "session",
            SessionCommand::ConfirmCreated(receipt),
        );
        assert_eq!(
            app.execute_session("dispatch", request),
            Err(if changed == "project" {
                ApplicationError::ProjectMismatch
            } else {
                ApplicationError::BindingMismatch
            })
        );
    }
    execute_session(
        &mut app,
        "confirm",
        "session",
        SessionCommand::ConfirmCreated(receipt(&file, "session")),
    );
    let mut changed = receipt(&file, "session");
    changed.identity.native_session_id = "different-native".into();
    let request = request(
        &app,
        "changed-native",
        "session",
        SessionCommand::ConfirmCreated(changed),
    );
    assert_eq!(
        app.execute_session("dispatch", request),
        Err(ApplicationError::BindingMismatch)
    );
    assert_eq!(app.session_audit("session").unwrap().len(), 3);
}

#[test]
fn replayed_begin_is_visible_and_never_grants_a_second_launch() {
    let file = FileDb::new();
    let mut app = file.app();
    prepare(&mut app, &file, "session");
    let begin = request(&app, "begin", "session", SessionCommand::BeginCreation);
    let first = app.execute_session("dispatch", begin.clone()).unwrap();
    assert!(!first.replayed);
    let replay = app.execute_session("dispatch", begin.clone()).unwrap();
    assert!(replay.replayed);
    assert_eq!(first.record, replay.record);
    let again = request(
        &app,
        "different-begin",
        "session",
        SessionCommand::BeginCreation,
    );
    assert_eq!(
        app.execute_session("dispatch", again),
        Err(ApplicationError::InvalidTransition)
    );
    let mut changed = begin;
    changed.expected_version = Some(2);
    assert_eq!(
        app.execute_session("dispatch", changed),
        Err(ApplicationError::IdempotencyConflict)
    );
    assert_eq!(app.session_audit("session").unwrap().len(), 2);
}

#[test]
fn restart_reconciliation_verification_and_authorized_resume_are_distinct() {
    let file = FileDb::new();
    let mut app = file.app();
    active(&mut app, &file, "session");
    drop(app);
    let mut app = file.app();
    assert_eq!(
        app.session("session").unwrap().current_attempt().state,
        SessionAttemptState::Active
    );
    execute_session(
        &mut app,
        "interrupt",
        "session",
        SessionCommand::MarkInterrupted {
            attempt: "create-attempt".into(),
            reason: "previous owner ended without closure".into(),
        },
    );
    execute_session(
        &mut app,
        "verify",
        "session",
        SessionCommand::VerifyResume {
            verification_id: "proof".into(),
            identity: identity(&file, "session"),
            evidence: "exact native identity and private storage verified".into(),
        },
    );
    assert_eq!(
        app.session("session").unwrap().current_attempt().state,
        SessionAttemptState::Reconcile
    );
    let resume = SessionCommand::BeginResume {
        attempt: "resume-1".into(),
        verification_id: "proof".into(),
        runtime_version: "2.0-test".into(),
        run_binding: None,
    };
    let blocked = request(&app, "blocked", "session", resume.clone());
    assert_eq!(
        app.execute_session("dispatch", blocked),
        Err(ApplicationError::SessionNeedsReconciliation)
    );
    execute_session(
        &mut app,
        "close",
        "session",
        SessionCommand::CloseAttempt {
            attempt: "create-attempt".into(),
            evidence: "owned channel ended; effects reconciled".into(),
        },
    );
    let resumed = execute_session(&mut app, "resume", "session", resume);
    assert_eq!(
        resumed.record.current_attempt().state,
        SessionAttemptState::Starting
    );
    let mut receipt = receipt(&file, "session");
    receipt.attempt = "resume-1".into();
    receipt.runtime_version = "2.0-test".into();
    execute_session(
        &mut app,
        "resumed",
        "session",
        SessionCommand::ConfirmResumed(receipt),
    );
    execute_session(
        &mut app,
        "late-close",
        "session",
        SessionCommand::CloseAttempt {
            attempt: "create-attempt".into(),
            evidence: "duplicate observed closure".into(),
        },
    );
    let record = app.session("session").unwrap();
    assert_eq!(record.current_attempt().state, SessionAttemptState::Active);
    assert_eq!(record.attempts.len(), 2);
    assert_eq!(record.native_session_id.as_deref(), Some("native-exact"));
    assert_eq!(record.intent.runtime_version, "1.0-test");
    assert_eq!(record.current_attempt().runtime_version, "2.0-test");
    drop(app);
    assert_eq!(file.app().session("session").unwrap(), record);
}

#[test]
fn a_never_confirmed_session_retries_creation_in_the_same_record() {
    let file = FileDb::new();
    let mut app = file.app();
    prepare(&mut app, &file, "session");
    execute_session(&mut app, "begin", "session", SessionCommand::BeginCreation);
    let retry = |attempt: &str| SessionCommand::RetryCreation {
        attempt: attempt.into(),
        runtime_version: "1.1-test".into(),
    };
    let early = request(&app, "retry-early", "session", retry("retry-1"));
    assert_eq!(
        app.execute_session("dispatch", early),
        Err(ApplicationError::SessionNeedsReconciliation)
    );
    let close = |attempt: &str| SessionCommand::CloseAttempt {
        attempt: attempt.into(),
        evidence: "owned process closed before any input".into(),
    };
    execute_session(&mut app, "close-first", "session", close("create-attempt"));
    let duplicate = request(&app, "retry-duplicate", "session", retry("create-attempt"));
    assert_eq!(
        app.execute_session("dispatch", duplicate),
        Err(ApplicationError::IdempotencyConflict)
    );
    let retried = execute_session(&mut app, "retry", "session", retry("retry-1")).record;
    assert_eq!(retried.attempts.len(), 2);
    let current = retried.current_attempt();
    assert_eq!(
        (current.id.as_str(), &current.kind, current.state),
        (
            "retry-1",
            &SessionAttemptKind::Creation,
            SessionAttemptState::Starting
        )
    );
    let mut confirmed = receipt(&file, "session");
    confirmed.attempt = "retry-1".into();
    confirmed.runtime_version = "1.1-test".into();
    execute_session(
        &mut app,
        "confirm-retry",
        "session",
        SessionCommand::ConfirmCreated(confirmed),
    );
    assert!(app.session_registration("session").is_ok());
    drop(app);
    // The persisted shape validates on reopen; a confirmed session never retries.
    let mut app = file.app();
    assert_eq!(app.session("session").unwrap().attempts.len(), 2);
    execute_session(&mut app, "close-retry", "session", close("retry-1"));
    let confirmed_retry = request(&app, "retry-confirmed", "session", retry("retry-2"));
    assert_eq!(
        app.execute_session("dispatch", confirmed_retry),
        Err(ApplicationError::InvalidTransition)
    );
    // A Run-bound session keeps its unique startup binding and never retries.
    let mut planned = intent(&file);
    planned.run_binding = Some(SessionRunBinding {
        task: "task".into(),
        run: "run-1".into(),
        revision: 1,
    });
    dispatch(&mut app);
    execute_session(
        &mut app,
        "prepare-bound",
        "bound",
        SessionCommand::Prepare(planned),
    );
    execute_session(
        &mut app,
        "begin-bound",
        "bound",
        SessionCommand::BeginCreation,
    );
    execute_session(&mut app, "close-bound", "bound", close("create-attempt"));
    let bound = request(&app, "retry-bound", "bound", retry("retry-bound"));
    assert_eq!(
        app.execute_session("dispatch", bound),
        Err(ApplicationError::InvalidTransition)
    );
    assert_eq!(
        app.session_audit("session").unwrap()[3].operation,
        "retry_creation"
    );
}

#[test]
fn late_creation_receipt_confirms_identity_without_reactivating_interrupted_attempt() {
    let file = FileDb::new();
    let mut app = file.app();
    prepare(&mut app, &file, "session");
    execute_session(&mut app, "begin", "session", SessionCommand::BeginCreation);
    execute_session(
        &mut app,
        "interrupt",
        "session",
        SessionCommand::MarkInterrupted {
            attempt: "create-attempt".into(),
            reason: "restart".into(),
        },
    );
    execute_session(
        &mut app,
        "confirm",
        "session",
        SessionCommand::ConfirmCreated(receipt(&file, "session")),
    );
    assert_eq!(
        app.session("session").unwrap().current_attempt().state,
        SessionAttemptState::Reconcile
    );
    assert!(app.session_registration("session").is_ok());
}

#[test]
fn observations_are_audited_without_fabricated_run_or_session_transition() {
    let file = FileDb::new();
    let mut app = file.app();
    active(&mut app, &file, "session");
    execute_session(
        &mut app,
        "observation",
        "session",
        SessionCommand::Observe {
            attempt: "create-attempt".into(),
            category: "stderr.bytes".into(),
            detail: "selected diagnostic without native secrets".into(),
        },
    );
    assert_eq!(
        app.session("session").unwrap().current_attempt().state,
        SessionAttemptState::Active
    );
    assert_eq!(
        app.session_audit("session")
            .unwrap()
            .last()
            .unwrap()
            .operation,
        "observation"
    );
    let connection = Connection::open(&file.0).unwrap();
    let saved: String = connection
        .query_row(
            "SELECT request FROM session_commands WHERE id='observation'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(saved.contains("selected diagnostic without native secrets"));
    let wrong = request(
        &app,
        "wrong-attempt",
        "session",
        SessionCommand::Observe {
            attempt: "absent".into(),
            category: "output".into(),
            detail: "selected".into(),
        },
    );
    assert_eq!(
        app.execute_session("dispatch", wrong),
        Err(ApplicationError::BindingMismatch)
    );
}

#[test]
fn session_cas_validation_and_missing_proofs_are_failure_atomic() {
    let file = FileDb::new();
    let mut app = file.app();
    prepare(&mut app, &file, "session");
    let stale = request(&app, "stale", "session", SessionCommand::BeginCreation);
    execute_session(
        &mut app,
        "observe",
        "session",
        SessionCommand::Observe {
            attempt: "create-attempt".into(),
            category: "prepared".into(),
            detail: "intent exists".into(),
        },
    );
    assert_eq!(
        app.execute_session("dispatch", stale),
        Err(ApplicationError::VersionConflict)
    );
    for command in [
        SessionCommand::CloseAttempt {
            attempt: "create-attempt".into(),
            evidence: "not started".into(),
        },
        SessionCommand::VerifyResume {
            verification_id: "proof".into(),
            identity: identity(&file, "session"),
            evidence: "checked".into(),
        },
        SessionCommand::BeginResume {
            attempt: "resume".into(),
            verification_id: "none".into(),
            runtime_version: "1".into(),
            run_binding: None,
        },
    ] {
        let before = app.session("session").unwrap();
        let request = request(&app, "invalid", "session", command);
        assert!(app.execute_session("dispatch", request).is_err());
        assert_eq!(app.session("session").unwrap(), before);
    }
    execute_session(&mut app, "begin", "session", SessionCommand::BeginCreation);
    execute_session(
        &mut app,
        "confirm",
        "session",
        SessionCommand::ConfirmCreated(receipt(&file, "session")),
    );
    execute_session(
        &mut app,
        "close",
        "session",
        SessionCommand::CloseAttempt {
            attempt: "create-attempt".into(),
            evidence: "observed exit".into(),
        },
    );
    let missing = request(
        &app,
        "missing-proof",
        "session",
        SessionCommand::BeginResume {
            attempt: "resume".into(),
            verification_id: "missing".into(),
            runtime_version: "1".into(),
            run_binding: None,
        },
    );
    assert_eq!(
        app.execute_session("dispatch", missing),
        Err(ApplicationError::NotFound)
    );
}

#[test]
fn session_snapshots_and_native_registration_uniqueness_are_checked() {
    let file = FileDb::new();
    let mut app = file.app();
    active(&mut app, &file, "session");
    prepare(&mut app, &file, "second");
    execute_session(
        &mut app,
        "begin-second",
        "second",
        SessionCommand::BeginCreation,
    );
    let duplicate = request(
        &app,
        "confirm-second",
        "second",
        SessionCommand::ConfirmCreated(receipt(&file, "second")),
    );
    assert_eq!(
        app.execute_session("dispatch", duplicate),
        Err(ApplicationError::BindingMismatch)
    );
    drop(app);
    let connection = Connection::open(&file.0).unwrap();
    connection.execute("UPDATE session_records SET record=json_set(record,'$.attempts',json('[]')) WHERE id='session'",[]).unwrap();
    drop(connection);
    assert_eq!(
        file.app().session("session"),
        Err(ApplicationError::CorruptStore)
    );
}

#[test]
fn bounded_session_and_outbox_pages_have_stable_keyset_cursors() {
    let file = FileDb::new();
    let mut app = file.app();
    for session in ["a", "b", "c"] {
        prepare(&mut app, &file, session);
    }
    let first = app.session_page(None, 2).unwrap();
    assert_eq!(first.items.len(), 2);
    assert_eq!(first.next_after.as_deref(), Some("b"));
    let second = app.session_page(first.next_after.as_deref(), 2).unwrap();
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.next_after, None);
    assert_eq!(
        app.session_page(None, 0),
        Err(ApplicationError::InvalidInput)
    );
    assert_eq!(
        app.session_page(Some("bad cursor"), 1),
        Err(ApplicationError::InvalidInput)
    );
    let id = dispatch(&mut app);
    started(&mut app);
    let first = app.outbox_page(DeliveryState::Queued, None, 2).unwrap();
    assert_eq!(first.items.len(), 2);
    assert!(first.next_after.is_some());
    let second = app
        .outbox_page(DeliveryState::Queued, first.next_after, 2)
        .unwrap();
    assert_eq!(second.items.len(), 1);
    assert!(second.next_after.is_none());
    assert_eq!(
        app.outbox_page(DeliveryState::Queued, None, 257),
        Err(ApplicationError::InvalidInput)
    );
    assert_eq!(
        app.outbox_page(DeliveryState::Queued, Some(u64::MAX), 1),
        Err(ApplicationError::InvalidInput)
    );
    let claim = app
        .claim_message("dispatch", id, "token".into(), 0, 10)
        .unwrap();
    let ticket = app.begin_delivery("dispatch", &claim, 1).unwrap();
    assert_eq!(ticket.claim(), &claim);
    assert_eq!(ticket.message().run, "run-1");
    assert_eq!(
        app.outbox_page(DeliveryState::Writing, None, 1)
            .unwrap()
            .items
            .len(),
        1
    );
    app.finish_write(&ticket, WriteReceipt::Indeterminate { bytes_confirmed: 1 })
        .unwrap();
    assert_eq!(
        app.outbox_page(DeliveryState::Reconcile, None, 1)
            .unwrap()
            .items[0]
            .id,
        id
    );
}

#[test]
fn runtime_channel_validation_checks_credentials_and_durable_run_without_mutation() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    let before = app.task(&task_id()).unwrap();
    let run = RunId::new("run-1").unwrap();
    let worker = InstanceId::new("worker").unwrap();
    app.validate_runtime_channel("runtime", &task_id(), &run, &worker)
        .unwrap();
    assert_eq!(
        app.validate_runtime_channel("worker", &task_id(), &run, &worker),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(
        app.validate_runtime_channel(
            "runtime-2",
            &task_id(),
            &RunId::new("run-2").unwrap(),
            &worker
        ),
        Err(ApplicationError::BindingMismatch)
    );
    assert_eq!(app.task(&task_id()).unwrap(), before);
}

#[test]
fn run_start_binding_is_unique_across_sessions_and_session_reuse_can_bind_a_new_run() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    let binding = SessionRunBinding {
        task: "task".into(),
        run: "run-1".into(),
        revision: 1,
    };
    let mut planned = intent(&file);
    planned.run_binding = Some(binding.clone());
    execute_session(
        &mut app,
        "prepare-first",
        "first",
        SessionCommand::Prepare(planned.clone()),
    );
    execute_session(
        &mut app,
        "prepare-second",
        "second",
        SessionCommand::Prepare(planned.clone()),
    );
    execute_session(
        &mut app,
        "begin-first",
        "first",
        SessionCommand::BeginCreation,
    );
    let blocked = request(
        &app,
        "begin-second",
        "second",
        SessionCommand::BeginCreation,
    );
    assert_eq!(
        app.execute_session("dispatch", blocked),
        Err(ApplicationError::RunAlreadyBound)
    );
    let blocked = request(
        &app,
        "prepare-third",
        "third",
        SessionCommand::Prepare(planned),
    );
    assert_eq!(
        app.execute_session("dispatch", blocked),
        Err(ApplicationError::RunAlreadyBound)
    );
    execute_session(
        &mut app,
        "confirm-first",
        "first",
        SessionCommand::ConfirmCreated(receipt(&file, "first")),
    );
    execute_session(
        &mut app,
        "interrupted",
        "first",
        SessionCommand::MarkInterrupted {
            attempt: "create-attempt".into(),
            reason: "owner restarted".into(),
        },
    );
    drop(app);
    let mut app = file.app();
    let blocked = request(
        &app,
        "still-blocked",
        "second",
        SessionCommand::BeginCreation,
    );
    assert_eq!(
        app.execute_session("dispatch", blocked),
        Err(ApplicationError::RunAlreadyBound)
    );
    execute_session(
        &mut app,
        "close-first",
        "first",
        SessionCommand::CloseAttempt {
            attempt: "create-attempt".into(),
            evidence: "owned attempt exited and effects reconciled".into(),
        },
    );
    execute_session(
        &mut app,
        "verify-first",
        "first",
        SessionCommand::VerifyResume {
            verification_id: "proof".into(),
            identity: identity(&file, "first"),
            evidence: "exact native state is resumable".into(),
        },
    );
    record(&mut app, "exit", fact(FactKind::Exited(Exit::Interrupted)));
    authorize(&mut app, "grant-2", 1, Target::NewRun);
    execute(
        &mut app,
        "dispatch-2",
        Command::Dispatch {
            run: "run-2".into(),
            authorization: "grant-2".into(),
            retry: Some(("run-1".into(), "approved independent retry".into())),
        },
    );
    let next = SessionRunBinding {
        run: "run-2".into(),
        ..binding
    };
    execute_session(
        &mut app,
        "resume-new-run",
        "first",
        SessionCommand::BeginResume {
            attempt: "resume-1".into(),
            verification_id: "proof".into(),
            runtime_version: "2.0".into(),
            run_binding: Some(next.clone()),
        },
    );
    let session = app.session("first").unwrap();
    assert_eq!(session.current_attempt().run_binding, Some(next));
    assert_eq!(session.native_session_id.as_deref(), Some("native-exact"));
    assert_eq!(
        session.attempts[0].run_binding.as_ref().unwrap().run,
        "run-1"
    );
}

#[test]
fn run_bindings_validate_instance_revision_and_control_before_start() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    for (id, binding) in [
        (
            "missing",
            SessionRunBinding {
                task: "task".into(),
                run: "missing".into(),
                revision: 1,
            },
        ),
        (
            "revision",
            SessionRunBinding {
                task: "task".into(),
                run: "run-1".into(),
                revision: 2,
            },
        ),
    ] {
        let mut intent = intent(&file);
        intent.run_binding = Some(binding);
        let invalid = request(&app, id, id, SessionCommand::Prepare(intent));
        assert_eq!(
            app.execute_session("dispatch", invalid),
            Err(ApplicationError::BindingMismatch)
        );
    }
    let mut initial = intent(&file);
    initial.run_binding = Some(SessionRunBinding {
        task: "task".into(),
        run: "run-1".into(),
        revision: 1,
    });
    let mut wrong_instance = initial.clone();
    wrong_instance.instance = "other".into();
    let invalid = request(
        &app,
        "wrong-instance",
        "wrong-instance",
        SessionCommand::Prepare(wrong_instance),
    );
    assert_eq!(
        app.execute_session("dispatch", invalid),
        Err(ApplicationError::BindingMismatch)
    );
    execute_session(
        &mut app,
        "prepare",
        "session",
        SessionCommand::Prepare(initial),
    );
    execute(
        &mut app,
        "pause",
        Command::Pause {
            reason: "user pause".into(),
        },
    );
    let begin = request(
        &app,
        "blocked-start",
        "session",
        SessionCommand::BeginCreation,
    );
    assert_eq!(
        app.execute_session("dispatch", begin),
        Err(ApplicationError::DeliveryBlocked)
    );
    assert_eq!(
        app.session("session").unwrap().current_attempt().state,
        SessionAttemptState::Planned
    );
}

#[test]
fn verified_closed_owner_can_reconnect_same_run_without_reassigning_first_startup() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    let binding = SessionRunBinding {
        task: "task".into(),
        run: "run-1".into(),
        revision: 1,
    };
    let mut planned = intent(&file);
    planned.run_binding = Some(binding.clone());
    execute_session(
        &mut app,
        "prepare-owned",
        "owned",
        SessionCommand::Prepare(planned.clone()),
    );
    execute_session(
        &mut app,
        "begin-owned",
        "owned",
        SessionCommand::BeginCreation,
    );
    execute_session(
        &mut app,
        "confirm-owned",
        "owned",
        SessionCommand::ConfirmCreated(receipt(&file, "owned")),
    );
    let unsafe_resume = request(
        &app,
        "unsafe",
        "owned",
        SessionCommand::BeginResume {
            attempt: "resume-unsafe".into(),
            verification_id: "missing".into(),
            runtime_version: "1".into(),
            run_binding: Some(binding.clone()),
        },
    );
    assert!(app.execute_session("dispatch", unsafe_resume).is_err());
    execute_session(
        &mut app,
        "closed-owned",
        "owned",
        SessionCommand::CloseAttempt {
            attempt: "create-attempt".into(),
            evidence: "User verified old process stopped and side effects checked".into(),
        },
    );
    execute_session(
        &mut app,
        "verified-owned",
        "owned",
        SessionCommand::VerifyResume {
            verification_id: "same-run-proof".into(),
            identity: identity(&file, "owned"),
            evidence: "Exact owned native identity".into(),
        },
    );
    let resume = request(
        &app,
        "resume-owned",
        "owned",
        SessionCommand::BeginResume {
            attempt: "resume-same-run".into(),
            verification_id: "same-run-proof".into(),
            runtime_version: "2".into(),
            run_binding: Some(binding.clone()),
        },
    );
    assert!(
        !app.execute_session("dispatch", resume.clone())
            .unwrap()
            .replayed
    );
    assert!(app.execute_session("dispatch", resume).unwrap().replayed);
    let saved = app.session("owned").unwrap();
    assert_eq!(saved.current_attempt().run_binding, Some(binding));
    assert_eq!(saved.attempts[0].state, SessionAttemptState::Closed);
    assert_eq!(saved.attempts.len(), 2);
    let competing = request(
        &app,
        "competing",
        "another",
        SessionCommand::Prepare(planned),
    );
    assert_eq!(
        app.execute_session("dispatch", competing),
        Err(ApplicationError::RunAlreadyBound)
    );
    drop(app);
    let app = file.app();
    assert_eq!(app.session("owned").unwrap(), saved);
    let connection = Connection::open(&file.0).unwrap();
    let first: (String, String) = connection.query_row("SELECT session_id,attempt_id FROM session_run_bindings WHERE task_id='task' AND run_id='run-1'", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(first, ("owned".into(), "create-attempt".into()));
}

#[test]
fn busy_write_receipt_retains_ticket_for_persistence_retry_without_resending() {
    let file = FileDb::new();
    let mut app = file.app();
    let id = dispatch(&mut app);
    let claim = app
        .claim_message("dispatch", id, "ticket".into(), 0, 10)
        .unwrap();
    let ticket = app.begin_delivery("dispatch", &claim, 1).unwrap();
    let lock = Connection::open(&file.0).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE;").unwrap();
    assert_eq!(
        app.finish_write(&ticket, WriteReceipt::Written { bytes: 24 }),
        Err(ApplicationError::Busy)
    );
    lock.execute_batch("ROLLBACK;").unwrap();
    assert_eq!(app.outbox(id).unwrap().state, DeliveryState::Writing);
    assert_eq!(
        app.finish_write(&ticket, WriteReceipt::Written { bytes: 24 })
            .unwrap()
            .state,
        DeliveryState::Written
    );
    assert_eq!(
        app.finish_write(&ticket, WriteReceipt::Written { bytes: 24 })
            .unwrap()
            .state,
        DeliveryState::Written
    );
    assert_eq!(
        app.finish_write(&ticket, WriteReceipt::Indeterminate { bytes_confirmed: 4 }),
        Err(ApplicationError::IdempotencyConflict)
    );
    app.acknowledge_native("runtime", &claim).unwrap();
    assert_eq!(
        app.finish_write(&ticket, WriteReceipt::Written { bytes: 24 })
            .unwrap()
            .state,
        DeliveryState::Confirmed
    );
    assert_eq!(app.attempts(id).unwrap().len(), 1);
}

#[test]
fn invalid_session_inputs_and_stale_resume_proofs_do_not_change_records() {
    let file = FileDb::new();
    let mut app = file.app();
    for (name, mut invalid) in ["project", "path", "version", "attempt", "binding"]
        .into_iter()
        .map(|name| (name, intent(&file)))
    {
        match name {
            "project" => invalid.project = "other".into(),
            "path" => invalid.private_state_dir = "relative".into(),
            "version" => invalid.runtime_version = "\n".into(),
            "attempt" => invalid.creation_attempt = "".into(),
            "binding" => {
                invalid.run_binding = Some(SessionRunBinding {
                    task: "task".into(),
                    run: "run".into(),
                    revision: 0,
                })
            }
            _ => unreachable!(),
        }
        let request = request(&app, name, name, SessionCommand::Prepare(invalid));
        assert_eq!(
            app.execute_session("dispatch", request),
            Err(if name == "project" {
                ApplicationError::ProjectMismatch
            } else {
                ApplicationError::InvalidInput
            })
        );
    }
    active(&mut app, &file, "session");
    let mut invalid = request(
        &app,
        "invalid-version",
        "session",
        SessionCommand::MarkInterrupted {
            attempt: "create-attempt".into(),
            reason: "restart".into(),
        },
    );
    invalid.expected_version = Some(3);
    assert_eq!(
        app.execute_session("dispatch", invalid),
        Err(ApplicationError::InvalidInput)
    );
    execute_session(
        &mut app,
        "verify",
        "session",
        SessionCommand::VerifyResume {
            verification_id: "proof".into(),
            identity: identity(&file, "session"),
            evidence: "exact identity".into(),
        },
    );
    let duplicate = request(
        &app,
        "duplicate-proof",
        "session",
        SessionCommand::VerifyResume {
            verification_id: "proof".into(),
            identity: identity(&file, "session"),
            evidence: "different report".into(),
        },
    );
    assert_eq!(
        app.execute_session("dispatch", duplicate),
        Err(ApplicationError::IdempotencyConflict)
    );
    execute_session(
        &mut app,
        "close",
        "session",
        SessionCommand::CloseAttempt {
            attempt: "create-attempt".into(),
            evidence: "observed stopped".into(),
        },
    );
    execute_session(
        &mut app,
        "resume",
        "session",
        SessionCommand::BeginResume {
            attempt: "next".into(),
            verification_id: "proof".into(),
            runtime_version: "2".into(),
            run_binding: None,
        },
    );
    execute_session(
        &mut app,
        "close-next",
        "session",
        SessionCommand::CloseAttempt {
            attempt: "next".into(),
            evidence: "failed startup observed closed".into(),
        },
    );
    let reused = request(
        &app,
        "reuse-proof",
        "session",
        SessionCommand::BeginResume {
            attempt: "third".into(),
            verification_id: "proof".into(),
            runtime_version: "2".into(),
            run_binding: None,
        },
    );
    assert_eq!(
        app.execute_session("dispatch", reused),
        Err(ApplicationError::InvalidTransition)
    );
    let duplicate_attempt = request(
        &app,
        "duplicate-attempt",
        "session",
        SessionCommand::BeginResume {
            attempt: "next".into(),
            verification_id: "proof".into(),
            runtime_version: "2".into(),
            run_binding: None,
        },
    );
    assert_eq!(
        app.execute_session("dispatch", duplicate_attempt),
        Err(ApplicationError::IdempotencyConflict)
    );
    let before = app.session("session").unwrap();
    let blank = request(
        &app,
        "blank",
        "session",
        SessionCommand::Observe {
            attempt: "next".into(),
            category: "".into(),
            detail: "".into(),
        },
    );
    assert_eq!(
        app.execute_session("dispatch", blank),
        Err(ApplicationError::InvalidInput)
    );
    assert_eq!(app.session("session").unwrap(), before);
}

#[test]
fn session_diagnostics_hide_private_paths_native_ids_and_observation_text() {
    let file = FileDb::new();
    let mut app = file.app();
    active(&mut app, &file, "session");
    let record = app.session("session").unwrap();
    let command = SessionCommand::Observe {
        attempt: "create-attempt".into(),
        category: "diagnostic".into(),
        detail: "secret-observation-text".into(),
    };
    let request = request(&app, "observation", "session", command.clone());
    let result = app.execute_session("dispatch", request.clone()).unwrap();
    let verification = ResumeVerification {
        id: "proof".into(),
        after_attempt: "create-attempt".into(),
        identity: identity(&file, "session"),
        evidence: "secret-observation-text".into(),
        used_by: None,
    };
    let operation = PolicyOperation::Session {
        session: Some(&record),
        session_id: "session",
        command: &command,
    };
    let debug = format!(
        "{record:?} {:?} {:?} {:?} {:?} {verification:?} {command:?} {request:?} {result:?} {operation:?}",
        record.intent,
        record.current_attempt(),
        identity(&file, "session"),
        receipt(&file, "session")
    );
    assert!(!debug.contains("native-exact"));
    assert!(!debug.contains("secret-observation-text"));
    assert!(!debug.contains(file.0.to_str().unwrap()));
    for error in [
        ApplicationError::BackupExists,
        ApplicationError::BackupFailed,
        ApplicationError::SessionNotConfirmed,
        ApplicationError::SessionNeedsReconciliation,
        ApplicationError::RunAlreadyBound,
    ] {
        assert!(!error.to_string().is_empty());
    }
}

#[test]
fn session_record_validation_rejects_broken_identity_attempt_and_index_invariants() {
    for sql in [
        "UPDATE session_records SET version=version+1",
        "UPDATE session_records SET record=json_set(record,'$.intent.private_state_dir','relative')",
        "UPDATE session_records SET record=json_set(record,'$.native_session_id',NULL)",
        "UPDATE session_records SET record=json_set(record,'$.attempts[0].state','Planned')",
        "UPDATE session_records SET record=json_set(record,'$.attempts[0].closure_evidence','unexpected closure')",
        "UPDATE session_records SET native_key='incorrect-index'",
        "UPDATE session_records SET record='malformed-json'",
    ] {
        let file = FileDb::new();
        let mut app = file.app();
        active(&mut app, &file, "session");
        drop(app);
        let connection = Connection::open(&file.0).unwrap();
        connection.execute(sql, []).unwrap();
        drop(connection);
        assert_eq!(
            file.app().session("session"),
            Err(ApplicationError::CorruptStore)
        );
    }
}
