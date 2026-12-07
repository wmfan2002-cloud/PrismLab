//! An explicit, allow-listed diagnostic export. Prompts, message bodies,
//! workspace paths, native profiles, channel endpoints and credentials are
//! never inputs to this projection.

use std::{
    path::Path as FsPath,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{Path, State},
};
use prismlab_collaboration::{
    DEFAULT_CONVERSATION, GATHER_QUIET_DEFAULT, PARALLEL_EXECUTORS, read_private_database,
};
use rusqlite::Connection;
use serde_json::{Value, json};

use crate::{error::ApiError, projects::Projects};

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new().route(
        "/api/v1/projects/{project}/diagnostics",
        axum::routing::get(export),
    )
}

async fn export(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let controller = manager.project(&project)?;
    let (registration, conversations) = {
        let registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
        (
            registry.project(&project)?,
            registry.conversations(&project)?,
        )
    };
    controller.prepare_evidence(move || {
        let mut records = Vec::new();
        let started = Instant::now();
        let mut truncated = false;
        for conversation in conversations {
            if records.len() >= 256 || started.elapsed() >= Duration::from_secs(5) { truncated = true; break }
            let id = conversation.conversation_id;
            crate::dto::identity(&id)?;
            let root = if id == DEFAULT_CONVERSATION { registration.private_state.clone() }
                else { registration.private_state.join("conversations").join(&id) };
            let summary = read_summary(&root, &project).unwrap_or_else(|_| {
                truncated = true;
                json!({"record_status":"unreadable"})
            });
            if summary["application_state"]["record_status"] == "unreadable" { truncated = true; }
            records.push(json!({"conversation_id":id,"summary":summary}));
        }
        let created = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| ApiError::storage())?.as_millis().to_string();
        Ok(Json(json!({
            "format":"prismlab-diagnostics.v1", "generated_at_ms":created,
            "application":{"version":env!("CARGO_PKG_VERSION"),"os":std::env::consts::OS,"architecture":std::env::consts::ARCH},
            "project_id":project,"conversations":records,"truncated":truncated,
            "privacy":{"content":"excluded","credentials":"excluded","native_profiles":"excluded","absolute_paths":"excluded","model_ids":"excluded"}
        })))
    }).await
}

