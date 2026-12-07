mod support;

use prismlab_application::*;
use prismlab_domain::ProjectId;
use rusqlite::Connection;
use support::*;

#[derive(Debug)]
struct ReceiverPolicy;
impl Policy for ReceiverPolicy {
    fn authenticate(&self, credential: &str) -> Result<Principal, PolicyDenied> {
        if credential.starts_with("receiver") {
            Ok(Principal {
                project: if credential == "receiver-other-project" {
                    "other"
                } else {
                    "project"
                }
                .into(),
                subject: credential.into(),
                role: Role::SessionRuntime {
                    session: if credential == "receiver-other-session" {
                        "other-session"
                    } else {
                        "receiver"
                    }
                    .into(),
                    attempt: match credential {
                        "receiver-resumed" => "resume-attempt",
                        "receiver-other-attempt" => "other-attempt",
                        _ => "create-attempt",
                    }
                    .into(),
                    instance: if credential == "receiver-other-instance" {
                        "intruder"
                    } else {
                        "coordinator"
                    }
                    .into(),
                },
            })
        } else {
            TestPolicy::default().authenticate(credential)
        }
    }
    fn authorize(&self, _: &Principal, _: PolicyOperation<'_>) -> Result<(), PolicyDenied> {
        Ok(())
    }
}

fn source() -> (FileDb, Application<ReceiverPolicy>, u64) {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    started(&mut app);
    let message = record(
        &mut app,
        "worker-observation",
        fact(FactKind::Observation {
            category: "progress".into(),
            detail: "retained worker result".into(),
        }),
    )
    .outbox_ids[0];
    drop(app);
    let app = Application::new(file.open(), ReceiverPolicy);
    (file, app, message)
}

fn session_command(
    app: &mut Application<ReceiverPolicy>,
    id: &str,
    session: &str,
    command: SessionCommand,
) {
    let decision = matches!(
        command,
        SessionCommand::Prepare(_)
            | SessionCommand::BeginCreation
            | SessionCommand::BeginResume { .. }
    );
    let version = decision.then(|| app.session(session).map_or(0, |record| record.version));
    app.execute_session(
        "dispatch",
        SessionCommandRequest {
            id: id.into(),
            session_id: session.into(),
            expected_version: version,
            command,
        },
    )
    .unwrap();
}

fn prepare_receiver(app: &mut Application<ReceiverPolicy>, file: &FileDb, confirmed: bool) {
    session_command(
        app,
        "prepare-receiver",
        "receiver",
        SessionCommand::Prepare(SessionIntent {
            project: "project".into(),
            instance: "coordinator".into(),
            runtime: "synthetic".into(),
            runtime_version: "1.0-test".into(),
            private_state_dir: file.0.with_extension("receiver-native"),
            creation_attempt: "create-attempt".into(),
            run_binding: None,
        }),
    );
    session_command(
        app,
        "begin-receiver",
        "receiver",
        SessionCommand::BeginCreation,
    );
    if confirmed {
        confirm_receiver(app, file, "create-attempt", false);
    }
}

fn receiver_identity(file: &FileDb) -> SessionIdentity {
    SessionIdentity {
        project: "project".into(),
        session: "receiver".into(),
        instance: "coordinator".into(),
        runtime: "synthetic".into(),
        private_state_dir: file.0.with_extension("receiver-native"),
        native_session_id: "native-receiver".into(),
    }
}

fn confirm_receiver(
    app: &mut Application<ReceiverPolicy>,
    file: &FileDb,
    attempt: &str,
    resumed: bool,
) {
    let receipt = SessionReceipt {
        identity: receiver_identity(file),
        attempt: attempt.into(),
        runtime_version: "1.0-test".into(),
    };
    session_command(
        app,
        &format!("confirm-{attempt}"),
        "receiver",
        if resumed {
            SessionCommand::ConfirmResumed(receipt)
        } else {
            SessionCommand::ConfirmCreated(receipt)
        },
    );
}

