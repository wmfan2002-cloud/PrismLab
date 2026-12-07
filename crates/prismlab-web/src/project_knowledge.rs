//! Explicit fixed-version conventions belong to the selected conversation.
use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State},
    routing::{get, post},
};
use prismlab_collaboration::{ProjectConventionAdopt, ProjectConventionClear};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{error::ApiError, projects::Projects};

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route("/api/v1/projects/{project}/conventions", get(list))
        .route(
            "/api/v1/projects/{project}/conventions/adoptions",
            post(adopt),
        )
        .route("/api/v1/projects/{project}/conventions/clear", post(clear))
}

async fn list(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(move |owner| Ok(Json(json!(owner.project_conventions()?))))
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Adopt {
    command_id: String,
    material_id: String,
    version: String,
    expected_adopted_version: Option<String>,
    #[serde(default)]
    change_note: String,
}

async fn adopt(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Adopt>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(move |owner| {
            let adoption = owner.adopt_project_convention(
                &body.command_id,
                ProjectConventionAdopt {
                    material_id: body.material_id,
                    version: body.version,
                    expected_adopted_version: body.expected_adopted_version,
                    change_note: body.change_note,
                },
            )?;
            Ok(Json(
                json!({"adoption":adoption,"conventions":owner.project_conventions()?}),
            ))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Clear {
    command_id: String,
    material_id: String,
    expected_adopted_version: String,
    #[serde(default)]
    change_note: String,
}

async fn clear(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Clear>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(move |owner| {
            owner.clear_project_convention(
                &body.command_id,
                ProjectConventionClear {
                    material_id: body.material_id,
                    expected_adopted_version: body.expected_adopted_version,
                    change_note: body.change_note,
                },
            )?;
            Ok(Json(
                json!({"cleared":true,"conventions":owner.project_conventions()?}),
            ))
        })
        .await
}
