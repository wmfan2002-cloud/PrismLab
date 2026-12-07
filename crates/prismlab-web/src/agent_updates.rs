//! Explicit, bounded latest-version checks and one-click in-app updates for
//! discovered Agent executables.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post},
};
use prismlab_host::agent_config::{
    probe_discovered_version,
    update_check::{
        AgentUpdatesView, UpdateCheckCache, extract_semver, resolve_update_command_for_executable,
        run_agent_update_outside,
    },
};
use serde::{Deserialize, Serialize};

use crate::{agents::AgentDirectory, error::ApiError};

const UPDATE_RUN_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone)]
struct UpdateState {
    agents: Arc<AgentDirectory>,
    cache: Arc<UpdateCheckCache>,
    running: Arc<Mutex<HashSet<String>>>,
    projects: Arc<OnceLock<Arc<crate::projects::Projects>>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckRequest {
    #[serde(default)]
    force: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunUpdateRequest {
    agent_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentUpdateRunResult {
    pub agent_id: String,
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub command: String,
    pub output: String,
    pub installed_version: Option<String>,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub error: Option<String>,
}

struct RunningUpdateGuard {
    running: Arc<Mutex<HashSet<String>>>,
    agent_id: String,
}

impl Drop for RunningUpdateGuard {
    fn drop(&mut self) {
        let mut active = self
            .running
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        active.remove(&self.agent_id);
    }
}

/// Routes for cached update information, explicit version checks, and in-app
/// update execution.
#[allow(dead_code)] // Kept for embeddings/tests without a Projects registry.
pub(crate) fn routes(agents: Arc<AgentDirectory>) -> Router {
    routes_for_projects(agents, Arc::new(OnceLock::new()))
}

pub(crate) fn routes_for_projects(
    agents: Arc<AgentDirectory>,
    projects: Arc<OnceLock<Arc<crate::projects::Projects>>>,
) -> Router {
    let state = UpdateState {
        agents,
        cache: Arc::new(UpdateCheckCache::default()),
        running: Arc::new(Mutex::new(HashSet::new())),
        projects,
    };
    Router::new()
        .route("/updates", get(cached))
        .route("/updates/check", post(check))
        .route("/updates/run", post(run))
        .with_state(state)
}

async fn cached(State(state): State<UpdateState>) -> Json<AgentUpdatesView> {
    let discoveries = state.agents.discoveries();
    Json(state.cache.cached_view(&discoveries))
}

async fn check(
    State(state): State<UpdateState>,
    request: Result<Option<Json<CheckRequest>>, JsonRejection>,
) -> Result<Json<AgentUpdatesView>, ApiError> {
    let force = request
        .map_err(|_| ApiError::invalid())?
        .map(|Json(request)| request.force)
        .unwrap_or(false);
    let agents = state.agents.clone();
    let cache = state.cache.clone();
    let view = tokio::task::spawn_blocking(move || {
        let discoveries = agents.discoveries();
        cache.probe_missing_versions(&discoveries, force);
        cache.check_updates(&discoveries, force)
    })
    .await
    .map_err(|_| ApiError::storage())?;
    Ok(Json(view))
}

async fn run(
    State(state): State<UpdateState>,
    request: Result<Json<RunUpdateRequest>, JsonRejection>,
) -> Result<Json<AgentUpdateRunResult>, ApiError> {
    let agent_id = request
        .map_err(|_| ApiError::invalid())?
        .0
        .agent_id
        .trim()
        .to_owned();
    if agent_id.is_empty() || state.agents.entry(&agent_id).is_none() {
        return Err(ApiError::invalid());
    }

    {
        let mut active = state
            .running
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !active.insert(agent_id.clone()) {
            return Err(ApiError {
                status: StatusCode::CONFLICT,
                code: "update_in_progress",
                message: "该 Agent 正在更新中，请稍候。",
            });
        }
    }
    let _guard = RunningUpdateGuard {
        running: state.running.clone(),
        agent_id: agent_id.clone(),
    };

    let agents = state.agents.clone();
    let cache = state.cache.clone();
    let projects = state.projects.clone();
    let result = tokio::task::spawn_blocking(move || {
        let forbidden_roots = if let Some(projects) = projects.get() {
            projects
                .registry
                .lock()
                .map_err(|_| ApiError::storage())?
                .list()?
                .into_iter()
                .map(|registration| registration.workspace)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let discoveries = agents.discoveries();
        let primary = discoveries
            .iter()
            .find(|item| item.agent_id == agent_id)
            .and_then(|item| item.executables.first())
            .cloned()
            .ok_or_else(ApiError::invalid)?;
        let primary_path =
            std::fs::canonicalize(&primary.executable).map_err(|_| ApiError::invalid())?;
        for root in &forbidden_roots {
            let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
            if primary_path.starts_with(&root) {
                return Err(ApiError {
                    status: StatusCode::FORBIDDEN,
                    code: "workspace_update_program",
                    message: "更新程序不能来自项目工作区。",
                });
            }
        }

        let installed_before = primary
            .package_version
            .as_deref()
            .filter(|version| !version.trim().is_empty() && *version != "0.0.0")
            .map(str::to_owned)
            .or_else(|| cache.probed_version(&primary.executable))
            .or_else(|| {
                let probed = probe_discovered_version(&primary)
                    .ok()
                    .and_then(|raw| extract_semver(&raw));
                cache.record_probed_version(&primary.executable, probed.clone());
                probed
            });

        let spec =
            resolve_update_command_for_executable(&agent_id, &primary, installed_before.as_deref())
                .ok_or_else(ApiError::invalid)?;

        let execution = run_agent_update_outside(&spec, UPDATE_RUN_TIMEOUT, &forbidden_roots);

        // Refresh local discovery and version probe so the response and
        // subsequent reads immediately reflect the updated installation.
        agents.invalidate_runtimes_cache();
        cache.invalidate_executable(&primary.executable);
        let refreshed_discoveries = agents.discoveries();
        if let Some(updated_primary) = refreshed_discoveries
            .iter()
            .find(|item| item.agent_id == agent_id)
            .and_then(|item| item.executables.first())
        {
            if updated_primary.executable != primary.executable {
                cache.invalidate_executable(&updated_primary.executable);
            }
            let has_metadata = updated_primary
                .package_version
                .as_deref()
                .is_some_and(|version| !version.trim().is_empty() && version != "0.0.0");
            let workspace_program = forbidden_roots.iter().any(|root| {
                let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.clone());
                std::fs::canonicalize(&updated_primary.executable)
                    .is_ok_and(|program| program.starts_with(&root))
            });
            if !has_metadata && !workspace_program {
                let probed = probe_discovered_version(updated_primary)
                    .ok()
                    .and_then(|raw| extract_semver(&raw));
                cache.record_probed_version(&updated_primary.executable, probed);
            }
        }

        let updated_view = cache.cached_view(&refreshed_discoveries);
        let updated_item = updated_view
            .items
            .into_iter()
            .find(|item| item.agent_id == agent_id);
        let (installed_version, latest_version, update_available) = match updated_item {
            Some(item) => (
                item.installed_version,
                item.latest_version,
                item.update_available,
            ),
            None => (None, None, false),
        };

        Ok::<_, ApiError>(AgentUpdateRunResult {
            agent_id,
            ok: execution.ok,
            exit_code: execution.exit_code,
            command: spec.display,
            output: execution.output,
            installed_version,
            latest_version,
            update_available,
            error: execution.error,
        })
    })
    .await
    .map_err(|_| ApiError::storage())??;

    Ok(Json(result))
}
