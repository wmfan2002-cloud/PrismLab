//! User-owned one-check appointments on the exact original Task Run.
use crate::{
    error::ApiError,
    projects::{Projects, snapshot_value},
};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::get,
};
use prismlab_collaboration::ScheduledCheckRequest;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route(
            "/api/v1/projects/{project}/tasks/{task}/checks",
            get(read).post(schedule),
        )
        .route(
            "/api/v1/projects/{project}/tasks/{task}/checks/{check}/cancel",
            axum::routing::post(cancel),
        )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    run: Option<String>,
}
async fn read(
    State(manager): State<Arc<Projects>>,
    Path((project, task)): Path<(String, String)>,
    Query(query): Query<Read>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(
                owner.scheduled_checks(&task, query.run.as_deref())?
            )))
        })
        .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Schedule {
    command_id: String,
    expected_version: String,
    check_id: String,
    run_id: String,
    revision: u32,
    expected_task_version: String,
    due_at_ms: String,
    text: String,
}
async fn schedule(
    State(manager): State<Arc<Projects>>,
    Path((project, task)): Path<(String, String)>,
    Json(body): Json<Schedule>,
) -> Result<Json<Value>, ApiError> {
    let expected = crate::dto::decimal(&body.expected_version)?;
    let request = ScheduledCheckRequest {
        check_id: body.check_id,
        task_id: task,
        run_id: body.run_id,
        revision: body.revision,
        expected_task_version: crate::dto::decimal(&body.expected_task_version)?,
        due_at_ms: crate::dto::decimal(&body.due_at_ms)?,
        text: body.text,
    };
    manager
        .project(&project)?
        .inspect(move |owner| {
            let check = owner.schedule_task_check(&body.command_id, expected, request)?;
            Ok(Json(
                json!({"check":check,"project":snapshot_value(owner)?}),
            ))
        })
        .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cancel {
    command_id: String,
    expected_version: String,
}
async fn cancel(
    State(manager): State<Arc<Projects>>,
    Path((project, task, id)): Path<(String, String, String)>,
    Json(body): Json<Cancel>,
) -> Result<Json<Value>, ApiError> {
    let expected = crate::dto::decimal(&body.expected_version)?;
    manager
        .project(&project)?
        .inspect(move |owner| {
            if !owner
                .scheduled_checks(&task, None)?
                .items
                .iter()
                .any(|record| record.check_id == id)
            {
                return Err(ApiError::not_found());
            }
            let check = owner.cancel_task_check(&body.command_id, expected, &id)?;
            Ok(Json(
                json!({"check":check,"project":snapshot_value(owner)?}),
            ))
        })
        .await
}
