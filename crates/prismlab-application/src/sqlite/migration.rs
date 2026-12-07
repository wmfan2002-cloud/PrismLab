use std::{
    fs::{File, OpenOptions},
    io::ErrorKind,
    path::{Path, PathBuf},
    time::Duration,
};

use prismlab_domain::ProjectId;
use rusqlite::{
    Connection, OpenFlags, TransactionBehavior,
    backup::{Backup, StepResult},
    params,
};

use super::{APPLICATION_ID, ApplicationError, SCHEMA, SCHEMA_VERSION};

pub(super) const SESSION_SCHEMA: &str = "
CREATE TABLE session_records (
    id TEXT PRIMARY KEY, version INTEGER NOT NULL CHECK(version>0),
    record TEXT NOT NULL, native_key TEXT UNIQUE
);
CREATE TABLE session_commands (
    id TEXT PRIMARY KEY, session_id TEXT NOT NULL REFERENCES session_records(id),
    request TEXT NOT NULL, result TEXT NOT NULL
);
CREATE TABLE session_run_bindings (
    task_id TEXT NOT NULL REFERENCES tasks(id), run_id TEXT NOT NULL,
    session_id TEXT NOT NULL REFERENCES session_records(id), attempt_id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision>0),
    PRIMARY KEY(task_id,run_id), UNIQUE(session_id,attempt_id)
);
CREATE TABLE session_audit (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    command_id TEXT NOT NULL UNIQUE REFERENCES session_commands(id),
    session_id TEXT NOT NULL REFERENCES session_records(id),
    operation TEXT NOT NULL, subject TEXT NOT NULL, version INTEGER NOT NULL
);
CREATE TABLE schema_migrations (
    version INTEGER PRIMARY KEY, from_version INTEGER NOT NULL, backup_path TEXT
);
";

pub(super) const FEEDBACK_SCHEMA: &str = "
CREATE TABLE feedback_routes (
 message_id INTEGER NOT NULL REFERENCES outbox(id), attempt INTEGER NOT NULL,
 session_id TEXT NOT NULL REFERENCES session_records(id), session_attempt TEXT NOT NULL,
 turn_id TEXT NOT NULL, acknowledged INTEGER NOT NULL DEFAULT 0,
 PRIMARY KEY(message_id,attempt)
);
";

pub(super) const OUTBOX_LIVE_SCHEMA: &str = "
ALTER TABLE outbox ADD COLUMN retired TEXT CHECK(retired IS NULL OR retired IN ('mirrored_to_user','run_ended','run_withdrawn','revision_superseded'));
ALTER TABLE outbox ADD COLUMN retired_at INTEGER;
ALTER TABLE outbox ADD COLUMN kind TEXT GENERATED ALWAYS AS (json_extract(message,'$.kind')) VIRTUAL;
CREATE INDEX outbox_queued_kind ON outbox(kind,id) WHERE state='queued' AND retired IS NULL;
CREATE INDEX outbox_queued_task ON outbox(kind,task_id,id) WHERE state='queued' AND retired IS NULL;
ALTER TABLE feedback_routes ADD COLUMN rejected TEXT;
";

