//! Authenticated reads of passive quota evidence for one existing native scope.

use crate::{error::ApiError, projects::Projects};
use axum::{
    Json, Router,
    extract::{Path, State},
    routing::get,
};
use prismlab_collaboration::{NativeQuotaView, ProcessResourceScope};
use std::sync::Arc;

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route("/api/v1/projects/{project}/native-quota", get(coordinator))
        .route(
            "/api/v1/projects/{project}/tasks/{task}/runs/{run}/native-quota",
            get(run),
        )
}

async fn coordinator(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<NativeQuotaView>, ApiError> {
    read(manager, project, ProcessResourceScope::Coordinator).await
}

async fn run(
    State(manager): State<Arc<Projects>>,
    Path((project, task, run)): Path<(String, String, String)>,
) -> Result<Json<NativeQuotaView>, ApiError> {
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
) -> Result<Json<NativeQuotaView>, ApiError> {
    manager
        .project(&project)?
        .inspect(move |owner| Ok(Json(owner.native_quota(scope)?)))
        .await
}