fn read_summary(root: &FsPath, project: &str) -> Result<Value, ApiError> {
    let Some(connection) = read_private_database(root, "collaboration.sqlite")? else {
        return Ok(json!({"record_status":"not_started"}));
    };
    let stored: String = connection
        .query_row(
            "SELECT project FROM lab_state WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .map_err(|_| ApiError::storage())?;
    if stored != project {
        return Err(ApiError::forbidden());
    }
    // SQLite extracts only these scalar fields and counts. No profile,
    // message, instruction or native environment value is deserialized.
    let text: String = connection.query_row(
        "SELECT json_object(
            'record_status','readable',
            'state_version',json_extract(state,'$.version'),
            'control',CASE json_extract(state,'$.control') WHEN 'active' THEN 'active' WHEN 'paused' THEN 'paused' ELSE 'unknown' END,
            'mode',CASE json_extract(state,'$.mode') WHEN 'automatic' THEN 'automatic' WHEN 'fine' THEN 'fine' ELSE 'unknown' END,
            'used_turns',json_extract(state,'$.authorization.used_turns'),
            'configured_limits',json_object(
                'turns',nullif(json_extract(state,'$.authorization.max_turns'),0),
                'parallel_executors',json_extract(state,'$.parallel_limit'),
                'return_gather_seconds',json_extract(state,'$.return_gather')),
            'effective_limits',json_object(
                'turns',nullif(json_extract(state,'$.authorization.max_turns'),0),
                'parallel_executors',coalesce(json_extract(state,'$.parallel_limit'),?1),
                'return_gather_seconds',coalesce(json_extract(state,'$.return_gather'),?2)),
            'handoff_pending',json_type(state,'$.pending_handoff')='object',
            'instance_count',(SELECT count(*) FROM json_each(state,'$.instances')),
            'question_count',(SELECT count(*) FROM json_each(state,'$.questions')),
            'approval_count',(SELECT count(*) FROM json_each(state,'$.approvals')),
            'recovery_count',(SELECT count(*) FROM json_each(state,'$.session_recoveries')),
            'startup_failure_count',(SELECT count(*) FROM json_each(state,'$.session_startup_failures')),
            'executor_retry_runs',(SELECT count(*) FROM json_each(state,'$.executor_retries')),
            'executor_retry_attempts',(SELECT coalesce(sum(json_extract(value,'$.attempts')),0) FROM json_each(state,'$.executor_retries'))
        ) FROM lab_state WHERE singleton=1",
        [PARALLEL_EXECUTORS as u64, u64::from(GATHER_QUIET_DEFAULT)], |row| row.get(0),
    ).map_err(|_| ApiError::storage())?;
    let mut value: Value = serde_json::from_str(&text).map_err(|_| ApiError::storage())?;
    let counts = connection
        .query_row(
            "SELECT (SELECT count(*) FROM messages),(SELECT count(*) FROM turns WHERE active=1)",
            [],
            |row| Ok((row.get::<_, u64>(0)?, row.get::<_, u64>(1)?)),
        )
        .map_err(|_| ApiError::storage())?;
    value["message_count"] = json!(counts.0);
    value["active_turn_count"] = json!(counts.1);
    value["collaboration_schema"] = json!(
        connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .map_err(|_| ApiError::storage())?
    );
    if has_table(&connection, "member_assignment_sources")? {
        let counts = connection.query_row(
            "SELECT (SELECT count(*) FROM member_assignment_sources WHERE kind='task' AND json_extract(record,'$.state')<>'unrestricted'),(SELECT count(*) FROM member_assignment_sources WHERE kind='revision' AND json_extract(record,'$.state')<>'unrestricted'),(SELECT count(*) FROM member_assignment_sources WHERE kind='run'),(SELECT count(*) FROM member_assignment_decisions),(SELECT count(DISTINCT question_id) FROM member_assignment_questions)",
            [], |row| Ok((row.get::<_, u64>(0)?, row.get::<_, u64>(1)?, row.get::<_, u64>(2)?, row.get::<_, u64>(3)?, row.get::<_, u64>(4)?)),
        ).map_err(|_| ApiError::storage())?;
        value["member_assignment_counts"] = json!({"restricted_task_sources":counts.0,"restricted_revision_sources":counts.1,"run_sources":counts.2,"user_decisions":counts.3,"linked_questions":counts.4});
        let pending = connection.query_row(
            "SELECT (SELECT count(*) FROM member_assignment_sources WHERE kind='intent' AND json_extract(record,'$.completed')=0),(SELECT count(*) FROM member_assignment_sources WHERE kind='run_exception')",
            [], |row| Ok((row.get::<_, u64>(0)?, row.get::<_, u64>(1)?)),
        ).map_err(|_| ApiError::storage())?;
        value["member_assignment_counts"]["pending_source_receipts"] = json!(pending.0);
        value["member_assignment_counts"]["user_run_exceptions"] = json!(pending.1);
    }
    if has_table(&connection, "attempt_observations")? {
        let mut statement = connection.prepare("SELECT json_extract(record,'$.runtime'),json_extract(record,'$.runtime_version'),json_extract(record,'$.confirmed'),json_extract(record,'$.resumed'),json_extract(record,'$.observed_at_ms'),json_extract(record,'$.confirmed_at_ms') FROM attempt_observations ORDER BY seq DESC LIMIT 64").map_err(|_| ApiError::storage())?;
        let mut rows = statement.query([]).map_err(|_| ApiError::storage())?;
        let mut attempts = Vec::new();
        while let Some(row) = rows.next().map_err(|_| ApiError::storage())? {
            let runtime: String = row.get(0).map_err(|_| ApiError::storage())?;
            let version: String = row.get(1).map_err(|_| ApiError::storage())?;
            attempts.push(json!({
                "runtime":runtime_name(&runtime), "version":version_number(&version),
                "confirmed":row.get::<_,Option<bool>>(2).map_err(|_| ApiError::storage())?,
                "resumed":row.get::<_,Option<bool>>(3).map_err(|_| ApiError::storage())?,
                "launched_at_ms":row.get::<_,Option<u64>>(4).map_err(|_| ApiError::storage())?,
                "confirmed_at_ms":row.get::<_,Option<u64>>(5).map_err(|_| ApiError::storage())?
            }));
        }
        value["recent_attempts"] = json!(attempts);
    }
    if has_table(&connection, "turn_errors")? && has_table(&connection, "turn_usage")? {
        // Match the stored TurnUsage compatibility rule: old turn_total rows
        // without session_cost_usd contain a session total, not a turn cost.
        let mut statement = connection.prepare("SELECT json_extract(t.record,'$.state'),json_extract(t.record,'$.role'),t.started_ms,t.ended_ms,json_extract(t.record,'$.summary_only'),json_extract(e.record,'$.category'),json_extract(e.record,'$.source'),json_extract(e.record,'$.truncated'),json_extract(u.record,'$.input_tokens'),json_extract(u.record,'$.output_tokens'),CASE WHEN json_type(u.record,'$.session_cost_usd') IS NULL AND json_extract(u.record,'$.scope')='turn_total' THEN NULL ELSE json_extract(u.record,'$.cost_usd') END,CASE WHEN json_type(u.record,'$.session_cost_usd') IS NULL AND json_extract(u.record,'$.scope')='turn_total' THEN json_extract(u.record,'$.cost_usd') ELSE json_extract(u.record,'$.session_cost_usd') END FROM turns t LEFT JOIN turn_errors e ON e.turn=t.id LEFT JOIN turn_usage u ON u.turn=t.id ORDER BY t.ord DESC LIMIT 64").map_err(|_| ApiError::storage())?;
        let mut rows = statement.query([]).map_err(|_| ApiError::storage())?;
        let mut turns = Vec::new();
        while let Some(row) = rows.next().map_err(|_| ApiError::storage())? {
            let state: String = row.get(0).map_err(|_| ApiError::storage())?;
            let role: String = row.get(1).map_err(|_| ApiError::storage())?;
            let category: Option<String> = row.get(5).map_err(|_| ApiError::storage())?;
            let source: Option<String> = row.get(6).map_err(|_| ApiError::storage())?;
            turns.push(json!({
                "state":allowed(&state,&["planned","writing","accepted","running","completed","interrupted","failed","reconcile","abandoned"]),
                "role":allowed(&role,&["coordinator","executor"]),
                "started_at_ms":row.get::<_,Option<u64>>(2).map_err(|_| ApiError::storage())?,
                "ended_at_ms":row.get::<_,Option<u64>>(3).map_err(|_| ApiError::storage())?,
                "summary_only":row.get::<_,Option<bool>>(4).map_err(|_| ApiError::storage())?,
                "error":category.as_ref().map(|category| json!({"category":allowed(category,&["auth_required","model_unavailable","quota_exceeded","rate_limited","upstream_transient","other"]),"source":source.as_ref().map(|source| allowed(source,&["native","stderr","none"])),"truncated":row.get::<_,Option<bool>>(7).ok().flatten()})),
                "input_tokens":row.get::<_,Option<u64>>(8).map_err(|_| ApiError::storage())?,
                "output_tokens":row.get::<_,Option<u64>>(9).map_err(|_| ApiError::storage())?,
                "reported_cost_usd":row.get::<_,Option<f64>>(10).map_err(|_| ApiError::storage())?,
                "reported_session_cost_usd":row.get::<_,Option<f64>>(11).map_err(|_| ApiError::storage())?
            }));
        }
        value["recent_turns"] = json!(turns);
    }
    match read_application(root, project) {
        Ok(Some(application)) => value["application_state"] = application,
        Ok(None) => {}
        Err(_) => value["application_state"] = json!({"record_status":"unreadable"}),
    }
    connection.verify_paths()?;
    Ok(value)
}