fn target() -> FeedbackTarget {
    FeedbackTarget {
        session: "receiver".into(),
        attempt: "create-attempt".into(),
        turn: "coordinator-next-turn".into(),
    }
}

fn claim(app: &mut Application<ReceiverPolicy>, message: u64) -> DeliveryClaim {
    app.claim_message("dispatch", message, format!("claim-{message}"), 10, 100)
        .unwrap()
}

#[test]
fn worker_runtime_cannot_impersonate_the_receiving_conversation() {
    let (file, mut app, message) = source();
    prepare_receiver(&mut app, &file, true);
    let claim = claim(&mut app, message);
    assert_eq!(
        app.route_feedback("runtime", &claim, &target()),
        Err(ApplicationError::Forbidden)
    );
    app.route_feedback("dispatch", &claim, &target()).unwrap();
    let ticket = app.begin_delivery("dispatch", &claim, 11).unwrap();
    for credential in [
        "runtime",
        "coordinator-runtime",
        "coordinator",
        "user",
        "dispatch",
    ] {
        assert_eq!(
            app.acknowledge_feedback(credential, &claim, &target().turn),
            Err(ApplicationError::Forbidden)
        );
    }
    assert_eq!(
        app.acknowledge_native("receiver", &claim),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(app.outbox(message).unwrap().state, DeliveryState::Writing);
    app.finish_write(&ticket, WriteReceipt::Written { bytes: 16 })
        .unwrap();
    app.acknowledge_feedback("receiver", &claim, &target().turn)
        .unwrap();
    assert_eq!(app.outbox(message).unwrap().state, DeliveryState::Confirmed);
    assert_eq!(app.outbox(message).unwrap().message.run, "run-1");
    assert!(
        app.session("receiver")
            .unwrap()
            .current_attempt()
            .run_binding
            .is_none()
    );
}

#[test]
fn acknowledgement_needs_confirmed_receiver_exact_route_and_write_fence() {
    let (file, mut app, message) = source();
    prepare_receiver(&mut app, &file, false);
    let claim = claim(&mut app, message);
    app.route_feedback("dispatch", &claim, &target()).unwrap();
    app.route_feedback("dispatch", &claim, &target()).unwrap();
    let mut changed = target();
    changed.turn = "another-turn".into();
    assert_eq!(
        app.route_feedback("dispatch", &claim, &changed),
        Err(ApplicationError::IdempotencyConflict)
    );
    app.begin_delivery("dispatch", &claim, 11).unwrap();
    assert_eq!(
        app.acknowledge_feedback("receiver", &claim, &target().turn),
        Err(ApplicationError::BindingMismatch)
    );
    confirm_receiver(&mut app, &file, "create-attempt", false);
    for credential in ["receiver-other-attempt", "receiver-other-instance"] {
        assert_eq!(
            app.acknowledge_feedback(credential, &claim, &target().turn),
            Err(ApplicationError::BindingMismatch)
        );
    }
    assert_eq!(
        app.acknowledge_feedback("receiver-other-project", &claim, &target().turn),
        Err(ApplicationError::ProjectMismatch)
    );
    assert_eq!(
        app.acknowledge_feedback("receiver", &claim, "another-turn"),
        Err(ApplicationError::BindingMismatch)
    );
    assert_eq!(app.outbox(message).unwrap().state, DeliveryState::Writing);
    app.acknowledge_feedback("receiver", &claim, &target().turn)
        .unwrap();
    app.acknowledge_feedback("receiver", &claim, &target().turn)
        .unwrap();
    assert_eq!(app.outbox(message).unwrap().state, DeliveryState::Confirmed);
}

#[test]
fn native_acceptance_can_precede_pipe_receipt_without_weakening_either_fact() {
    for native_first in [true, false] {
        let (file, mut app, message) = source();
        prepare_receiver(&mut app, &file, true);
        let claim = claim(&mut app, message);
        app.route_feedback("dispatch", &claim, &target()).unwrap();
        assert_eq!(
            app.acknowledge_feedback("receiver", &claim, &target().turn),
            Err(ApplicationError::InvalidTransition)
        );
        let ticket = app.begin_delivery("dispatch", &claim, 11).unwrap();
        if native_first {
            app.acknowledge_feedback("receiver", &claim, &target().turn)
                .unwrap();
        }
        app.finish_write(&ticket, WriteReceipt::Indeterminate { bytes_confirmed: 3 })
            .unwrap();
        app.acknowledge_feedback("receiver", &claim, &target().turn)
            .unwrap();
        app.finish_write(&ticket, WriteReceipt::Indeterminate { bytes_confirmed: 3 })
            .unwrap();
        assert_eq!(app.outbox(message).unwrap().state, DeliveryState::Confirmed);
        assert_eq!(
            app.attempts(message).unwrap()[0].receipt,
            Some(WriteReceipt::Indeterminate { bytes_confirmed: 3 })
        );
        drop(app);
        let mut app = Application::new(file.open(), ReceiverPolicy);
        app.acknowledge_feedback("receiver", &claim, &target().turn)
            .unwrap();
        assert_eq!(app.outbox(message).unwrap().state, DeliveryState::Confirmed);
    }
}

#[test]
fn an_unconfirmed_resume_does_not_inherit_the_previous_attempts_confirmation() {
    let (file, mut app, message) = source();
    prepare_receiver(&mut app, &file, true);
    session_command(
        &mut app,
        "close-creation",
        "receiver",
        SessionCommand::CloseAttempt {
            attempt: "create-attempt".into(),
            evidence: "owned process exited".into(),
        },
    );
    session_command(
        &mut app,
        "verify-resume",
        "receiver",
        SessionCommand::VerifyResume {
            verification_id: "verification".into(),
            identity: receiver_identity(&file),
            evidence: "exact Lab-owned state checked".into(),
        },
    );
    session_command(
        &mut app,
        "begin-resume",
        "receiver",
        SessionCommand::BeginResume {
            attempt: "resume-attempt".into(),
            verification_id: "verification".into(),
            runtime_version: "1.0-test".into(),
            run_binding: None,
        },
    );
    let claim = claim(&mut app, message);
    let mut route = target();
    route.attempt = "resume-attempt".into();
    assert_eq!(
        app.route_feedback("dispatch", &claim, &target()),
        Err(ApplicationError::BindingMismatch)
    );
    app.route_feedback("dispatch", &claim, &route).unwrap();
    app.begin_delivery("dispatch", &claim, 11).unwrap();
    assert_eq!(
        app.acknowledge_feedback("receiver-resumed", &claim, &route.turn),
        Err(ApplicationError::BindingMismatch)
    );
    confirm_receiver(&mut app, &file, "resume-attempt", true);
    assert_eq!(
        app.acknowledge_feedback("receiver", &claim, &route.turn),
        Err(ApplicationError::BindingMismatch)
    );
    app.acknowledge_feedback("receiver-resumed", &claim, &route.turn)
        .unwrap();
}

#[test]
fn non_feedback_messages_cannot_use_conversation_receipts() {
    let file = FileDb::new();
    let mut source = file.app();
    let message = dispatch(&mut source);
    drop(source);
    let mut app = Application::new(file.open(), ReceiverPolicy);
    prepare_receiver(&mut app, &file, true);
    let claim = claim(&mut app, message);
    assert_eq!(
        app.route_feedback("dispatch", &claim, &target()),
        Err(ApplicationError::InvalidTransition)
    );
    app.begin_delivery("dispatch", &claim, 11).unwrap();
    assert_eq!(
        app.acknowledge_feedback("receiver", &claim, &target().turn),
        Err(ApplicationError::BindingMismatch)
    );
    app.acknowledge_native("runtime", &claim).unwrap();
    assert_eq!(app.outbox(message).unwrap().state, DeliveryState::Confirmed);
}

#[test]
fn released_v2_migration_keeps_tasks_sessions_and_a_restorable_v2_backup() {
    let (source_file, mut source, message) = source();
    prepare_receiver(&mut source, &source_file, true);
    let task = source.task(&task_id()).unwrap();
    let audit = source.audit(&task_id()).unwrap();
    let session = source.session("receiver").unwrap();
    drop(source);
    let v2 = FileDb::new();
    let released = Connection::open(&v2.0).unwrap();
    released
        .execute_batch(include_str!("fixtures/schema_v1.sql"))
        .unwrap();
    // Released v2 tables, separate from the new migration implementation.
    released.execute_batch("
      CREATE TABLE session_records(id TEXT PRIMARY KEY,version INTEGER NOT NULL CHECK(version>0),record TEXT NOT NULL,native_key TEXT UNIQUE);
      CREATE TABLE session_commands(id TEXT PRIMARY KEY,session_id TEXT NOT NULL REFERENCES session_records(id),request TEXT NOT NULL,result TEXT NOT NULL);
      CREATE TABLE session_run_bindings(task_id TEXT NOT NULL REFERENCES tasks(id),run_id TEXT NOT NULL,session_id TEXT NOT NULL REFERENCES session_records(id),attempt_id TEXT NOT NULL,revision INTEGER NOT NULL CHECK(revision>0),PRIMARY KEY(task_id,run_id),UNIQUE(session_id,attempt_id));
      CREATE TABLE session_audit(seq INTEGER PRIMARY KEY AUTOINCREMENT,command_id TEXT NOT NULL UNIQUE REFERENCES session_commands(id),session_id TEXT NOT NULL REFERENCES session_records(id),operation TEXT NOT NULL,subject TEXT NOT NULL,version INTEGER NOT NULL);
      CREATE TABLE schema_migrations(version INTEGER PRIMARY KEY,from_version INTEGER NOT NULL,backup_path TEXT);
      INSERT INTO schema_migrations VALUES(2,0,NULL);
      PRAGMA user_version=2;
    ").unwrap();
    released
        .execute(
            "ATTACH DATABASE ?1 AS source",
            [source_file.0.to_str().unwrap()],
        )
        .unwrap();
    for table in [
        "project",
        "tasks",
        "task_steps",
        "commands",
        "audit",
        "inbox",
        "outbox",
        "delivery_attempts",
        "session_records",
        "session_commands",
        "session_run_bindings",
        "session_audit",
    ] {
        let columns = if table == "outbox" {
            "id,command_id,task_id,message,state,attempt"
        } else {
            "*"
        };
        released
            .execute(
                &format!("INSERT INTO main.{table} SELECT {columns} FROM source.{table}"),
                [],
            )
            .unwrap();
    }
    released.execute("DETACH DATABASE source", []).unwrap();
    drop(released);
    let database = Database::open(&v2.0, ProjectId::new("project").unwrap()).unwrap();
    let backup = database.migration_backup_path().unwrap().to_path_buf();
    let original = Connection::open(&backup).unwrap();
    assert_eq!(
        original
            .pragma_query_value::<i64, _>(None, "user_version", |row| row.get(0))
            .unwrap(),
        2
    );
    assert_eq!(
        original
            .query_row::<i64, _, _>("SELECT count(*) FROM session_records", [], |row| row.get(0))
            .unwrap(),
        1
    );
    drop(original);
    let app = Application::new(database, ReceiverPolicy);
    assert_eq!(app.task(&task_id()).unwrap(), task);
    assert_eq!(app.audit(&task_id()).unwrap(), audit);
    assert_eq!(app.session("receiver").unwrap(), session);
    assert_eq!(app.outbox(message).unwrap().state, DeliveryState::Queued);
    drop(app);
    let latest = Connection::open(&v2.0).unwrap();
    assert_eq!(
        latest
            .pragma_query_value::<i64, _>(None, "user_version", |row| row.get(0))
            .unwrap(),
        12
    );
    assert_eq!(
        latest
            .query_row::<i64, _, _>("SELECT count(*) FROM feedback_routes", [], |row| row.get(0))
            .unwrap(),
        0
    );
    drop(latest);
    std::fs::remove_file(backup).unwrap();
}
