mod support;
use prismlab_application::*;
use prismlab_domain::ProjectId;
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use support::*;

const V1: &str = include_str!("fixtures/schema_v1.sql");
const REMOVE_MATERIALS: &str = "DROP TABLE fine_rule_grants; DROP TABLE task_fine_rules; DROP TABLE run_material_input_groups; DROP TABLE run_material_inputs; DROP TABLE task_material_inputs; DROP TABLE material_commands; DROP TABLE material_versions; DROP TABLE materials; DELETE FROM schema_migrations WHERE version>=7;";

struct BackupFile(PathBuf);
impl Drop for BackupFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn version(path: &Path) -> i64 {
    Connection::open(path)
        .unwrap()
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap()
}

fn old_empty() -> FileDb {
    let file = FileDb::new();
    let connection = Connection::open(&file.0).unwrap();
    connection.execute_batch(V1).unwrap();
    connection
        .execute("INSERT INTO project VALUES(1,'project')", [])
        .unwrap();
    file
}

fn old_lifecycle() -> (FileDb, TaskView, u64, Vec<AuditRecord>, Vec<AttemptRecord>) {
    // Populate unchanged v1 business records through the public domain/application
    // API, then copy only the released tables into the independent v1 schema.
    let source = FileDb::new();
    let mut app = source.app();
    let message = dispatch(&mut app);
    started(&mut app);
    record(
        &mut app,
        "submit",
        fact(FactKind::Submitted(submission("submission"))),
    );
    execute(
        &mut app,
        "accepted",
        review("review-1", ReviewResult::Accepted),
    );
    execute(
        &mut app,
        "reopen",
        Command::Reopen {
            destination: ReopenTo::Rework,
            reason: "additional check".into(),
        },
    );
    record(&mut app, "exit", fact(FactKind::Exited(Exit::Succeeded)));
    let feedback = record(
        &mut app,
        "late-result",
        fact(FactKind::Observation {
            category: "turn.completed".into(),
            detail: "retained old result".into(),
        }),
    )
    .outbox_ids[0];
    let claim = app
        .claim_message("dispatch", feedback, "fixture-token".into(), 0, 10)
        .unwrap();
    app.deliver_claim("dispatch", &claim, 1, |_| WriteReceipt::Indeterminate {
        bytes_confirmed: 4,
    })
    .unwrap();
    let view = app.task(&task_id()).unwrap();
    let audit = app.audit(&task_id()).unwrap();
    let attempts = app.attempts(feedback).unwrap();
    drop(app);
    let old = FileDb::new();
    let connection = Connection::open(&old.0).unwrap();
    connection.execute_batch(V1).unwrap();
    drop(connection);
    let connection = Connection::open(&source.0).unwrap();
    connection
        .execute("ATTACH DATABASE ?1 AS old", [old.0.to_str().unwrap()])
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
    ] {
        // Identifiers are the fixed released schema list, never caller input.
        let columns = if table == "outbox" {
            "id,command_id,task_id,message,state,attempt"
        } else {
            "*"
        };
        connection
            .execute(
                &format!("INSERT INTO old.{table} SELECT {columns} FROM main.{table}"),
                [],
            )
            .unwrap();
    }
    connection.execute("DETACH DATABASE old", []).unwrap();
    drop(connection);
    assert!(message > 0);
    (old, view, feedback, audit, attempts)
}

#[test]
fn original_open_automatically_backs_up_v1_and_preserves_history_and_outbox() {
    let (file, view, message, audit, attempts) = old_lifecycle();
    assert_eq!(version(&file.0), 1);
    let database = file.open();
    let backup = BackupFile(database.migration_backup_path().unwrap().to_path_buf());
    assert_eq!(version(&backup.0), 1);
    assert_eq!(version(&file.0), 12);
    let app = Application::new(database, TestPolicy::default());
    assert_eq!(app.task(&task_id()).unwrap(), view);
    assert_eq!(app.audit(&task_id()).unwrap(), audit);
    assert_eq!(app.attempts(message).unwrap(), attempts);
    assert_eq!(app.outbox(message).unwrap().state, DeliveryState::Reconcile);
    assert_eq!(
        app.inbox("submit").unwrap().disposition,
        FactDisposition::Applied
    );
    drop(app);
    assert_eq!(
        file.open().migration_backup_path(),
        Some(backup.0.as_path())
    );
    // Recovery reads the standalone v1 backup (without the source's WAL). Upgrade
    // a separate copy; never downgrade or overwrite the migrated source.
    let restored = FileDb::new();
    std::fs::copy(&backup.0, &restored.0).unwrap();
    let database = restored.open();
    let restored_backup = BackupFile(database.migration_backup_path().unwrap().to_path_buf());
    assert_eq!(database.load_task(&task_id()).unwrap(), view);
    drop(database);
    drop(restored_backup);
}

