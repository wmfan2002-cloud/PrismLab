//! Resource definitions share AgentConfig's authenticated, private storage.
//! These routes never write Agent files or load tools into a running session.

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post, put},
};
use prismlab_host::{
    agent_config::{
        AgentConfigError,
        resources::{
            ResourceDefinitionView, ResourceInput, ResourceRouting, ResourceView,
            local::{LocalResourceImport, local_resources},
        },
    },
    builtin_resources::builtin_resources,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Context, agent_error, decimal, invalid, view};
use crate::error::ApiError;

pub(super) fn routes() -> Router<Context> {
    Router::new()
        .merge(extensions::routes())
        .route("/resources", get(list))
        .route("/resources/local", get(local))
        .route("/resources/local/preview", post(preview_local))
        .route("/resources/local/import", post(import_local))
        .route("/resources/builtin", get(builtin))
        .route("/resources/builtin/skills/{id}", get(builtin_skill))
        .route("/resources/on-demand", get(on_demand))
        .route("/resources/routing", get(routing).put(route_native))
        .route("/resources/routing/batch", put(route_batch))
        .route("/resources/routing/{id}", put(route_resource))
        .route("/resources/{id}/check", post(check_mcp))
        .route("/resources/operations/{command}", get(operation))
        .route(
            "/resources/{id}",
            put(save).layer(DefaultBodyLimit::max(4 * 1024 * 1024)),
        )
        .route("/resources/{id}/delete", post(remove))
}

