//! File-operation summaries from the Run's registered activity records.
//! No Git command, workspace diff, checkpoint or inferred Task fact is created.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::get,
};
use prismlab_collaboration::{
    ActivityDetailKind, ActivityRecord, ActivityStatus, FileChangeKind, read_private_database,
};
use prismlab_domain::TaskId;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{error::ApiError, projects::Projects};

const MAX_OPERATIONS: usize = 2048;
const MAX_FILES: usize = 256;
const MAX_RECORD_BYTES: usize = 1024 * 1024;
const MAX_READ_BYTES: usize = 32 * 1024 * 1024;

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new().route(
        "/api/v1/projects/{project}/tasks/{task}/changes",
        get(changes),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangesQuery {
    run: Option<String>,
}

#[derive(Serialize)]
struct FileSummary {
    path: String,
    changes: BTreeSet<&'static str>,
    completed_operations: usize,
    unconfirmed_operations: usize,
    additions: Option<u64>,
    deletions: Option<u64>,
    latest_activity_id: String,
    latest_run_id: String,
    latest_turn_id: String,
    latest_detail_id: Option<String>,
}

async fn changes(
    State(manager): State<Arc<Projects>>,
    Path((project, task)): Path<(String, String)>,
    Query(query): Query<ChangesQuery>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&task)?;
    if let Some(run) = &query.run {
        crate::dto::identity(run)?;
    }
    let controller = manager.project(&project)?;
    let task_id = TaskId::new(task.clone()).map_err(|_| ApiError::invalid())?;
    let (private, runs) = controller
        .inspect(move |owner| {
            let view = owner.application.task(&task_id)?;
            Ok((
                owner.private_state().to_owned(),
                view.task
                    .runs()
                    .iter()
                    .map(|run| run.id.as_str().to_owned())
                    .collect::<BTreeSet<_>>(),
            ))
        })
        .await?;
    if query.run.as_ref().is_some_and(|run| !runs.contains(run)) {
        return Err(ApiError::not_found());
    }
    controller.prepare_evidence(move || {
        let database = read_private_database(&private, "collaboration.sqlite")?.ok_or_else(ApiError::storage)?;
        let transaction = database.unchecked_transaction().map_err(|_| ApiError::storage())?;
        let stored: String = transaction.query_row("SELECT project FROM lab_state WHERE singleton=1", [], |row| row.get(0)).map_err(|_| ApiError::storage())?;
        if stored != project { return Err(ApiError::forbidden()) }
        let mut statement = transaction.prepare("SELECT length(record),record FROM activities WHERE task=?1 AND (?2 IS NULL OR run=?2) AND json_array_length(record,'$.files')>0 ORDER BY ord DESC LIMIT ?3").map_err(|_| ApiError::storage())?;
        let mut rows = statement.query(params![task, query.run, MAX_OPERATIONS + 1]).map_err(|_| ApiError::storage())?;
        let mut files = BTreeMap::<String, FileSummary>::new();
        let mut examined = 0;
        let mut withheld = 0;
        let mut bytes = 0;
        let mut truncated = false;
        let started = Instant::now();
        while let Some(row) = rows.next().map_err(|_| ApiError::storage())? {
            if examined >= MAX_OPERATIONS || started.elapsed() >= Duration::from_secs(3) { truncated = true; break }
            let length: usize = row.get(0).map_err(|_| ApiError::storage())?;
            if length > MAX_RECORD_BYTES || bytes + length > MAX_READ_BYTES { truncated = true; continue }
            let record: String = row.get(1).map_err(|_| ApiError::storage())?;
            bytes += record.len();
            if bytes > MAX_READ_BYTES { truncated = true; break }
            let record: ActivityRecord = serde_json::from_str(&record).map_err(|_| ApiError::storage())?;
            if record.task_id.as_deref() != Some(task.as_str())
                || record.run_id.as_ref().is_none_or(|run| !runs.contains(run))
                || query.run.as_ref().is_some_and(|run| record.run_id.as_ref() != Some(run))
            { return Err(ApiError::forbidden()) }
            if record.status == ActivityStatus::Declined { continue }
            examined += 1;
            let completed = record.status == ActivityStatus::Completed;
            for file in record.files {
                let Some(path) = file.path.filter(|_| !file.hidden) else { withheld += 1; continue };
                if !files.contains_key(&path) && files.len() >= MAX_FILES { truncated = true; continue }
                let summary = files.entry(path.clone()).or_insert_with(|| FileSummary {
                    path, changes: BTreeSet::new(), completed_operations: 0, unconfirmed_operations: 0,
                    additions: Some(0), deletions: Some(0),
                    latest_activity_id: record.id.clone(), latest_run_id: record.run_id.clone().unwrap_or_default(), latest_turn_id: record.turn_id.clone(),
                    latest_detail_id: file.detail_id.clone().filter(|id| record.details.iter().any(|detail| detail.id == *id && detail.kind == ActivityDetailKind::Diff)),
                });
                summary.changes.insert(match file.change { FileChangeKind::Added => "added", FileChangeKind::Modified => "modified", FileChangeKind::Deleted => "deleted", FileChangeKind::Renamed => "renamed", FileChangeKind::Unknown => "unknown" });
                if completed {
                    summary.completed_operations += 1;
                    summary.additions = summary.additions.zip(file.additions).map(|(total, next)| total + u64::from(next));
                    summary.deletions = summary.deletions.zip(file.deletions).map(|(total, next)| total + u64::from(next));
                } else { summary.unconfirmed_operations += 1; }
            }
        }
        for file in files.values_mut().filter(|file| file.completed_operations == 0) { file.additions = None; file.deletions = None; }
        drop(rows); drop(statement);
        transaction.commit().map_err(|_| ApiError::storage())?;
        database.verify_paths()?;
        Ok(Json(json!({"task_id":task,"run_id":query.run,"items":files.into_values().collect::<Vec<_>>(),"examined_operations":examined,"withheld_change_records":withheld,"truncated":truncated})))
    }).await
}
