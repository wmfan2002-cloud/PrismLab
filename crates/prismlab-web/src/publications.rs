use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    response::Response,
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{error::ApiError, projects::Projects};

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route("/api/v1/projects/{project}/published-materials", get(list))
        .route(
            "/api/v1/projects/{project}/published-materials/{publication}",
            get(detail),
        )
        .route(
            "/api/v1/projects/{project}/published-materials/{publication}/content",
            get(content),
        )
        .route(
            "/api/v1/projects/{project}/materials/{material}/publish",
            post(publish),
        )
        .route("/api/v1/projects/{project}/material-imports", post(import))
}

async fn list(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({"items":manager.registry.lock().map_err(|_| ApiError::storage())?.published_materials(&project)?}),
    ))
}

async fn detail(
    State(manager): State<Arc<Projects>>,
    Path((project, publication)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!(
        manager
            .registry
            .lock()
            .map_err(|_| ApiError::storage())?
            .published_material(&project, &publication)?
    )))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContentQuery {
    #[serde(default, rename = "download")]
    _download: bool,
}

async fn content(
    State(manager): State<Arc<Projects>>,
    Path((project, publication)): Path<(String, String)>,
    Query(_query): Query<ContentQuery>,
) -> Result<Response, ApiError> {
    let bytes = manager
        .registry
        .lock()
        .map_err(|_| ApiError::storage())?
        .published_material_content(&project, &publication)?;
    crate::materials::content_response(bytes)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publish {
    command_id: String,
    version: String,
}

async fn publish(
    State(manager): State<Arc<Projects>>,
    Path((project, material)): Path<(String, String)>,
    Json(body): Json<Publish>,
) -> Result<Json<Value>, ApiError> {
    let registry = manager.registry.clone();
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(
                registry
                    .lock()
                    .map_err(|_| ApiError::storage())?
                    .publish_material(&body.command_id, owner, &material, &body.version)?
            )))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    command_id: String,
    publication_id: String,
    material_id: String,
}

async fn import(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Import>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(owner.import_registered_material(
                &body.command_id,
                &body.material_id,
                &body.publication_id
            )?)))
        })
        .await
}
