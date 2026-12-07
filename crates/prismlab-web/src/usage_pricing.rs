//! Per-conversation user prices and optional in-flight reservation amounts.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State},
    routing::get,
};
use prismlab_collaboration::{UsagePricing, UsagePricingView};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{error::ApiError, projects::Projects};

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new().route(
        "/api/v1/projects/{project}/usage-pricing",
        get(read).put(update),
    )
}

fn value(view: UsagePricingView) -> Value {
    json!({"version":view.version.to_string(),"configuration":view.configuration})
}

async fn read(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(|owner| Ok(Json(value(owner.usage_pricing()?))))
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    command_id: String,
    expected_version: String,
    configuration: UsagePricing,
}

async fn update(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(request): Json<Update>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&request.command_id)?;
    let expected = crate::dto::decimal(&request.expected_version)?;
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(value(owner.set_usage_pricing(
                &request.command_id,
                expected,
                request.configuration,
            )?)))
        })
        .await
}