pub(super) fn migrate(
    connection: &mut Connection,
    project: &ProjectId,
    source_path: Option<&Path>,
    chosen_backup: Option<&Path>,
) -> Result<(), ApplicationError> {
    // Hold the write reservation across backup and DDL. The backup reads through
    // a separate read-only connection, so it includes WAL commits and cannot
    // race another writer between snapshot creation and the migration commit.
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: i64 = transaction.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let app: i64 = transaction.pragma_query_value(None, "application_id", |r| r.get(0))?;
    if version == 0 && app == 0 {
        let tables: i64 = transaction.query_row(
            "SELECT count(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'",
            [],
            |r| r.get(0),
        )?;
        if tables != 0 {
            return Err(ApplicationError::UnsupportedSchema);
        }
        transaction.execute_batch(SCHEMA)?;
        transaction.execute_batch(SESSION_SCHEMA)?;
        transaction.execute_batch(FEEDBACK_SCHEMA)?;
        transaction.execute_batch(super::customization::CUSTOMIZATION_SCHEMA)?;
        transaction.execute_batch(super::materials::MATERIAL_SCHEMA)?;
        transaction.execute_batch(super::materials::MATERIAL_GROUP_SCHEMA)?;
        transaction.execute_batch(super::fine_rules::FINE_RULE_SCHEMA)?;
        transaction.execute_batch(super::customization::RUN_ADMISSION_SCHEMA)?;
        transaction.execute_batch(super::execution_policy::EXECUTION_POLICY_SCHEMA)?;
        transaction.execute_batch(OUTBOX_LIVE_SCHEMA)?;
        transaction.execute(
            "INSERT INTO project(singleton,id) VALUES(1,?1)",
            [project.as_str()],
        )?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(12,11,NULL)",
            [],
        )?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(11,10,NULL)",
            [],
        )?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(10,9,NULL)",
            [],
        )?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(9,8,NULL)",
            [],
        )?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(8,7,NULL)",
            [],
        )?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(7,6,NULL)",
            [],
        )?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(6,5,NULL)",
            [],
        )?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(5,4,NULL)",
            [],
        )?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(4,3,NULL)",
            [],
        )?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(3,2,NULL)",
            [],
        )?;
        transaction.execute(
            "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(2,0,NULL)",
            [],
        )?;
        transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
        transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    } else {
        if !matches!(version, 1..=SCHEMA_VERSION) || app != APPLICATION_ID {
            return Err(ApplicationError::UnsupportedSchema);
        }
        validate_project(&transaction, project)?;
        // v11 adds optional execution governance; v10's pending Conversation
        // admissions remain intact. Older writers must not discard either.
        if version < SCHEMA_VERSION {
            // Recognized v1 tables must exist before any backup or migration writes.
            for query in [
                "SELECT id,version,steps,projection FROM tasks LIMIT 0",
                "SELECT id,task_id,request,result FROM commands LIMIT 0",
                "SELECT id,command_id,task_id,message,state,attempt FROM outbox LIMIT 0",
                "SELECT task_id,seq,format,operation,principal FROM task_steps LIMIT 0",
                "SELECT seq,command_id,task_id,operation,subject,version FROM audit LIMIT 0",
                "SELECT id,task_id,fact,principal,state,problem FROM inbox LIMIT 0",
                "SELECT message_id,number,token,lease_until,state,receipt FROM delivery_attempts LIMIT 0",
            ] {
                transaction
                    .prepare(query)
                    .map_err(|_| ApplicationError::CorruptStore)?;
            }
            let source = source_path.ok_or(ApplicationError::BackupFailed)?;
            if version >= 2 {
                for query in [
                    "SELECT id,version,record,native_key FROM session_records LIMIT 0",
                    "SELECT id,session_id,request,result FROM session_commands LIMIT 0",
                    "SELECT task_id,run_id,session_id,attempt_id,revision FROM session_run_bindings LIMIT 0",
                    "SELECT seq,command_id,session_id,operation,subject,version FROM session_audit LIMIT 0",
                    "SELECT version,from_version,backup_path FROM schema_migrations LIMIT 0",
                ] {
                    transaction
                        .prepare(query)
                        .map_err(|_| ApplicationError::CorruptStore)?;
                }
            }
            if version >= 3 {
                transaction.prepare("SELECT message_id,attempt,session_id,session_attempt,turn_id,acknowledged FROM feedback_routes LIMIT 0").map_err(|_| ApplicationError::CorruptStore)?;
            }
            if version >= 4 {
                for query in [
                    "SELECT id,record FROM plans LIMIT 0",
                    "SELECT id,request,result FROM customization_commands LIMIT 0",
                    "SELECT task_id,record FROM task_customizations LIMIT 0",
                    "SELECT task_id,authorization,record FROM execution_grants LIMIT 0",
                    "SELECT task_id,run_id,record FROM run_execution LIMIT 0",
                    "SELECT turn_id,task_id,run_id FROM run_turn_admissions LIMIT 0",
                    "SELECT seq,task_id,run_id,command_id,record FROM run_budget_grants LIMIT 0",
                ] {
                    transaction
                        .prepare(query)
                        .map_err(|_| ApplicationError::CorruptStore)?;
                }
            }
            if version >= 7 {
                for query in [
                    "SELECT id,version FROM materials LIMIT 0",
                    "SELECT material_id,version,record,task_id,run_id FROM material_versions LIMIT 0",
                    "SELECT id,request,result FROM material_commands LIMIT 0",
                    "SELECT task_id,revision,version,refs FROM task_material_inputs LIMIT 0",
                    "SELECT task_id,run_id,record FROM run_material_inputs LIMIT 0",
                ] {
                    transaction
                        .prepare(query)
                        .map_err(|_| ApplicationError::CorruptStore)?;
                }
            }
            if version >= 8 {
                transaction.prepare("SELECT task_id,run_id,revision,record FROM run_material_input_groups LIMIT 0").map_err(|_| ApplicationError::CorruptStore)?;
            }
            if version >= 9 {
                for query in [
                    "SELECT task_id,revision,record FROM task_fine_rules LIMIT 0",
                    "SELECT task_id,authorization,record FROM fine_rule_grants LIMIT 0",
                ] {
                    transaction
                        .prepare(query)
                        .map_err(|_| ApplicationError::CorruptStore)?;
                }
            }
            if version >= 10 {
                transaction.prepare("SELECT turn_id,task_id,run_id,pending_conversation,conversation_store_id FROM run_turn_admissions LIMIT 0")
                    .map_err(|_| ApplicationError::CorruptStore)?;
            }
            let (backup_path, reservation) = reserve_backup(source, chosen_backup, version)?;
            if backup_database(source, &backup_path, &reservation).is_err() {
                drop(reservation);
                // Only the file created by create_new in this invocation is removed.
                let _ = std::fs::remove_file(&backup_path);
                return Err(ApplicationError::BackupFailed);
            }
            if version == 1 {
                transaction.execute_batch(SESSION_SCHEMA)?;
                transaction.execute("INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(2,1,?1)",params![backup_path.to_str().ok_or(ApplicationError::InvalidInput)?])?;
            }
            if version < 3 {
                transaction.execute_batch(FEEDBACK_SCHEMA)?;
                transaction.execute(
                "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(3,?1,?2)",
                params![
                    version,
                    backup_path.to_str().ok_or(ApplicationError::InvalidInput)?
                ],
                )?;
            }
            if version < 4 {
                transaction.execute_batch(super::customization::CUSTOMIZATION_SCHEMA)?;
                transaction.execute("INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(4,?1,?2)",params![version,backup_path.to_str().ok_or(ApplicationError::InvalidInput)?])?;
            }
            if version < 5 {
                transaction.execute(
                    "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(5,?1,?2)",
                    params![
                        version,
                        backup_path.to_str().ok_or(ApplicationError::InvalidInput)?
                    ],
                )?;
            }
            if version < 6 {
                transaction.execute(
                "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(6,?1,?2)",
                params![
                    version,
                    backup_path.to_str().ok_or(ApplicationError::InvalidInput)?
                ],
                )?;
            }
            if version < 7 {
                transaction.execute_batch(super::materials::MATERIAL_SCHEMA)?;
                transaction.execute(
                    "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(7,?1,?2)",
                    params![version, backup_path.to_str().ok_or(ApplicationError::InvalidInput)?],
                )?;
            }
            if version < 8 {
                transaction.execute_batch(super::materials::MATERIAL_GROUP_SCHEMA)?;
                transaction.execute_batch(super::materials::MATERIAL_GROUP_UPGRADE)?;
                transaction.execute("INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(8,?1,?2)", params![version, backup_path.to_str().ok_or(ApplicationError::InvalidInput)?])?;
            }
            if version < 9 {
                transaction.execute_batch(super::fine_rules::FINE_RULE_SCHEMA)?;
                transaction.execute(
                    "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(9,?1,?2)",
                    params![
                        version,
                        backup_path.to_str().ok_or(ApplicationError::InvalidInput)?
                    ],
                )?;
            }
            if version < 10 {
                transaction.execute_batch(super::customization::RUN_ADMISSION_SCHEMA)?;
                transaction.execute(
                    "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(10,?1,?2)",
                    params![version, backup_path.to_str().ok_or(ApplicationError::InvalidInput)?],
                )?;
            }
            if version < 11 {
                transaction.execute_batch(super::execution_policy::EXECUTION_POLICY_SCHEMA)?;
                transaction.execute(
                "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(11,?1,?2)",
                params![
                    version,
                    backup_path.to_str().ok_or(ApplicationError::InvalidInput)?
                ],
                )?;
            }
            if version < 12 {
                transaction.execute_batch(OUTBOX_LIVE_SCHEMA)?;
                transaction.execute(
                    "INSERT INTO schema_migrations(version,from_version,backup_path) VALUES(12,?1,?2)",
                    params![version, backup_path.to_str().ok_or(ApplicationError::InvalidInput)?],
                )?;
            }
            transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
    }
    transaction
        .prepare("SELECT task_id,run_id,revision,record FROM run_material_input_groups LIMIT 0")
        .map_err(|_| ApplicationError::CorruptStore)?;
    for query in [
        "SELECT task_id,revision,record FROM task_fine_rules LIMIT 0",
        "SELECT task_id,authorization,record FROM fine_rule_grants LIMIT 0",
        "SELECT turn_id,task_id,run_id,pending_conversation,conversation_store_id FROM run_turn_admissions LIMIT 0",
        "SELECT rule_id,version,record FROM dispatch_rule_versions LIMIT 0",
        "SELECT task_id,version,record FROM task_execution_policies LIMIT 0",
        "SELECT id,request,result FROM execution_policy_commands LIMIT 0",
        "SELECT task_id,authorization,record FROM dispatch_selection_grants LIMIT 0",
        "SELECT task_id,run_id,authorization FROM run_dispatch_selections LIMIT 0",
        "SELECT seq,id,task_id,run_id,record FROM run_side_effect_checks LIMIT 0",
        "SELECT retired,retired_at,kind FROM outbox LIMIT 0",
        "SELECT rejected FROM feedback_routes LIMIT 0",
    ] {
        transaction
            .prepare(query)
            .map_err(|_| ApplicationError::CorruptStore)?;
    }
    validate_project(&transaction, project)?;
    transaction.commit()?;
    Ok(())
}

