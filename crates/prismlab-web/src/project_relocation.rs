//! Explicit rebinding of a closed Project whose original workspace is absent.
//! Host publication is outside the short registry/open gate; its durable intent
//! keeps subsequent opens blocked until the original command is resolved.

use std::{path::PathBuf, sync::Arc};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::{get, post},
};
use prismlab_collaboration::{ProjectRelocationStatus, ProjectRelocationView};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{error::ApiError, projects::Projects};

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route(
            "/api/v1/projects/{project}/relocation",
            get(read).post(confirm),
        )
        .route(
            "/api/v1/projects/{project}/relocation/preview",
            post(preview),
        )
        .route("/api/v1/projects/{project}/relocation/undo", post(undo))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadQuery {
    command: Option<String>,
}

async fn read(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Query(query): Query<ReadQuery>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&project)?;
    if let Some(command) = &query.command {
        crate::dto::identity(command)?;
    }
    tokio::task::spawn_blocking(move || {
        let (pending, actual_pending) = {
            let registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
            let pending = registry.pending_relocation(&project)?;
            let view = query
                .command
                .as_deref()
                .map(|command| registry.relocation(&project, command))
                .transpose()?
                .or_else(|| pending.clone());
            (view, pending.is_some())
        };
        let eligible = if actual_pending {
            Err(prismlab_collaboration::CollaborationError::ProjectRelocationPending.into())
        } else {
            manager
                .with_closed_project(&project, |registry| {
                    Ok(registry.relocation_candidate(&project)?)
                })
                .and_then(|candidate| candidate.check_eligible().map_err(ApiError::from))
        };
        let blocker = eligible
            .err()
            .map(|error| json!({"code":error.code,"message":error.message}));
        Ok(Json(
            json!({"pending":pending,"available":blocker.is_none(),"blocker":blocker}),
        ))
    })
    .await
    .map_err(|_| ApiError::storage())?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    new_workspace: PathBuf,
}

async fn preview(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(request): Json<Preview>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&project)?;
    if !request.new_workspace.is_absolute() {
        return Err(ApiError::invalid());
    }
    tokio::task::spawn_blocking(move || {
        let candidate = manager.with_closed_project(&project, |registry| {
            Ok(registry.relocation_candidate(&project)?)
        })?;
        let draft = candidate.preview(&request.new_workspace)?;
        let preview = manager.with_closed_project(&project, |registry| {
            Ok(registry.save_relocation_preview(draft)?)
        })?;
        Ok(Json(json!(preview)))
    })
    .await
    .map_err(|_| ApiError::storage())?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm {
    command_id: String,
    token: String,
}

async fn confirm(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(request): Json<Confirm>,
) -> Result<Json<ProjectRelocationView>, ApiError> {
    crate::dto::identity(&project)?;
    crate::dto::identity(&request.command_id)?;
    crate::dto::identity(&request.token)?;
    tokio::task::spawn_blocking(move || {
        let operation = manager.with_closed_project(&project, |registry| {
            Ok(registry.prepare_relocation(&project, &request.command_id, &request.token)?)
        })?;
        match operation.status() {
            ProjectRelocationStatus::Completed | ProjectRelocationStatus::RolledBack => {
                return Ok(Json(operation.view()));
            }
            ProjectRelocationStatus::RollingBack => {
                return Err(
                    prismlab_collaboration::CollaborationError::ProjectRelocationPending.into(),
                );
            }
            ProjectRelocationStatus::Prepared => {}
        }
        let mut guard = operation.lock_bindings()?;
        manager.with_closed_project(&project, |registry| {
            Ok(registry.authorize_relocation_publication(&operation, &mut guard)?)
        })?;
        guard.commit_bindings()?;
        let view = manager.with_closed_project(&project, |registry| {
            Ok(registry.finalize_relocation(&operation, &guard)?)
        })?;
        Ok(Json(view))
    })
    .await
    .map_err(|_| ApiError::storage())?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Undo {
    command_id: String,
}

async fn undo(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(request): Json<Undo>,
) -> Result<Json<ProjectRelocationView>, ApiError> {
    crate::dto::identity(&project)?;
    crate::dto::identity(&request.command_id)?;
    tokio::task::spawn_blocking(move || {
        let operation = manager.with_closed_project(&project, |registry| {
            Ok(registry.relocation_operation(&project, &request.command_id)?)
        })?;
        if operation.status() == ProjectRelocationStatus::RolledBack {
            return Ok(Json(operation.view()));
        }
        let mut guard = operation.lock_bindings()?;
        let operation = manager.with_closed_project(&project, |registry| {
            Ok(registry.begin_relocation_undo(&project, &request.command_id, &mut guard)?)
        })?;
        if operation.status() == ProjectRelocationStatus::RolledBack {
            return Ok(Json(operation.view()));
        }
        guard.undo_bindings()?;
        let view = manager.with_closed_project(&project, |registry| {
            Ok(registry.cancel_relocation(&operation, &guard)?)
        })?;
        Ok(Json(view))
    })
    .await
    .map_err(|_| ApiError::storage())?
}
