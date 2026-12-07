//! Authenticated, conversation-scoped observations of the current coordinator
//! or an exact Task/Run. A GET neither starts a native owner nor sends input.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State},
    routing::get,
};
use prismlab_collaboration::{ProcessResourceBinding, ProcessResourceScope};
use prismlab_runtime::process::ProcessResourceReading;
use serde::Serialize;

use crate::{error::ApiError, projects::Projects};

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route(
            "/api/v1/projects/{project}/process-resources",
            get(coordinator),
        )
        .route(
            "/api/v1/projects/{project}/tasks/{task}/runs/{run}/process-resources",
            get(run),
        )
}

#[derive(Serialize)]
struct ResourceResponse {
    #[serde(flatten)]
    binding: ProcessResourceBinding,
    observation_current: bool,
    reading: Option<ProcessResourceReading>,
}

async fn coordinator(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<ResourceResponse>, ApiError> {
    observe(manager, project, ProcessResourceScope::Coordinator).await
}

async fn run(
    State(manager): State<Arc<Projects>>,
    Path((project, task, run)): Path<(String, String, String)>,
) -> Result<Json<ResourceResponse>, ApiError> {
    crate::dto::identity(&task)?;
    crate::dto::identity(&run)?;
    observe(
        manager,
        project,
        ProcessResourceScope::Run {
            task_id: task,
            run_id: run,
        },
    )
    .await
}

async fn observe(
    manager: Arc<Projects>,
    project: String,
    scope: ProcessResourceScope,
) -> Result<Json<ResourceResponse>, ApiError> {
    let controller = manager.project(&project)?;
    let target = scope.clone();
    let frozen = controller
        .inspect(move |owner| Ok(owner.process_resource_binding(target)?))
        .await?;
    let Some(owned) = frozen.owned.clone() else {
        return Ok(Json(ResourceResponse {
            binding: frozen,
            observation_current: true,
            reading: None,
        }));
    };
    // OS process enumeration and CPU/RSS reads run on the existing bounded
    // evidence worker, not while the collaboration mutex is held.
    let reading = controller
        .prepare_evidence(move || Ok(owned.sample()))
        .await?;
    let current = controller
        .inspect(move |owner| Ok(owner.process_resource_binding(scope)?))
        .await?;
    let observation_current = frozen.same_owner(&current);
    Ok(Json(ResourceResponse {
        binding: current,
        observation_current,
        reading: observation_current.then_some(reading),
    }))
}
