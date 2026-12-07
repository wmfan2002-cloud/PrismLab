mod support;
use prismlab_application::*;
use prismlab_domain::{ProjectId, TaskError, TaskId, TextField};
use rusqlite::{Connection, params};
use support::*;

#[test]
fn database_is_file_backed_and_project_binding_is_not_replaceable() {
    let file = FileDb::new();
    let database = file.open();
    assert_eq!(database.project().as_str(), "project");
    drop(database);
    assert_eq!(
        Database::open(&file.0, ProjectId::new("different").unwrap()).unwrap_err(),
        ApplicationError::ProjectMismatch
    );
    assert!(file.0.exists());
    assert_eq!(file.open().project().as_str(), "project");
    assert_eq!(
        Database::open(
            std::path::Path::new("relative.sqlite"),
            ProjectId::new("project").unwrap()
        )
        .unwrap_err(),
        ApplicationError::InvalidInput
    );
    let missing = file.0.join("missing").join("db.sqlite");
    let error = Database::open(&missing, ProjectId::new("project").unwrap()).unwrap_err();
    assert_eq!(error, ApplicationError::Storage);
    assert!(!format!("{error:?} {error}").contains("missing"));
}

#[test]
fn unversioned_nonempty_foreign_old_and_future_schemas_are_never_replaced() {
    for sql in [
        "CREATE TABLE legacy(value TEXT);INSERT INTO legacy VALUES('keep');",
        "PRAGMA application_id=1;PRAGMA user_version=1;CREATE TABLE legacy(value TEXT);INSERT INTO legacy VALUES('keep');",
        "PRAGMA application_id=1347570754;PRAGMA user_version=13;CREATE TABLE legacy(value TEXT);INSERT INTO legacy VALUES('keep');",
        "PRAGMA application_id=1347570754;PRAGMA user_version=-1;CREATE TABLE legacy(value TEXT);INSERT INTO legacy VALUES('keep');",
    ] {
        let file = FileDb::new();
        let connection = Connection::open(&file.0).unwrap();
        connection.execute_batch(sql).unwrap();
        drop(connection);
        assert_eq!(
            Database::open(&file.0, ProjectId::new("project").unwrap()).unwrap_err(),
            ApplicationError::UnsupportedSchema
        );
        let connection = Connection::open(&file.0).unwrap();
        let saved: String = connection
            .query_row("SELECT value FROM legacy", [], |r| r.get(0))
            .unwrap();
        assert_eq!(saved, "keep");
    }
}

#[test]
fn schema_metadata_without_required_project_record_is_corruption() {
    let file = FileDb::new();
    drop(file.open());
    let connection = Connection::open(&file.0).unwrap();
    connection.execute("DELETE FROM project", []).unwrap();
    drop(connection);
    assert_eq!(
        Database::open(&file.0, ProjectId::new("project").unwrap()).unwrap_err(),
        ApplicationError::CorruptStore
    );
    assert!(file.0.exists());
}

#[test]
fn unknown_operation_formats_invalid_journal_and_projection_mismatch_fail_closed() {
    for (sql, expected) in [
        (
            "UPDATE task_steps SET format=2",
            ApplicationError::UnsupportedSchema,
        ),
        (
            "UPDATE task_steps SET operation='not-json'",
            ApplicationError::CorruptStore,
        ),
        (
            "UPDATE task_steps SET seq=2",
            ApplicationError::CorruptStore,
        ),
        ("DELETE FROM task_steps", ApplicationError::CorruptStore),
        ("UPDATE tasks SET steps=2", ApplicationError::CorruptStore),
        (
            "UPDATE tasks SET projection='{}'",
            ApplicationError::CorruptStore,
        ),
        (
            "UPDATE task_steps SET principal=json_set(principal,'$.project','other')",
            ApplicationError::CorruptStore,
        ),
        (
            "UPDATE task_steps SET operation=json_set(operation,'$.Create.requirements.goal','')",
            ApplicationError::CorruptStore,
        ),
    ] {
        let file = FileDb::new();
        let mut app = file.app();
        create(&mut app);
        drop(app);
        let connection = Connection::open(&file.0).unwrap();
        connection.execute(sql, []).unwrap();
        drop(connection);
        let app = file.app();
        assert_eq!(app.task(&task_id()), Err(expected));
        assert!(file.0.exists());
    }
}

