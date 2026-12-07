//! User resource onboarding: OAuth, complete anonymous imports and explicit
//! enablement of a held import. These operations never mutate Agent files.

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Query, State, rejection::JsonRejection},
    routing::{get, post},
};
use prismlab_host::agent_config::resources::{
    SkillBundle,
    oauth::{OAuthPreviewRequest, OAuthStart},
    remote_skill::{RemoteSkillImport, RemoteSkillRequest},
    skill_review::inspect_skill,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::super::{AgentPath, decimal, invalid, path, view};
use super::{Context, resource_error};
use crate::error::ApiError;

pub(super) fn routes() -> Router<Context> {
    Router::new()
        .route("/resources/remote-skills/preview", post(preview_remote))
        .route("/resources/remote-skills/import", post(import_remote))
        .route(
            "/resources/skills/review",
            post(review_skill).layer(DefaultBodyLimit::max(4 * 1024 * 1024)),
        )
        .route("/resources/{id}/skill/file", get(skill_file))
        .route("/resources/{id}/skill/enable", post(enable_skill))
        .route("/resources/{id}/oauth", get(oauth_status))
        .route("/resources/{id}/oauth/preview", post(preview_oauth))
        .route("/resources/{id}/oauth/start", post(start_oauth))
        .route("/resources/{id}/oauth/logout", post(logout_oauth))
}

async fn preview_remote(
    State(context): State<Context>,
    body: Result<Json<RemoteSkillRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(body) = body.map_err(|_| invalid())?;
    context
        .inspect_network(move |state| {
            view(
                state
                    .channels
                    .preview_remote_skill(body)
                    .map_err(resource_error)?,
            )
        })
        .await
}

async fn import_remote(
    State(context): State<Context>,
    body: Result<Json<RemoteSkillImport>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(body) = body.map_err(|_| invalid())?;
    context
        .inspect(move |state| {
            view(
                state
                    .channels
                    .import_remote_skill(body)
                    .map_err(resource_error)?,
            )
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    bundle: SkillBundle,
}

async fn review_skill(body: Result<Json<Review>, JsonRejection>) -> Result<Json<Value>, ApiError> {
    let Json(body) = body.map_err(|_| invalid())?;
    body.bundle.validate().map_err(resource_error)?;
    let findings = inspect_skill(&body.bundle);
    Ok(Json(
        json!({"findings": findings, "held_on_import": !findings.is_empty()}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillFileQuery {
    version: String,
    file: String,
}

async fn skill_file(
    State(context): State<Context>,
    input: AgentPath,
    Query(query): Query<SkillFileQuery>,
) -> Result<Json<Value>, ApiError> {
    let id = path(input)?;
    let version = decimal(&query.version)?;
    context.inspect(move |state| {
        let text = state.channels.saved_skill_file(&id, version, &query.file).map_err(resource_error)?;
        Ok(Json(json!({"resource_id": id, "version": version.to_string(), "file": query.file, "text": text})))
    }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enable {
    expected_version: String,
    confirmed: bool,
}

async fn enable_skill(
    State(context): State<Context>,
    input: AgentPath,
    body: Result<Json<Enable>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = path(input)?;
    let Json(body) = body.map_err(|_| invalid())?;
    let version = decimal(&body.expected_version)?;
    context
        .inspect(move |state| {
            view(
                state
                    .channels
                    .confirm_imported_skill(&id, version, body.confirmed)
                    .map_err(resource_error)?,
            )
        })
        .await
}

async fn oauth_status(
    State(context): State<Context>,
    input: AgentPath,
) -> Result<Json<Value>, ApiError> {
    let id = path(input)?;
    context
        .inspect(move |state| {
            view(
                state
                    .channels
                    .mcp_oauth_status(&id)
                    .map_err(resource_error)?,
            )
        })
        .await
}

async fn preview_oauth(
    State(context): State<Context>,
    input: AgentPath,
    body: Result<Json<OAuthPreviewRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = path(input)?;
    let Json(body) = body.map_err(|_| invalid())?;
    context
        .inspect_network(move |state| {
            view(
                state
                    .channels
                    .preview_mcp_oauth(&id, body)
                    .map_err(resource_error)?,
            )
        })
        .await
}

async fn start_oauth(
    State(context): State<Context>,
    input: AgentPath,
    body: Result<Json<OAuthStart>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = path(input)?;
    let Json(body) = body.map_err(|_| invalid())?;
    let hub = context.projects.get().map(|projects| projects.mcp.clone());
    let status = context
        .inspect_network({
            let id = id.clone();
            move |state| {
                view(
                    state
                        .channels
                        .start_mcp_oauth(&id, body)
                        .map_err(resource_error)?,
                )
            }
        })
        .await?;
    if let Some(hub) = hub {
        hub.forget_resource(&id);
    }
    context.publish_operation(
        "oauth",
        &id,
        status.0["state"].as_str().unwrap_or("unknown"),
    );
    observe_oauth(&context, &id, &status.0);
    Ok(status)
}

/// Only an active browser authorization needs observation: the host owns its
/// callback thread, while this bounded observer forwards its completed state.
fn observe_oauth(context: &Context, id: &str, status: &Value) {
    if status["state"] != "waiting" {
        return;
    }
    let Some(generation) = status["generation"].as_str().map(str::to_owned) else {
        return;
    };
    let Some(projects) = context.projects.get() else {
        return;
    };
    let Ok(configured) = context.get() else {
        return;
    };
    let events = projects.agents.events();
    let observers = context.oauth_observers.clone();
    {
        let Ok(mut active) = observers.lock() else {
            return;
        };
        if active.get(id) == Some(&generation) {
            return;
        }
        active.insert(id.to_owned(), generation.clone());
    }
    let id = id.to_owned();
    tokio::spawn(async move {
        struct Observer {
            active: std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, String>>>,
            id: String,
            generation: String,
        }
        impl Drop for Observer {
            fn drop(&mut self) {
                if let Ok(mut active) = self.active.lock()
                    && active.get(&self.id) == Some(&self.generation)
                {
                    active.remove(&self.id);
                }
            }
        }
        let _observer = Observer {
            active: observers.clone(),
            id: id.clone(),
            generation: generation.clone(),
        };
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(360);
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            if events.is_closed()
                || !observers
                    .lock()
                    .is_ok_and(|active| active.get(&id) == Some(&generation))
            {
                break;
            }
            if tokio::time::Instant::now() >= deadline {
                events.operation("oauth", &id, "status_unavailable");
                break;
            }
            let channels = configured.channels.clone();
            let resource_id = id.clone();
            let status =
                tokio::task::spawn_blocking(move || channels.mcp_oauth_status(&resource_id)).await;
            let Ok(Ok(status)) = status else {
                continue;
            };
            if status.generation.as_deref() != Some(generation.as_str()) {
                break;
            }
            if status.state != "waiting" {
                events.operation("oauth", &id, &status.state);
                break;
            }
        }
    });
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Logout {
    generation: String,
    confirmed: bool,
}

async fn logout_oauth(
    State(context): State<Context>,
    input: AgentPath,
    body: Result<Json<Logout>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = path(input)?;
    let Json(body) = body.map_err(|_| invalid())?;
    let hub = context.projects.get().map(|projects| projects.mcp.clone());
    let status = context
        .inspect({
            let id = id.clone();
            move |state| {
                view(
                    state
                        .channels
                        .logout_mcp_oauth(&id, &body.generation, body.confirmed)
                        .map_err(resource_error)?,
                )
            }
        })
        .await?;
    if let Some(hub) = hub {
        hub.forget_resource(&id);
    }
    if let Ok(mut observers) = context.oauth_observers.lock() {
        observers.remove(&id);
    }
    context.publish_operation(
        "oauth",
        &id,
        status.0["state"].as_str().unwrap_or("unknown"),
    );
    Ok(status)
}