#[test]
fn released_v3_is_backed_up_before_atomic_plan_tables_are_added() {
    let file = FileDb::new();
    let mut app = file.app();
    let message = dispatch(&mut app);
    let task = app.task(&task_id()).unwrap();
    let audit = app.audit(&task_id()).unwrap();
    drop(app);
    let connection = Connection::open(&file.0).unwrap();
    connection
        .execute_batch(REMOVE_PENDING_RUN_ADMISSIONS)
        .unwrap();
    connection.execute_batch(REMOVE_MATERIALS).unwrap();
    connection.execute_batch("DROP TABLE run_budget_grants; DROP TABLE run_turn_admissions; DROP TABLE run_execution; DROP TABLE execution_grants; DROP TABLE task_customizations; DROP TABLE customization_commands; DROP TABLE plans; DELETE FROM schema_migrations WHERE version>=4; PRAGMA user_version=3;").unwrap();
    drop(connection);
    let database = file.open();
    let backup = BackupFile(database.migration_backup_path().unwrap().into());
    assert_eq!(version(&backup.0), 3);
    assert_eq!(version(&file.0), 12);
    let app = Application::new(database, TestPolicy::default());
    assert_eq!(app.task(&task_id()).unwrap(), task);
    assert_eq!(app.audit(&task_id()).unwrap(), audit);
    assert_eq!(app.outbox(message).unwrap().state, DeliveryState::Queued);
    assert!(app.plans().unwrap().is_empty());
    assert!(app.task_customization(&task_id()).unwrap().is_none());
}

#[test]
fn released_v4_is_backed_up_before_handoff_record_format_becomes_readable() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    let before = app.task(&task_id()).unwrap();
    drop(app);
    let db = Connection::open(&file.0).unwrap();
    db.execute_batch(REMOVE_PENDING_RUN_ADMISSIONS).unwrap();
    db.execute_batch(REMOVE_MATERIALS).unwrap();
    db.execute_batch("DELETE FROM schema_migrations WHERE version>=5; PRAGMA user_version=4;")
        .unwrap();
    drop(db);
    let database = file.open();
    let backup = BackupFile(database.migration_backup_path().unwrap().into());
    assert_eq!(version(&backup.0), 4);
    assert_eq!(version(&file.0), 12);
    assert_eq!(database.load_task(&task_id()).unwrap(), before);
    drop(database);
    let reopened = file.open();
    assert_eq!(reopened.migration_backup_path(), Some(backup.0.as_path()));
}

#[test]
fn released_v5_is_backed_up_before_retried_creation_records_become_readable() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    let before = app.task(&task_id()).unwrap();
    drop(app);
    let db = Connection::open(&file.0).unwrap();
    db.execute_batch(REMOVE_PENDING_RUN_ADMISSIONS).unwrap();
    db.execute_batch(REMOVE_MATERIALS).unwrap();
    db.execute_batch("DELETE FROM schema_migrations WHERE version=6; PRAGMA user_version=5;")
        .unwrap();
    drop(db);
    let database = file.open();
    let backup = BackupFile(database.migration_backup_path().unwrap().into());
    assert_eq!(version(&backup.0), 5);
    assert_eq!(version(&file.0), 12);
    assert_eq!(database.load_task(&task_id()).unwrap(), before);
}

#[test]
fn automatic_backup_is_unique_and_explicit_existing_target_is_not_overwritten() {
    let file = old_empty();
    let mut name = file.0.file_name().unwrap().to_os_string();
    name.push(".schema-v1-backup-1.sqlite");
    let collision = BackupFile(file.0.with_file_name(name));
    std::fs::write(&collision.0, b"keep this file").unwrap();
    assert_eq!(
        Database::open_with_backup(&file.0, ProjectId::new("project").unwrap(), &collision.0)
            .unwrap_err(),
        ApplicationError::BackupExists
    );
    assert_eq!(std::fs::read(&collision.0).unwrap(), b"keep this file");
    assert_eq!(version(&file.0), 1);
    let database = file.open();
    let backup = BackupFile(database.migration_backup_path().unwrap().to_path_buf());
    assert_ne!(backup.0, collision.0);
    assert_eq!(std::fs::read(&collision.0).unwrap(), b"keep this file");
    assert_eq!(version(&backup.0), 1);
}