#[test]
fn domain_invalid_replay_and_spoofed_creation_role_are_rejected() {
    let file = FileDb::new();
    let mut app = file.app();
    create(&mut app);
    execute(
        &mut app,
        "pause",
        Command::Pause {
            reason: "hold".into(),
        },
    );
    drop(app);
    let connection = Connection::open(&file.0).unwrap();
    connection
        .execute(
            "UPDATE task_steps SET operation=?1 WHERE seq=2",
            [serde_json::to_string(&Command::Resume).unwrap()],
        )
        .unwrap();
    drop(connection);
    assert_eq!(
        file.app().task(&task_id()),
        Err(ApplicationError::CorruptStore)
    );
    let file = FileDb::new();
    let mut app = file.app();
    create(&mut app);
    drop(app);
    let connection = Connection::open(&file.0).unwrap();
    let principal = Principal {
        project: "project".into(),
        subject: "worker".into(),
        role: Role::Instance {
            instance: "coordinator".into(),
        },
    };
    connection
        .execute(
            "UPDATE task_steps SET principal=?1",
            [serde_json::to_string(&principal).unwrap()],
        )
        .unwrap();
    drop(connection);
    assert_eq!(
        file.app().task(&task_id()),
        Err(ApplicationError::CorruptStore)
    );
}

