//! Local model metadata. No model request or native session is started.
use crate::{agents::AgentDirectory, error::ApiError, native::profile_choice, projects::Projects};
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::get,
};
use prismlab_collaboration::{AgentInstance, ProjectController, ProjectRegistration};
use prismlab_host::NativeProfileSource;
use prismlab_host::agent_config::native_models::{
    NativeModelChoice, NativeModelChoices, native_model_choices,
};
use prismlab_host::agent_config::{
    AgentConfigService, AgentEntry, AntigravityAuthMode, AntigravityResolvedAuth,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new().route(
        "/api/v1/projects/{project}/agent-models/{runtime}",
        get(models),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelQuery {
    instance: Option<String>,
}

async fn models(
    State(manager): State<Arc<Projects>>,
    Path((project, runtime)): Path<(String, String)>,
    Query(query): Query<ModelQuery>,
) -> Result<Json<Value>, ApiError> {
    let state = manager.project(&project)?;
    let agents = manager.agents.clone();
    tokio::task::spawn_blocking(move || {
        let (workspace, private_root, thinking, native_models, acp_agent) = {
            let owner = state.owned.lock().map_err(|_| ApiError::storage())?;
            let mut thinking = None;
            let mut native_models = None;
            let mut acp_agent = None;
            let private_root = if let Some(id) = query.instance {
                let instance = owner
                    .state()?
                    .instances
                    .remove(&id)
                    .ok_or_else(ApiError::not_found)?;
                if instance.runtime.as_str() != runtime {
                    return Err(ApiError::invalid());
                }
                thinking = owner.instance_reasoning_options(&instance);
                native_models = owner.instance_native_model_options(&instance);
                acp_agent = owner.instance_acp_agent(&instance);
                catalog_root(&owner.runtime_registration(), &instance)?
            } else {
                None
            };
            (
                owner.registration.workspace.clone(),
                private_root,
                thinking,
                native_models,
                acp_agent,
            )
        };
        let entry = agents.entry(&runtime).ok_or_else(ApiError::not_found)?;
        let mut models = configured_models(&agents, entry, &workspace, private_root);
        if let Some(menu) = native_models.as_ref().filter(|menu| menu.selectable) {
            models.items = menu
                .options
                .iter()
                .map(|option| {
                    let previous = models
                        .items
                        .iter()
                        .find(|item| item.id == option.id)
                        .or_else(|| {
                            let mut matches = models.items.iter().filter(|item| {
                                item.wire_model.as_deref() == Some(option.id.as_str())
                            });
                            let first = matches.next()?;
                            matches.next().is_none().then_some(first)
                        });
                    NativeModelChoice {
                        id: option.id.clone(),
                        label: option.label.clone(),
                        source: "native_session",
                        detail: "原生会话当前提供的模型选项".into(),
                        wire_model: previous.and_then(|item| item.wire_model.clone()),
                        thinking: previous.and_then(|item| item.thinking.clone()),
                        metadata: previous.and_then(|item| item.metadata.clone()),
                        controls: previous.and_then(|item| item.controls.clone()),
                    }
                })
                .collect();
            models.default_model = menu.current.clone();
        }
        let mut response = json!({
            "runtime": agents.runtime_view(entry),
            "items": models.items,
            "default_model": models.default_model,
            "default_thinking": models.default_thinking,
            "notices": models.notices,
            "thinking": thinking,
            "native_models":native_models,"acp_agent":acp_agent,
        });
        if let Some(controls) = models.controls {
            response["controls"] = json!(controls);
        }
        Ok(Json(response))
    })
    .await
    .map_err(|_| ApiError::storage())?
}

/// Where the model catalog of `instance` is read: the Lab private root of an
/// isolated Claude Code or Codex source, otherwise the user's own
/// configuration (`None`). Refused when its saved source does not fit its
/// runtime.
pub(crate) fn catalog_root(
    registration: &ProjectRegistration,
    instance: &AgentInstance,
) -> Result<Option<PathBuf>, ApiError> {
    if crate::native::runtime(&instance.runtime).is_none() {
        return Ok(None);
    }
    match profile_choice(instance) {
        Some(choice)
            if Some(choice.selection.runtime) != crate::native::runtime(&instance.runtime) =>
        {
            Err(ApiError::invalid())
        }
        Some(choice) if choice.selection.source != NativeProfileSource::DirectLocal => Ok(Some(
            prismlab_collaboration::profile_directory(registration, instance),
        )),
        None if instance.profile.is_some() => Err(ApiError::invalid()),
        _ => Ok(None),
    }
}

/// Resolves the concrete default model currently configured for `instance`
/// without launching any subprocess: prefers a live native session's reported
/// current model, then falls back to the runtime's local configuration/cache.
pub(crate) fn configured_model_for_instance(
    owner: &ProjectController,
    agents: &AgentDirectory,
    instance: &AgentInstance,
) -> Option<String> {
    configured_model_for_snapshot(
        agents,
        &owner.runtime_registration(),
        instance,
        owner
            .instance_native_model_options(instance)
            .and_then(|menu| menu.current),
    )
}

pub(crate) fn configured_model_for_snapshot(
    agents: &AgentDirectory,
    runtime_registration: &ProjectRegistration,
    instance: &AgentInstance,
    current_model: Option<String>,
) -> Option<String> {
    if let Some(current) = current_model.filter(|model| !model.trim().is_empty()) {
        return Some(current);
    }
    configured_model_for_registration(runtime_registration, agents, instance)
}

/// Disk fallback after callers have captured the live model and released the
/// project controller lock.
pub(crate) fn configured_model_for_registration(
    registration: &ProjectRegistration,
    agents: &AgentDirectory,
    instance: &AgentInstance,
) -> Option<String> {
    let entry = agents.entry(instance.runtime.as_str())?;
    let private_root = catalog_root(registration, instance).ok()?;
    configured_models(agents, entry, &registration.workspace, private_root)
        .default_model
        .filter(|model| !model.trim().is_empty())
}

/// The models `entry`'s own local configuration and cache offer, read from
/// files only: what the model picker lists and what "every configured
/// model" means for the coordinator's per-task choice (`model_choice`).
/// `private_root` replaces the user's Claude Code or Codex configuration
/// directory for an isolated source.
pub(crate) fn configured_models(
    agents: &AgentDirectory,
    entry: &AgentEntry,
    workspace: &std::path::Path,
    private_root: Option<PathBuf>,
) -> NativeModelChoices {
    agents.models_cached(&entry.id, workspace, private_root.as_deref(), || {
        read_configured_models(agents, entry, workspace, private_root.clone())
    })
}

fn read_configured_models(
    agents: &AgentDirectory,
    entry: &AgentEntry,
    workspace: &std::path::Path,
    private_root: Option<PathBuf>,
) -> NativeModelChoices {
    let model_environment = model_environment();
    let mut environment = agents.environment();
    if entry.id == "antigravity" {
        let resolved = match agents.channels().resources() {
            Some(channels) => channels
                .antigravity_auth(&environment)
                .map(|auth| auth.resolved)
                .unwrap_or_else(|_| {
                    AgentConfigService::resolve_antigravity_auth_mode(
                        AntigravityAuthMode::Auto,
                        &environment,
                    )
                }),
            None => AgentConfigService::resolve_antigravity_auth_mode(
                AntigravityAuthMode::Auto,
                &environment,
            ),
        };
        if resolved == AntigravityResolvedAuth::GoogleAccount {
            return NativeModelChoices {
                items: Vec::new(),
                default_model: None,
                default_thinking: None,
                notices: vec![
                    "当前使用官方 Google 账号（OAuth）登录；可用模型将在启动 Antigravity 会话后由账号动态提供。"
                        .into(),
                ],
                controls: None,
            };
        }
    }
    if let Some(root) = private_root {
        let name = if entry.id == "claude" {
            "CLAUDE_CONFIG_DIR"
        } else {
            "CODEX_HOME"
        };
        environment.variables.insert(name.into(), root);
    }
    for name in [
        "CODEBUDDY_PROJECT_CONFIG_DIR",
        "CODEBUDDY_DISABLE_CUSTOM_MODELS_FILE",
        "CODEBUDDY_MODEL",
        "COPILOT_HOME",
        "COPILOT_PROVIDERS_CONFIG",
        "QWEN_HOME",
        "GROK_HOME",
        "DSH_HOME",
    ] {
        if let Some(value) = model_environment.get(name) {
            environment
                .variables
                .insert(name.into(), PathBuf::from(value));
        }
    }
    native_model_choices(entry, &environment, Some(workspace), &model_environment)
}

/// Process variables that may affect a native Agent's local model inventory.
/// Secrets and provider request settings are deliberately excluded.
pub(crate) fn model_environment() -> BTreeMap<String, String> {
    const VARIABLES: [&str; 16] = [
        "ANTHROPIC_MODEL",
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
        "ANTHROPIC_CUSTOM_MODEL_OPTION",
        "ANTHROPIC_CUSTOM_MODEL_OPTION_NAME",
        "CLAUDE_CODE_MODEL_CAPABILITIES",
        "CLAUDE_CODE_EFFORT_LEVEL",
        "CODEBUDDY_PROJECT_CONFIG_DIR",
        "CODEBUDDY_DISABLE_CUSTOM_MODELS_FILE",
        "CODEBUDDY_MODEL",
        "COPILOT_HOME",
        "COPILOT_PROVIDERS_CONFIG",
        "QWEN_HOME",
        "GROK_HOME",
        "DSH_HOME",
    ];
    VARIABLES
        .into_iter()
        .filter_map(|name| {
            std::env::var(name)
                .ok()
                .map(|value| (name.to_owned(), value))
        })
        .collect()
}