#[test]
fn backup_creation_failure_and_cross_project_open_leave_the_v1_database_unchanged() {
    let file = old_empty();
    let invalid = file.0.join("missing").join("backup.sqlite");
    assert_eq!(
        Database::open_with_backup(&file.0, ProjectId::new("project").unwrap(), &invalid)
            .unwrap_err(),
        ApplicationError::BackupFailed
    );
    assert_eq!(version(&file.0), 1);
    let backup = BackupFile(file.0.with_extension("explicit-backup.sqlite"));
    assert_eq!(
        Database::open_with_backup(&file.0, ProjectId::new("other").unwrap(), &backup.0)
            .unwrap_err(),
        ApplicationError::ProjectMismatch
    );
    assert!(!backup.0.exists());
    assert_eq!(version(&file.0), 1);
    assert_eq!(
        Database::open_with_backup(
            &file.0,
            ProjectId::new("project").unwrap(),
            Path::new("relative.sqlite")
        )
        .unwrap_err(),
        ApplicationError::InvalidInput
    );
    let database =
        Database::open_with_backup(&file.0, ProjectId::new("project").unwrap(), &backup.0).unwrap();
    assert_eq!(database.migration_backup_path(), Some(backup.0.as_path()));
}

#[test]
fn latest_schema_open_creates_no_backup_or_new_target() {
    let file = FileDb::new();
    let database = file.open();
    assert_eq!(database.migration_backup_path(), None);
    drop(database);
    let chosen = file.0.with_extension("unused.sqlite");
    let database =
        Database::open_with_backup(&file.0, ProjectId::new("project").unwrap(), &chosen).unwrap();
    assert_eq!(database.migration_backup_path(), None);
    assert!(!chosen.exists());
}

#[test]
fn released_v9_admissions_remain_finalized_with_a_restorable_backup() {
    let file = FileDb::new();
    let mut app = file.app();
    let message = dispatch(&mut app);
    app.admit_run_turn(&task_id(), "run-1", "legacy-turn")
        .unwrap();
    let before = app.task(&task_id()).unwrap();
    let budget = app.run_customization(&task_id(), "run-1").unwrap();
    drop(app);
    let db = Connection::open(&file.0).unwrap();
    db.execute_batch(REMOVE_PENDING_RUN_ADMISSIONS).unwrap();
    db.execute_batch("PRAGMA user_version=9;").unwrap();
    drop(db);

    let database = file.open();
    let backup = BackupFile(database.migration_backup_path().unwrap().into());
    assert_eq!(version(&backup.0), 9);
    assert_eq!(version(&file.0), 12);
    let mut app = Application::new(database, TestPolicy::default());
    assert_eq!(app.task(&task_id()).unwrap(), before);
    assert_eq!(app.run_customization(&task_id(), "run-1").unwrap(), budget);
    assert_eq!(app.outbox(message).unwrap().state, DeliveryState::Queued);
    assert!(app.pending_run_turn_admissions().unwrap().is_empty());
    app.resolve_run_turn_admission(
        &RunTurnAdmission {
            task_id: "task".into(),
            run_id: "run-1".into(),
            turn_id: "legacy-turn".into(),
            conversation_store_id: "conversation".into(),
        },
        RunTurnAdmissionResolution::ConversationAbsent,
    )
    .unwrap();
    assert_eq!(app.run_customization(&task_id(), "run-1").unwrap(), budget);
    app.admit_pending_run_turn(&task_id(), "run-1", "new-pending", "conversation")
        .unwrap();
    assert_eq!(app.pending_run_turn_admissions().unwrap().len(), 1);
    drop(app);
    assert_eq!(
        file.open().migration_backup_path(),
        Some(backup.0.as_path())
    );

    let old = Connection::open(&backup.0).unwrap();
    let columns: u32 = old.query_row(
        "SELECT count(*) FROM pragma_table_info('run_turn_admissions') WHERE name='pending_conversation'",
        [], |row| row.get(0),
    ).unwrap();
    assert_eq!(columns, 0);
    assert_eq!(
        old.query_row("SELECT count(*) FROM run_turn_admissions", [], |row| row
            .get::<_, u32>(0))
            .unwrap(),
        1
    );
}

