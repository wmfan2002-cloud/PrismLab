//! Conversation-scoped reads of already-persisted native background facts.
//! Opening this endpoint never starts a native process or sends model input.

use crate::{error::ApiError, projects::Projects};
use axum::{
    Json, Router,
    extract::{Path, State},
    routing::get,
};
use prismlab_collaboration::{NativeBackgroundView, ProcessResourceScope};
use std::sync::Arc;

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route(
            "/api/v1/projects/{project}/native-background",
            get(coordinator),
        )
        .route(
            "/api/v1/projects/{project}/tasks/{task}/runs/{run}/native-background",
            get(run),
        )
}

async fn coordinator(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<NativeBackgroundView>, ApiError> {
    read(manager, project, ProcessResourceScope::Coordinator).await
}

async fn run(
    State(manager): State<Arc<Projects>>,
    Path((project, task, run)): Path<(String, String, String)>,
) -> Result<Json<NativeBackgroundView>, ApiError> {
    crate::dto::identity(&task)?;
    crate::dto::identity(&run)?;
    read(
        manager,
        project,
        ProcessResourceScope::Run {
            task_id: task,
            run_id: run,
        },
    )
    .await
}

async fn read(
    manager: Arc<Projects>,
    project: String,
    scope: ProcessResourceScope,
) -> Result<Json<NativeBackgroundView>, ApiError> {
    manager
        .project(&project)?
        .inspect(move |owner| Ok(Json(owner.native_background(scope)?)))
        .await
}
