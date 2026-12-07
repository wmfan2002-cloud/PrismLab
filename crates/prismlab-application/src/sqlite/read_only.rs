//! Existing Project metadata without opening a writable store or migrating it.

use prismlab_domain::ProjectId;
use rusqlite::Connection;

use super::{APPLICATION_ID, ApplicationError as E, SCHEMA_VERSION, TaskView, load, sessions};
use crate::{OutboxRecord, SessionAttemptState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionExecutionActivity {
    pub session_id: String,
    pub attempt_id: String,
    pub state: SessionAttemptState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectExecutionActivity {
    pub tasks: Vec<TaskView>,
    pub unresolved_sessions: Vec<SessionExecutionActivity>,
    pub pending_inputs: bool,
    pub queued_messages: Vec<OutboxRecord>,
}

/// The caller supplies a checked connection and its read transaction. Each
/// Task is replayed through the same journal validator used by `Database`;
/// registered sessions use the existing identity and binding validator. No
/// writable store, ownership file, migration or native directory is opened.
pub fn read_project_activity(
    connection: &Connection,
    project: &ProjectId,
) -> Result<ProjectExecutionActivity, E> {
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let identity: i64 = connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
    if !(1..=SCHEMA_VERSION).contains(&version) || identity != APPLICATION_ID {
        return Err(E::UnsupportedSchema);
    }
    let stored: String =
        connection.query_row("SELECT id FROM project WHERE singleton=1", [], |row| {
            row.get(0)
        })?;
    if stored != project.as_str() {
        return Err(E::ProjectMismatch);
    }
    let mut query = connection.prepare("SELECT id FROM tasks ORDER BY id")?;
    let mut rows = query.query([])?;
    let mut tasks = Vec::new();
    while let Some(row) = rows.next()? {
        tasks.push(load(connection, project, &row.get::<_, String>(0)?)?);
    }
    let mut unresolved_sessions = Vec::new();
    if version >= 2 {
        let mut query = connection.prepare("SELECT id FROM session_records ORDER BY id")?;
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let record =
                sessions::find_session(connection, project, &id)?.ok_or(E::CorruptStore)?;
            let attempt = record.current_attempt();
            if attempt.state != SessionAttemptState::Closed {
                unresolved_sessions.push(SessionExecutionActivity {
                    session_id: record.session_id.clone(),
                    attempt_id: attempt.id.clone(),
                    state: attempt.state,
                });
            }
        }
    }
    // Saved facts and unconfirmed deliveries require their original owner to
    // finish/reconcile them. Retired v12 rows stay historical, not active work.
    let delivery_sql = if version >= 12 {
        "SELECT EXISTS(SELECT 1 FROM outbox WHERE retired IS NULL AND state IN ('claimed','writing','written','reconcile')) OR EXISTS(SELECT 1 FROM inbox WHERE state='pending')"
    } else {
        "SELECT EXISTS(SELECT 1 FROM outbox WHERE state IN ('claimed','writing','written','reconcile')) OR EXISTS(SELECT 1 FROM inbox WHERE state='pending')"
    };
    let mut pending_inputs = connection.query_row(delivery_sql, [], |row| row.get(0))?;
    if version >= 10 {
        pending_inputs |= connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM run_turn_admissions WHERE pending_conversation=1)",
            [],
            |row| row.get::<_, bool>(0),
        )?;
    }
    let queued_sql = if version >= 12 {
        "SELECT id FROM outbox WHERE state='queued' AND retired IS NULL ORDER BY id"
    } else {
        "SELECT id FROM outbox WHERE state='queued' ORDER BY id"
    };
    let mut query = connection.prepare(queued_sql)?;
    let mut rows = query.query([])?;
    let mut queued_messages = Vec::new();
    while let Some(row) = rows.next()? {
        queued_messages.push(read_project_outbound(connection, project, row.get(0)?)?);
    }
    Ok(ProjectExecutionActivity {
        tasks,
        unresolved_sessions,
        pending_inputs,
        queued_messages,
    })
}

/// Exact original outbox input for a checked Project read; no delivery claim
/// or native acknowledgement is made by this metadata reader.
pub fn read_project_outbound(
    connection: &Connection,
    project: &ProjectId,
    id: u64,
) -> Result<OutboxRecord, E> {
    let stored: String =
        connection.query_row("SELECT id FROM project WHERE singleton=1", [], |row| {
            row.get(0)
        })?;
    if stored != project.as_str() {
        return Err(E::ProjectMismatch);
    }
    let record = super::load_message(connection, id)?;
    if record.message.project != project.as_str() {
        return Err(E::ProjectMismatch);
    }
    Ok(record)
}