mod extensions;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    command_id: String,
    expected_version: String,
    definition: ResourceInput,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remove {
    command_id: String,
    expected_version: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalPreview {
    local_id: String,
    resource_id: String,
    name: String,
}

fn render_builtin(choices: ResourceRouting, saved: &[ResourceView]) -> Value {
    let catalog = builtin_resources();
    let skills = catalog
        .skills
        .iter()
        .map(|skill| {
            let mut value = json!(skill);
            value["offered"] = json!(!choices.skills_off.contains(&skill.id));
            value
        })
        .collect::<Vec<_>>();
    let mcp = catalog
        .mcp
        .iter()
        .map(|server| {
            let saved = saved.iter().find(|resource| {
                matches!(
                    &resource.definition,
                    ResourceDefinitionView::Mcp { name, .. }
                        if name.eq_ignore_ascii_case(&server.name)
                )
            });
            let mut value = json!(server);
            value["saved_resource_id"] = json!(saved.map(|resource| &resource.resource_id));
            value["allowed"] =
                json!(saved.is_some_and(|resource| {
                    choices.mcp_allowed.contains(&resource.resource_id)
                }));
            value
        })
        .collect::<Vec<_>>();
    json!({"skills": skills, "mcp": mcp, "routing": choices})
}

/// What ships with PrismLab, with the user's on-demand choices: whether each
/// Skill is offered to Agents, and for each MCP template whether a saved
/// definition of that name exists and is allowed.
/// When `--agent-config-root` was not supplied (`NotConfigured`), serves the
/// compiled-in catalog with empty saved-library markers instead of 503.
async fn builtin(State(context): State<Context>) -> Result<Json<Value>, ApiError> {
    if matches!(
        context.readiness(),
        Err(super::AvailabilityError::NotConfigured)
    ) {
        return Ok(Json(render_builtin(ResourceRouting::default(), &[])));
    }
    context
        .inspect(|state| {
            let choices = state.channels.resource_routing().map_err(resource_error)?;
            let saved = state.channels.resources().map_err(resource_error)?;
            Ok(Json(render_builtin(choices, &saved)))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SkillFileQuery {
    #[serde(default)]
    file: Option<String>,
}

/// One file of a built-in Skill, for reading it before offering it.
async fn builtin_skill(
    path: super::AgentPath,
    Query(query): Query<SkillFileQuery>,
) -> Result<Json<Value>, ApiError> {
    let id = super::path(path)?;
    let file = query.file.unwrap_or_else(|| "SKILL.md".into());
    let skill = builtin_resources()
        .skill(&id)
        .ok_or_else(|| agent_error(AgentConfigError::NotFound))?;
    let text = skill
        .text(&file)
        .ok_or_else(|| agent_error(AgentConfigError::NotFound))?;
    Ok(Json(
        json!({"id": id, "name": skill.name, "file": file, "text": text}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OnDemandQuery {
    #[serde(default)]
    query: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    /// A task brief: answers with what Lab would name for it on its own.
    #[serde(default)]
    brief: Option<String>,
}

/// Exactly what an Agent gets from the on-demand index: the entries offered
/// now, the answer to a search, or the entries Lab would name for a brief.
async fn on_demand(
    State(context): State<Context>,
    Query(query): Query<OnDemandQuery>,
) -> Result<Json<Value>, ApiError> {
    if query
        .kind
        .as_deref()
        .is_some_and(|kind| !matches!(kind, "skill" | "mcp"))
    {
        return Err(invalid());
    }
    context
        .inspect(move |state| {
            let entries = crate::library::checked_index(Some(&state.channels))?;
            Ok(Json(match (&query.brief, &query.query) {
                (Some(brief), _) => json!({
                    "suggested": prismlab_collaboration::suggest_library(entries, brief),
                }),
                (None, Some(_)) => prismlab_collaboration::search_library(
                    entries,
                    query.query.as_deref(),
                    query.kind.as_deref(),
                ),
                (None, None) => json!({
                    "items": entries
                        .into_iter()
                        .filter(|entry| query.kind.as_deref().is_none_or(|kind| entry.kind == kind))
                        .collect::<Vec<_>>(),
                }),
            }))
        })
        .await
}

async fn routing(State(context): State<Context>) -> Result<Json<Value>, ApiError> {
    context
        .inspect(|state| view(state.channels.resource_routing().map_err(resource_error)?))
        .await
}

/// Starts or reaches a saved MCP server once, at the user's request, and
/// reports the tools it offers. This runs the saved command or contacts the
/// saved address; it is the same start an Agent's first use would cause.
async fn check_mcp(
    State(context): State<Context>,
    path: super::AgentPath,
) -> Result<Json<Value>, ApiError> {
    let id = super::path(path)?;
    let hub = context
        .projects
        .get()
        .map(|projects| projects.mcp.clone())
        .ok_or_else(|| agent_error(AgentConfigError::Busy))?;
    let launch = context
        .inspect(move |state| state.channels.mcp_for_check(&id).map_err(resource_error))
        .await?;
    let checked = tokio::task::spawn_blocking(move || {
        hub.tools(
            &launch,
            &std::env::temp_dir(),
            std::time::Duration::from_secs(50),
        )
    })
    .await
    .map_err(|_| agent_error(AgentConfigError::StorageUnavailable))?;
    Ok(Json(match checked {
        Ok(tools) => json!({
            "ok": true,
            "tools": tools
                .iter()
                .map(|tool| json!({"name": tool.name, "description": tool.description.chars().take(200).collect::<String>()}))
                .collect::<Vec<_>>(),
        }),
        Err(failure) => json!({
            "ok": false,
            "starting": failure == prismlab_host::mcp_client::McpFailure::Starting,
            "reason": failure.to_string(),
        }),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteNative {
    /// Lab sessions start without the Agent's own MCP servers.
    native_mcp_on_demand: Option<bool>,
    /// Automatically select and inject enabled Skills for new tasks.
    skills_auto_routing: Option<bool>,
}

async fn route_native(
    State(context): State<Context>,
    body: Result<Json<RouteNative>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(body) = body.map_err(|_| invalid_routing_input())?;
    if body.native_mcp_on_demand.is_none() && body.skills_auto_routing.is_none() {
        return Err(invalid_routing_input());
    }
    context
        .inspect(move |state| {
            view(
                state
                    .channels
                    .set_global_routing_policy(body.native_mcp_on_demand, body.skills_auto_routing)
                    .map_err(resource_error)?,
            )
        })
        .await
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum RoutingKind {
    Skill,
    Mcp,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum RoutingAction {
    Enable,
    Disable,
    ResetDefaults,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteBatch {
    kind: RoutingKind,
    action: RoutingAction,
    /// Used by enable/disable; reset_defaults restores the whole Skill policy.
    #[serde(default)]
    ids: Vec<String>,
}

fn invalid_routing_input() -> ApiError {
    ApiError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid_input",
        message: "资源路由请求格式或字段不符合要求。",
    }
}

async fn route_batch(
    State(context): State<Context>,
    body: Result<Json<RouteBatch>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(body) = body.map_err(|_| invalid_routing_input())?;
    // Reset is the whole Skill policy, never a group update or an MCP reset.
    if matches!(body.action, RoutingAction::ResetDefaults)
        && !matches!(body.kind, RoutingKind::Skill)
    {
        return Err(invalid_routing_input());
    }
    context
        .inspect(move |state| {
            let result = match (body.kind, body.action) {
                (RoutingKind::Skill, RoutingAction::ResetDefaults) => {
                    state.channels.reset_skills_routing_defaults()
                }
                (RoutingKind::Skill, action) => state
                    .channels
                    .batch_route_skills(&body.ids, matches!(action, RoutingAction::Enable)),
                (RoutingKind::Mcp, action) => state
                    .channels
                    .batch_route_mcp(&body.ids, matches!(action, RoutingAction::Enable)),
            };
            view(result.map_err(|error| {
                if error == AgentConfigError::ConfirmationRequired {
                    ApiError {
                        status: StatusCode::FORBIDDEN,
                        code: "confirmation_required",
                        message: "所选 Skill 含待安全审查的导入项，请逐项确认启用后重试；本批未更改路由。",
                    }
                } else {
                    resource_error(error)
                }
            })?)
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RouteResource {
    /// `skill`: offered to Agents or not. `mcp`: a saved definition Agents
    /// may call through the Lab or not.
    kind: String,
    enabled: bool,
}

async fn route_resource(
    State(context): State<Context>,
    path: super::AgentPath,
    body: Result<Json<RouteResource>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = super::path(path)?;
    let Json(body) = body.map_err(|_| invalid())?;
    context
        .inspect(move |state| {
            view(
                match body.kind.as_str() {
                    "skill" => state.channels.offer_skill_on_demand(&id, body.enabled),
                    "mcp" => state.channels.allow_mcp_on_demand(&id, body.enabled),
                    _ => return Err(invalid()),
                }
                .map_err(resource_error)?,
            )
        })
        .await
}

async fn local(State(context): State<Context>) -> Result<Json<Value>, ApiError> {
    context
        .inspect_unlocked(|state| view(local_resources(&state.catalog, &state.environment())))
        .await
}

async fn preview_local(
    State(context): State<Context>,
    body: Result<Json<LocalPreview>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(body) = body.map_err(|_| invalid())?;
    context
        .inspect(move |state| {
            view(
                state
                    .channels
                    .preview_local_resource(
                        &state.catalog,
                        &state.environment(),
                        &body.local_id,
                        &body.resource_id,
                        &body.name,
                    )
                    .map_err(resource_error)?,
            )
        })
        .await
}

async fn import_local(
    State(context): State<Context>,
    body: Result<Json<LocalResourceImport>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let Json(body) = body.map_err(|_| invalid())?;
    context
        .inspect(move |state| {
            view(
                state
                    .channels
                    .import_local_resource(&state.catalog, &state.environment(), body)
                    .map_err(resource_error)?,
            )
        })
        .await
}

fn resource_error(error: AgentConfigError) -> ApiError {
    if error == AgentConfigError::InvalidInput("资源库内容已达到容量限制。") {
        return ApiError {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            code: "resource_capacity",
            message: "资源库内容已达到 4 MiB 容量限制。请精简提示词正文或移除不再需要的资源后重试。",
        };
    }
    if error == AgentConfigError::InvalidInput("已有同类型同名资源。") {
        return ApiError {
            status: StatusCode::CONFLICT,
            code: "duplicate_resource",
            message: "资源库已有同类型同名资源，请修改名称后保存。",
        };
    }
    agent_error(error)
}

async fn list(State(context): State<Context>) -> Result<Json<Value>, ApiError> {
    context
        .inspect(|state| {
            view(json!({"items": state.channels.resources().map_err(resource_error)?}))
        })
        .await
}

async fn save(
    State(context): State<Context>,
    path: super::AgentPath,
    body: Result<Json<Save>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = super::path(path)?;
    let Json(body) = body.map_err(|_| invalid())?;
    let expected = decimal(&body.expected_version)?;
    context
        .inspect(move |state| {
            view(
                state
                    .channels
                    .put_resource(&body.command_id, &id, expected, body.definition)
                    .map_err(resource_error)?,
            )
        })
        .await
}

async fn remove(
    State(context): State<Context>,
    path: super::AgentPath,
    body: Result<Json<Remove>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = super::path(path)?;
    let Json(body) = body.map_err(|_| invalid())?;
    let expected = decimal(&body.expected_version)?;
    context
        .inspect(move |state| {
            view(
                state
                    .channels
                    .delete_resource(&body.command_id, &id, expected)
                    .map_err(resource_error)?,
            )
        })
        .await
}

async fn operation(
    State(context): State<Context>,
    Path(command): Path<String>,
) -> Result<Json<Value>, ApiError> {
    context
        .inspect(move |state| {
            view(
                state
                    .channels
                    .resource_operation(&command)
                    .map_err(resource_error)?,
            )
        })
        .await
}

#[cfg(test)]
mod tests;
