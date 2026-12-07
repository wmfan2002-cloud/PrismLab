//! Saved material discussions use the original Project/Conversation owner.
//! Exact excerpt resolution is performed outside that owner's control lock.
use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    routing::{get, post},
};
use prismlab_collaboration::{
    CollaborationError, MaterialCommentAnchor, MaterialCommentCreate, MaterialCommentReply,
    MaterialCommentSetStatus, MaterialCommentStatus,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{error::ApiError, message_references, projects::Projects};

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route(
            "/api/v1/projects/{project}/material-comments",
            get(list).post(create),
        )
        .route(
            "/api/v1/projects/{project}/material-comments/open",
            get(pending),
        )
        .route(
            "/api/v1/projects/{project}/material-comments/{thread}",
            get(read),
        )
        .route(
            "/api/v1/projects/{project}/material-comment-replies",
            post(reply),
        )
        .route(
            "/api/v1/projects/{project}/material-comment-status",
            post(set_status),
        )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListQuery {
    material_id: String,
    version: String,
    after: Option<String>,
    limit: Option<usize>,
}

async fn list(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let project = path.map_err(|_| ApiError::invalid())?.0;
    let query = query.map_err(|_| ApiError::invalid())?.0;
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(owner.material_comments(
                &query.material_id,
                &query.version,
                query.after.as_deref(),
                query.limit.unwrap_or(20)
            )?)))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PendingQuery {
    after: Option<String>,
    limit: Option<usize>,
}

async fn pending(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<PendingQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let project = path.map_err(|_| ApiError::invalid())?.0;
    let query = query.map_err(|_| ApiError::invalid())?.0;
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(owner.material_comment_pending(
                query.after.as_deref(),
                query.limit.unwrap_or(20)
            )?)))
        })
        .await
}

async fn read(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let (project, thread) = path.map_err(|_| ApiError::invalid())?.0;
    manager
        .project(&project)?
        .inspect(move |owner| Ok(Json(json!(owner.material_comment(&thread)?))))
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    command_id: String,
    anchor: MaterialCommentAnchor,
    text: String,
}

async fn create(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Json<Create>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let project = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    let controller = manager.project(&project)?;
    let mut preparation = controller
        .inspect(move |owner| {
            Ok(owner.prepare_material_comment(
                &body.command_id,
                MaterialCommentCreate {
                    anchor: body.anchor,
                    text: body.text,
                },
            )?)
        })
        .await?;
    let reference = preparation.reference().cloned();
    let excerpt = match (preparation.take_read_plan(), reference) {
        (Some(plan), Some(reference)) => {
            Some(message_references::resolve_plan(&controller, plan, reference).await?)
        }
        // Replays have no read plan, including a previously saved excerpt.
        (None, _) => None,
        _ => return Err(CollaborationError::CorruptStore.into()),
    };
    controller
        .inspect(move |owner| {
            Ok(Json(json!(
                owner.finish_material_comment(preparation, excerpt)?
            )))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    command_id: String,
    thread_id: String,
    expected_version: String,
    text: String,
    suggest_resolve: bool,
}

async fn reply(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Json<Reply>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let project = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(owner.reply_material_comment(
                &body.command_id,
                MaterialCommentReply {
                    thread_id: body.thread_id,
                    expected_version: body.expected_version,
                    text: body.text,
                    suggest_resolve: body.suggest_resolve
                }
            )?)))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetStatus {
    command_id: String,
    thread_id: String,
    expected_version: String,
    status: MaterialCommentStatus,
    note: String,
}

async fn set_status(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Json<SetStatus>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let project = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(owner.set_material_comment_status(
                &body.command_id,
                MaterialCommentSetStatus {
                    thread_id: body.thread_id,
                    expected_version: body.expected_version,
                    status: body.status,
                    note: body.note
                }
            )?)))
        })
        .await
}