#[test]
fn released_v10_upgrade_preserves_pending_conversation_identity_and_legacy_dispatch() {
    let file = FileDb::new();
    let mut app = file.app();
    let message = dispatch(&mut app);
    app.admit_pending_run_turn(
        &task_id(),
        "run-1",
        "pending-input",
        "original-conversation",
    )
    .unwrap();
    let before = app.task(&task_id()).unwrap();
    let admissions = app.pending_run_turn_admissions().unwrap();
    drop(app);
    let connection = Connection::open(&file.0).unwrap();
    connection.execute_batch(REMOVE_EXECUTION_POLICIES).unwrap();
    connection.pragma_update(None, "user_version", 10).unwrap();
    drop(connection);

    let database = file.open();
    let backup = BackupFile(database.migration_backup_path().unwrap().into());
    assert_eq!(version(&backup.0), 10);
    assert_eq!(version(&file.0), 12);
    let app = Application::new(database, TestPolicy::default());
    assert_eq!(app.task(&task_id()).unwrap(), before);
    assert_eq!(app.pending_run_turn_admissions().unwrap(), admissions);
    assert_eq!(app.outbox(message).unwrap().state, DeliveryState::Queued);
    assert_eq!(app.task_execution_policy(&task_id()).unwrap().policy, None);
    assert!(app.dispatch_rules().unwrap().is_empty());
    assert!(
        app.run_dispatch_selection(&task_id(), "run-1")
            .unwrap()
            .is_none()
    );
    let original = Connection::open(&backup.0).unwrap();
    let source: String = original
        .query_row(
            "SELECT conversation_store_id FROM run_turn_admissions WHERE turn_id='pending-input'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(source, "original-conversation");
}

#[test]
fn current_schema_requires_execution_governance_tables_without_recreating_lost_state() {
    let file = FileDb::new();
    drop(file.open());
    let connection = Connection::open(&file.0).unwrap();
    connection
        .execute_batch("DROP TABLE dispatch_rule_versions;")
        .unwrap();
    drop(connection);
    let backup = file.0.with_extension("must-not-exist.sqlite");
    assert_eq!(
        Database::open_with_backup(&file.0, ProjectId::new("project").unwrap(), &backup)
            .unwrap_err(),
        ApplicationError::CorruptStore
    );
    assert!(!backup.exists());
    assert_eq!(version(&file.0), 12);
}

#[test]
fn incomplete_v9_is_rejected_before_backup_and_v10_requires_the_pending_column() {
    for (version, mutation) in [
        (9, "DROP TABLE fine_rule_grants;"),
        (
            10,
            "DROP INDEX pending_run_turn_admissions; ALTER TABLE run_turn_admissions DROP COLUMN conversation_store_id; ALTER TABLE run_turn_admissions DROP COLUMN pending_conversation;",
        ),
    ] {
        let file = FileDb::new();
        drop(file.open());
        let db = Connection::open(&file.0).unwrap();
        if version == 9 {
            db.execute_batch(REMOVE_PENDING_RUN_ADMISSIONS).unwrap();
            db.execute_batch("PRAGMA user_version=9;").unwrap();
        } else {
            db.execute_batch(REMOVE_EXECUTION_POLICIES).unwrap();
            db.execute_batch("PRAGMA user_version=10;").unwrap();
        }
        db.execute_batch(mutation).unwrap();
        drop(db);
        let backup = file.0.with_extension("must-not-exist.sqlite");
        assert_eq!(
            Database::open_with_backup(&file.0, ProjectId::new("project").unwrap(), &backup)
                .unwrap_err(),
            ApplicationError::CorruptStore
        );
        assert!(!backup.exists());
        assert_eq!(self::version(&file.0), version);
    }
}

#[test]
fn committed_wal_data_is_included_in_the_consistent_backup() {
    let file = old_empty();
    let writer = Connection::open(&file.0).unwrap();
    writer.pragma_update(None, "journal_mode", "WAL").unwrap();
    writer.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    writer
        .execute("CREATE TABLE wal_evidence(value TEXT)", [])
        .unwrap();
    writer
        .execute("INSERT INTO wal_evidence VALUES('committed-in-wal')", [])
        .unwrap();
    let database = file.open();
    let backup = BackupFile(database.migration_backup_path().unwrap().to_path_buf());
    let copied = Connection::open(&backup.0).unwrap();
    let value: String = copied
        .query_row("SELECT value FROM wal_evidence", [], |r| r.get(0))
        .unwrap();
    assert_eq!(value, "committed-in-wal");
    assert_eq!(version(&backup.0), 1);
}

#[test]
fn incomplete_v1_schema_is_rejected_before_backup_or_version_change() {
    for table in ["task_steps", "audit", "inbox", "delivery_attempts"] {
        let file = old_empty();
        let connection = Connection::open(&file.0).unwrap();
        connection
            .execute(&format!("DROP TABLE {table}"), [])
            .unwrap();
        drop(connection);
        let backup = file.0.with_extension("must-not-exist.sqlite");
        assert_eq!(
            Database::open_with_backup(&file.0, ProjectId::new("project").unwrap(), &backup)
                .unwrap_err(),
            ApplicationError::CorruptStore
        );
        assert_eq!(version(&file.0), 1);
        assert!(!backup.exists());
        let connection = Connection::open(&file.0).unwrap();
        let count: i64 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name='session_records'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
    }
}
