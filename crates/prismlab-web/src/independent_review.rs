//! Explicit advisory reviews live in the selected Project/Conversation.
use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    routing::{get, post},
};
use prismlab_application::DispatchRuleRef;
use prismlab_collaboration::{IndependentReviewRequestWrite, IndependentReviewSettingWrite};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{dto, error::ApiError, projects::Projects};

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route(
            "/api/v1/projects/{project}/tasks/{task}/independent-review",
            get(list),
        )
        .route(
            "/api/v1/projects/{project}/tasks/{task}/independent-review/settings",
            post(settings),
        )
        .route(
            "/api/v1/projects/{project}/tasks/{task}/independent-review/requests",
            post(request),
        )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListQuery {
    after: Option<String>,
}
async fn list(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String)>, PathRejection>,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let (project, task) = path.map_err(|_| ApiError::invalid())?.0;
    dto::identity(&task)?;
    let query = query.map_err(|_| ApiError::invalid())?.0;
    if let Some(after) = &query.after {
        dto::identity(after)?;
    }
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(
                owner.independent_reviews(&task, query.after.as_deref())?
            )))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingInput {
    command_id: String,
    expected_task_version: String,
    expected_setting_version: String,
    enabled: bool,
    reviewer_instance_id: Option<String>,
    #[serde(default)]
    change_note: String,
}
async fn settings(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String)>, PathRejection>,
    body: Result<Json<SettingInput>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (project, task) = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    dto::identity(&task)?;
    dto::identity(&body.command_id)?;
    manager.project(&project)?.inspect(move |owner| {
        let setting = owner.set_independent_review(&body.command_id, IndependentReviewSettingWrite { task_id: task.clone(), expected_task_version: body.expected_task_version, expected_setting_version: body.expected_setting_version, enabled: body.enabled, reviewer_instance_id: body.reviewer_instance_id, change_note: body.change_note })?;
        Ok(Json(json!({"command_id":body.command_id,"setting":setting,"reviews":owner.independent_reviews(&task, None)?})))
    }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestInput {
    command_id: String,
    expected_task_version: String,
    expected_setting_version: String,
    revision: u32,
    submission_id: String,
    #[serde(default)]
    rule_ref: Option<DispatchRuleRef>,
    #[serde(default)]
    rule_exception: bool,
}
async fn request(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String)>, PathRejection>,
    body: Result<Json<RequestInput>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (project, task) = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    dto::identity(&task)?;
    dto::identity(&body.command_id)?;
    dto::identity(&body.submission_id)?;
    manager.project(&project)?.inspect(move |owner| {
        let item = owner.request_independent_review(&body.command_id, IndependentReviewRequestWrite { task_id: task.clone(), expected_task_version: body.expected_task_version, expected_setting_version: body.expected_setting_version, revision: body.revision, submission_id: body.submission_id, rule_ref: body.rule_ref, rule_exception: body.rule_exception })?;
        Ok(Json(json!({"command_id":body.command_id,"item":item,"reviews":owner.independent_reviews(&task, None)?})))
    }).await
}