fn validate_project(connection: &Connection, project: &ProjectId) -> Result<(), ApplicationError> {
    let stored: String = connection
        .query_row("SELECT id FROM project WHERE singleton=1", [], |r| r.get(0))
        .map_err(|_| ApplicationError::CorruptStore)?;
    if stored != project.as_str() {
        return Err(ApplicationError::ProjectMismatch);
    }
    Ok(())
}

fn reserve_backup(
    source: &Path,
    chosen: Option<&Path>,
    version: i64,
) -> Result<(PathBuf, File), ApplicationError> {
    if let Some(path) = chosen {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|error| {
                if error.kind() == ErrorKind::AlreadyExists {
                    ApplicationError::BackupExists
                } else {
                    ApplicationError::BackupFailed
                }
            })?;
        return Ok((path.to_path_buf(), file));
    }
    for index in 1..=10_000_u32 {
        let mut name = source
            .file_name()
            .ok_or(ApplicationError::InvalidInput)?
            .to_os_string();
        name.push(format!(".schema-v{version}-backup-{index}.sqlite"));
        let path = source.with_file_name(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => return Err(ApplicationError::BackupFailed),
        }
    }
    Err(ApplicationError::BackupFailed)
}

fn backup_database(
    source: &Path,
    destination: &Path,
    reservation: &File,
) -> Result<(), ApplicationError> {
    let source = Connection::open_with_flags(
        source,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    source.busy_timeout(Duration::from_millis(200))?;
    let mut destination = Connection::open_with_flags(
        destination,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    copy_backup(&source, &mut destination)?;
    destination.pragma_update(None, "journal_mode", "DELETE")?;
    drop(destination);
    reservation
        .sync_all()
        .map_err(|_| ApplicationError::BackupFailed)?;
    Ok(())
}

pub(super) fn copy_backup(
    source: &Connection,
    destination: &mut Connection,
) -> Result<(), ApplicationError> {
    let backup = Backup::new(source, destination)?;
    loop {
        match backup.step(128)? {
            StepResult::Done => return Ok(()),
            StepResult::More => {}
            _ => return Err(ApplicationError::BackupFailed),
        }
    }
}