fn has_table(connection: &Connection, table: &str) -> Result<bool, ApiError> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
            [table],
            |row| row.get(0),
        )
        .map_err(|_| ApiError::storage())
}

fn read_application(root: &FsPath, project: &str) -> Result<Option<Value>, ApiError> {
    let Some(connection) = read_private_database(root, "lab.sqlite")? else {
        return Ok(None);
    };
    let stored: String = connection
        .query_row("SELECT id FROM project WHERE singleton=1", [], |row| {
            row.get(0)
        })
        .map_err(|_| ApiError::storage())?;
    if stored != project {
        return Err(ApiError::forbidden());
    }
    let text: String = connection.query_row("SELECT json_object('record_status','readable','task_count',(SELECT count(*) FROM tasks),'outbox_count',(SELECT count(*) FROM outbox),'queued_outbox_count',(SELECT count(*) FROM outbox WHERE state='queued'))",[],|row|row.get(0)).map_err(|_|ApiError::storage())?;
    let mut value: Value = serde_json::from_str(&text).map_err(|_| ApiError::storage())?;
    value["schema"] = json!(
        connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .map_err(|_| ApiError::storage())?
    );
    if has_table(&connection, "session_records")? {
        value["session_count"] = json!(
            connection
                .query_row("SELECT count(*) FROM session_records", [], |row| row
                    .get::<_, u64>(0))
                .map_err(|_| ApiError::storage())?
        );
    }
    connection.verify_paths()?;
    Ok(Some(value))
}

fn allowed<'a>(value: &str, values: &[&'a str]) -> &'a str {
    values
        .iter()
        .copied()
        .find(|candidate| *candidate == value)
        .unwrap_or("unknown")
}

fn runtime_name(value: &str) -> &str {
    allowed(
        value,
        &[
            "claude",
            "codex",
            "opencode",
            "pi",
            "kimi",
            "qwen",
            "gemini",
            "copilot",
            "cursor",
            "codebuddy",
            "amp",
            "droid",
            "devin",
            "goose",
            "kiro",
            "openhands",
        ],
    )
}

fn version_number(value: &str) -> Option<&str> {
    value.split_whitespace().find_map(|word| {
        let word = word.strip_prefix('v').unwrap_or(word);
        let parts = word.split('.').collect::<Vec<_>>();
        (word.len() <= 24
            && (2..=4).contains(&parts.len())
            && parts
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|ch| ch.is_ascii_digit())))
        .then_some(word)
    })
}