#[test]
fn audit_failure_rolls_back_task_operation_command_and_outbox_together() {
    let file = FileDb::new();
    let mut app = file.app();
    create(&mut app);
    authorize(&mut app, "grant-1", 1, Target::NewRun);
    let connection = Connection::open(&file.0).unwrap();
    connection.execute_batch("CREATE TRIGGER fail_audit BEFORE INSERT ON audit BEGIN SELECT RAISE(ABORT,'secret SQL path /sensitive'); END;").unwrap();
    let before = app.task(&task_id()).unwrap();
    let request = request(
        "dispatch",
        before.version,
        Command::Dispatch {
            run: "run-1".into(),
            authorization: "grant-1".into(),
            retry: None,
        },
    );
    let error = app.execute("user", request.clone()).unwrap_err();
    assert_eq!(error, ApplicationError::Storage);
    assert!(!format!("{error:?} {error}").contains("secret"));
    assert_eq!(app.task(&task_id()).unwrap(), before);
    assert_eq!(app.audit(&task_id()).unwrap().len(), 2);
    for table in ["commands", "outbox"] {
        let count: i64 = connection
            .query_row(
                if table == "commands" {
                    "SELECT count(*) FROM commands WHERE id='dispatch'"
                } else {
                    "SELECT count(*) FROM outbox"
                },
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }
    connection
        .execute_batch("DROP TRIGGER fail_audit;")
        .unwrap();
    assert_eq!(app.execute("user", request).unwrap().outbox_ids.len(), 1);
}

#[test]
fn claim_failure_rolls_back_the_attempt_and_competing_claims_are_exclusive() {
    let file = FileDb::new();
    let mut app = file.app();
    let id = dispatch(&mut app);
    let connection = Connection::open(&file.0).unwrap();
    connection.execute_batch("CREATE TRIGGER fail_claim BEFORE UPDATE ON outbox BEGIN SELECT RAISE(ABORT,'fail'); END;").unwrap();
    assert_eq!(
        app.claim_message("dispatch", id, "token".into(), 0, 10),
        Err(ApplicationError::Storage)
    );
    assert!(app.attempts(id).unwrap().is_empty());
    assert_eq!(app.outbox(id).unwrap().state, DeliveryState::Queued);
    connection
        .execute_batch("DROP TRIGGER fail_claim;")
        .unwrap();
    app.claim_message("dispatch", id, "token".into(), 0, 10)
        .unwrap();
    assert_eq!(
        file.app()
            .claim_message("dispatch", id, "competitor".into(), 0, 10),
        Err(ApplicationError::InvalidTransition)
    );
}

#[test]
fn busy_database_returns_stable_error_and_preserves_command_for_retry() {
    let file = FileDb::new();
    let mut app = file.app();
    create(&mut app);
    let connection = Connection::open(&file.0).unwrap();
    connection.execute_batch("BEGIN IMMEDIATE;").unwrap();
    let request = request(
        "pause",
        1,
        Command::Pause {
            reason: "hold".into(),
        },
    );
    assert_eq!(
        app.execute("user", request.clone()),
        Err(ApplicationError::Busy)
    );
    connection.execute_batch("ROLLBACK;").unwrap();
    app.execute("user", request).unwrap();
}

#[test]
fn malformed_command_inputs_and_cross_task_reconciliation_have_no_effect() {
    let file = FileDb::new();
    let mut app = file.app();
    assert_eq!(
        app.execute("user", request("", 0, create_command())),
        Err(ApplicationError::InvalidInput)
    );
    assert_eq!(
        app.execute("user", request("bad-version", 1, create_command())),
        Err(ApplicationError::VersionConflict)
    );
    let mut invalid = request("no-version", 0, create_command());
    invalid.expected_version = None;
    assert_eq!(
        app.execute("user", invalid),
        Err(ApplicationError::InvalidInput)
    );
    let mut invalid_requirements = requirements("");
    invalid_requirements.deliverables.clear();
    assert_eq!(
        app.execute(
            "user",
            request(
                "invalid",
                0,
                Command::Create {
                    coordinator: None,
                    requirements: invalid_requirements
                }
            )
        ),
        Err(ApplicationError::Domain(TaskError::BlankText(
            TextField::Goal
        )))
    );
    let id = dispatch(&mut app);
    assert!(id > 0);
    assert_eq!(app.inbox("absent"), Err(ApplicationError::NotFound));
    let duplicate = request("new-create-id", 0, create_command());
    assert_eq!(
        app.execute("user", duplicate),
        Err(ApplicationError::VersionConflict)
    );
    record(
        &mut app,
        "early",
        fact(FactKind::Submitted(submission("early"))),
    );
    let other = TaskId::new("other").unwrap();
    app.execute(
        "user",
        CommandRequest {
            id: "create-other".into(),
            task_id: other.clone(),
            expected_version: Some(0),
            command: create_command(),
        },
    )
    .unwrap();
    assert_eq!(
        app.execute(
            "user",
            CommandRequest {
                id: "cross-task".into(),
                task_id: other,
                expected_version: Some(1),
                command: Command::ReconcileFact {
                    inbox_id: "early".into()
                }
            }
        ),
        Err(ApplicationError::BindingMismatch)
    );
}

#[test]
fn diagnostics_redact_user_text_native_contents_tokens_and_paths() {
    let file = FileDb::new();
    let mut app = file.app();
    let id = dispatch(&mut app);
    let secret = "sensitive-NATIVE-CONTENT";
    let fact = fact(FactKind::Observation {
        category: secret.into(),
        detail: secret.into(),
    });
    record(&mut app, "observation", fact.clone());
    let request = request(
        secret,
        3,
        Command::Pause {
            reason: secret.into(),
        },
    );
    let claim = app
        .claim_message("dispatch", id, secret.into(), 0, 10)
        .unwrap();
    let task = app.task(&task_id()).unwrap();
    let message = app.outbox(id).unwrap().message;
    let operation = PolicyOperation::Command {
        task: &task.task,
        command: &request.command,
    };
    let delivery = PolicyOperation::Delivery {
        task: &task.task,
        message: &message,
    };
    let debug = format!(
        "{app:?} {:?} {task:?} {claim:?} {fact:?} {request:?} {operation:?} {delivery:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?}",
        file.open(),
        app.inbox("observation").unwrap(),
        requirements(secret),
        submission(secret),
        Assessment {
            criterion_index: 0,
            verdict: Verdict::Satisfied,
            evidence: vec![(Source::LabObservation, secret.into())]
        },
        match review(secret, ReviewResult::Accepted) {
            Command::Review(r) => r,
            _ => unreachable!(),
        },
        Principal {
            project: secret.into(),
            subject: secret.into(),
            role: Role::User
        },
        message
    );
    assert!(!debug.contains(secret));
    assert!(!debug.contains(file.0.to_str().unwrap()));
    for error in [
        ApplicationError::InvalidInput,
        ApplicationError::Forbidden,
        ApplicationError::PolicyDenied,
        ApplicationError::ProjectMismatch,
        ApplicationError::BindingMismatch,
        ApplicationError::NotFound,
        ApplicationError::VersionConflict,
        ApplicationError::IdempotencyConflict,
        ApplicationError::UnsupportedSchema,
        ApplicationError::CorruptStore,
        ApplicationError::Storage,
        ApplicationError::Busy,
        ApplicationError::Domain(TaskError::UnknownRun),
        ApplicationError::DeliveryBlocked,
        ApplicationError::StaleClaim,
        ApplicationError::InvalidTransition,
    ] {
        assert!(!error.to_string().is_empty());
    }
}

#[test]
fn malformed_saved_inbox_and_outbox_are_not_presented_as_valid_records() {
    let file = FileDb::new();
    let mut app = file.app();
    let id = dispatch(&mut app);
    record(&mut app, "start", fact(FactKind::Started));
    let connection = Connection::open(&file.0).unwrap();
    connection
        .execute(
            "UPDATE outbox SET message='{\"corrupt\":true}' WHERE id=?1",
            [id],
        )
        .unwrap();
    assert_eq!(app.outbox(id), Err(ApplicationError::CorruptStore));
    connection
        .execute(
            "UPDATE inbox SET fact='bad-json' WHERE id=?1",
            params!["start"],
        )
        .unwrap();
    assert_eq!(app.inbox("start"), Err(ApplicationError::CorruptStore));
}
