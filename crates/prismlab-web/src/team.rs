//! A conversation's team: its current roster, and assembling it from the
//! verified Agents found on this machine.
//!
//! Assembling registers one ready-to-run assistant for each such Agent the
//! conversation has none of, with the source that adding it by hand applies:
//! the user's ordinary native configuration for Claude Code and Codex, the
//! single discovered executable for a catalog Agent. An Agent whose dual-role
//! collaboration is unverified, a custom entry, or an installation with
//! several candidate executables is left to explicit selection, which uses
//! the highest-priority discovered executable. Assembling launches nothing and calls no model;
//! `team/check` does both, once per member, to learn whether it works
//! (`readiness`). `team/login` runs only each Agent's own login status
//! command, where its CLI has one, and makes no model request
//! (`login_status`).

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, State},
    routing::{get, post},
};
use prismlab_collaboration::{AgentInstance, AgentRuntime, ProjectController};
use prismlab_host::{
    CatalogLaunchAuthorization, CatalogLaunchSupport, NativeProfileConsent, NativeProfileSelection,
    NativeProfileSource, agent_config::AgentEntry, catalog_launch_support, direct_native_source,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    agents::AgentDirectory,
    error::ApiError,
    native::{ProfileChoice, runtime},
    projects::Projects,
};

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route("/api/v1/projects/{project}/team", get(team))
        .route(
            "/api/v1/projects/{project}/team/enabled",
            get(team_enabled).put(set_team_enabled),
        )
        .route(
            "/api/v1/projects/{project}/team/preferences",
            get(get_preferences).put(put_preferences),
        )
        .route("/api/v1/projects/{project}/team/assemble", post(assemble))
        .route("/api/v1/projects/{project}/team/enable", post(enable))
        .route("/api/v1/projects/{project}/team/check", post(check))
        .route("/api/v1/projects/{project}/team/login", post(login))
        .route(
            "/api/v1/projects/{project}/team/parallel-limit",
            axum::routing::put(parallel_limit),
        )
        .route(
            "/api/v1/projects/{project}/team/return-gather",
            axum::routing::put(return_gather),
        )
        .route(
            "/api/v1/projects/{project}/team/model-choice",
            axum::routing::put(model_choice),
        )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TeamPreferenceScope {
    Global,
    Custom,
}

#[derive(Serialize)]
struct ConversationTeamPreferencesView {
    scope: TeamPreferenceScope,
    effective: crate::agent_config::TeamPreferences,
    global: crate::agent_config::TeamPreferences,
    override_preferences: Option<crate::agent_config::TeamPreferences>,
}

fn preferences_view(
    owner: &ProjectController,
    agents: &AgentDirectory,
) -> Result<ConversationTeamPreferencesView, ApiError> {
    let global = crate::agent_config::load_team_preferences(agents)?;
    let override_preferences = crate::agent_config::read_team_preferences_in(
        owner.private_state(),
        crate::agent_config::CONVERSATION_TEAM_PREFERENCES_FILE,
    )?;
    let effective = override_preferences
        .clone()
        .unwrap_or_else(|| global.clone());
    Ok(ConversationTeamPreferencesView {
        scope: if override_preferences.is_some() {
            TeamPreferenceScope::Custom
        } else {
            TeamPreferenceScope::Global
        },
        effective,
        global,
        override_preferences,
    })
}

async fn get_preferences(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<ConversationTeamPreferencesView>, ApiError> {
    let agents = manager.agents.clone();
    manager
        .project(&project)?
        .inspect(move |owner| Ok(Json(preferences_view(owner, &agents)?)))
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutPreferences {
    scope: TeamPreferenceScope,
    #[serde(default)]
    preferences: Option<crate::agent_config::TeamPreferences>,
}

async fn put_preferences(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<PutPreferences>,
) -> Result<Json<ConversationTeamPreferencesView>, ApiError> {
    let agents = manager.agents.clone();
    warm_team_executables_async(agents.clone()).await;
    let command = prismlab_collaboration::fresh_id("team-preferences-")?;
    manager
        .project(&project)?
        .inspect(move |owner| {
            match body.scope {
                TeamPreferenceScope::Global => {
                    crate::agent_config::clear_team_preferences_in(
                        owner.private_state(),
                        crate::agent_config::CONVERSATION_TEAM_PREFERENCES_FILE,
                    )?;
                }
                TeamPreferenceScope::Custom => {
                    let preferences = match body.preferences {
                        Some(preferences) => preferences,
                        None => preferences_view(owner, &agents)?.effective,
                    };
                    crate::agent_config::write_team_preferences_in(
                        owner.private_state(),
                        crate::agent_config::CONVERSATION_TEAM_PREFERENCES_FILE,
                        preferences,
                    )?;
                }
            }
            assemble_team(owner, &agents, &command)?;
            Ok(Json(preferences_view(owner, &agents)?))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ModelChoiceBody {
    command_id: String,
    instance_id: String,
    /// null, or a choice naming nothing: off.
    choice: Option<prismlab_collaboration::ModelChoice>,
}

type TeamCandidateRow = (AgentInstance, bool, bool, Option<bool>, Option<String>);
type DetachedAvailabilityFn =
    Arc<dyn Fn(&AgentInstance) -> prismlab_collaboration::Availability + Send + Sync>;

struct TeamProjection {
    team: prismlab_collaboration::Team,
    candidates: Vec<TeamCandidateRow>,
    availability: Option<DetachedAvailabilityFn>,
    registration: prismlab_collaboration::ProjectRegistration,
}

fn team_projection(owner: &ProjectController) -> Result<TeamProjection, ApiError> {
    let (team, candidates) = owner.team_display_candidates()?;
    let availability = owner.detached_availability();
    let candidates = candidates
        .into_iter()
        .map(|(instance, supports_mode, retain)| {
            let available = availability
                .is_none()
                .then(|| owner.availability(&instance).availability == "available");
            let model = owner
                .instance_native_model_options(&instance)
                .and_then(|menu| menu.current);
            (instance, supports_mode, retain, available, model)
        })
        .collect();
    Ok(TeamProjection {
        team,
        candidates,
        availability,
        registration: owner.runtime_registration(),
    })
}

async fn finish_team(
    mut projection: TeamProjection,
    agents: Arc<AgentDirectory>,
) -> Result<Value, ApiError> {
    tokio::task::spawn_blocking(move || {
        let mut members = Vec::with_capacity(projection.candidates.len());
        for (mut member, (instance, supports_mode, retain, available, model)) in
            projection.team.members.drain(..).zip(projection.candidates)
        {
            member.available = supports_mode
                && available.unwrap_or_else(|| {
                    projection
                        .availability
                        .as_ref()
                        .is_some_and(|read| read(&instance).availability == "available")
                });
            if !member.available && !retain {
                continue;
            }
            let mut value = serde_json::to_value(member).map_err(|_| ApiError::storage())?;
            if let Some(model) = crate::models::configured_model_for_snapshot(
                &agents,
                &projection.registration,
                &instance,
                model,
            ) {
                value["configured_model"] = json!(model);
            }
            members.push(value);
        }
        let mut value = serde_json::to_value(projection.team).map_err(|_| ApiError::storage())?;
        value["members"] = json!(members);
        Ok(value)
    })
    .await
    .map_err(|_| ApiError::storage())?
}

/// Which of a member's models the coordinator may choose from for each task
/// (`model_choice`). Runs already started keep their model.
async fn model_choice(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<ModelChoiceBody>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&body.command_id)?;
    let agents = manager.agents.clone();
    let projection = manager
        .project(&project)?
        .inspect(move |owner| {
            owner.set_model_choice(&body.command_id, &body.instance_id, body.choice)?;
            team_projection(owner)
        })
        .await?;
    Ok(Json(
        json!({"team": finish_team(projection, agents).await?}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ParallelLimit {
    command_id: String,
    /// 1 to 8, or null for the default.
    limit: Option<u8>,
}

async fn parallel_limit(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<ParallelLimit>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&body.command_id)?;
    let agents = manager.agents.clone();
    let projection = manager
        .project(&project)?
        .inspect(move |owner| {
            owner.set_parallel_limit(&body.command_id, body.limit)?;
            team_projection(owner)
        })
        .await?;
    Ok(Json(
        json!({"team": finish_team(projection, agents).await?}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReturnGather {
    command_id: String,
    /// 0 (off) to 10 seconds, or null for the default.
    seconds: Option<u8>,
}

/// How long the coordinator's turn of executor returns waits for further
/// returns while other members are still working.
async fn return_gather(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<ReturnGather>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&body.command_id)?;
    let agents = manager.agents.clone();
    let projection = manager
        .project(&project)?
        .inspect(move |owner| {
            owner.set_return_gather(&body.command_id, body.seconds)?;
            team_projection(owner)
        })
        .await?;
    Ok(Json(
        json!({"team": finish_team(projection, agents).await?}),
    ))
}

async fn team(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let agents = manager.agents.clone();
    let state = tokio::task::spawn_blocking(move || manager.project(&project))
        .await
        .map_err(|_| ApiError::storage())??;
    let projection = state.inspect(|owner| team_projection(owner)).await?;
    Ok(Json(finish_team(projection, agents).await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetTeamEnabled {
    command_id: String,
    enabled: bool,
}

async fn team_enabled(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(|owner| Ok(Json(json!({"enabled": owner.team_enabled()?}))))
        .await
}

async fn set_team_enabled(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<SetTeamEnabled>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&body.command_id)?;
    manager
        .project(&project)?
        .inspect(move |owner| {
            owner.set_team_enabled(&body.command_id, body.enabled)?;
            Ok(Json(json!({"enabled": owner.team_enabled()?})))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assemble {
    command_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enable {
    command_id: String,
    runtime: String,
}

async fn enable(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Enable>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&body.command_id)?;
    let agents = manager.agents.clone();
    let runtime = AgentRuntime::parse(&body.runtime).ok_or_else(ApiError::invalid)?;
    let runtime_id = body.runtime.clone();
    let agents_for_probe = agents.clone();
    let (label, profile) =
        tokio::task::spawn_blocking(move || -> Result<(String, Value), ApiError> {
            let entry = agents_for_probe
                .entry(&runtime_id)
                .ok_or_else(ApiError::invalid)?;
            let profile = default_profile_any(&agents_for_probe, entry).ok_or(ApiError {
                status: axum::http::StatusCode::UNPROCESSABLE_ENTITY,
                code: "runtime_not_available",
                message: "未在本机检测到可用的该 Agent 程序，请先安装或检查路径。",
            })?;
            warm_team_executables(&agents_for_probe);
            Ok((entry.display_name.clone(), profile))
        })
        .await
        .map_err(|_| ApiError::storage())??;
    let agents_for_preferences = agents.clone();
    let agents_for_read = agents.clone();
    let (mut value, projection) = manager
        .project(&project)?
        .inspect(move |owner| {
            let preferences = effective_preferences(owner, &agents_for_preferences)?;
            let member_preference = preferences.members.get(&body.runtime).cloned();
            let existing = owner
                .state()?
                .instances
                .into_values()
                .find(|i| i.runtime == runtime);
            let created = existing.is_none();
            let mut instance = existing.unwrap_or_else(|| AgentInstance {
                instance_id: format!("auto-{}", body.runtime),
                version: 0,
                label,
                runtime,
                model: member_preference
                    .as_ref()
                    .and_then(|preference| preference.default_model.clone()),
                role_description: member_preference
                    .as_ref()
                    .and_then(|preference| preference.role_description.clone()),
                reasoning_effort: None,
                service_tier: None,
                fast_mode: None,
                ultracode: None,
                reasoning_native_reset: false,
                profile: None,
            });
            if created || default_profile_stale(&agents, &instance) {
                instance.profile = Some(profile);
                instance = owner.put_instance(&body.command_id, instance.version, instance)?;
            }
            if owner.state()?.executor_ids.is_empty() {
                assemble_team_preserving(
                    owner,
                    &agents,
                    &format!("{}-auto", body.command_id),
                    Some(&instance.instance_id),
                )?;
            }
            Ok((
                json!({
                    "instance": crate::projects::instance_value(owner, &agents, &instance)?,
                    "created": created,
                }),
                team_projection(owner)?,
            ))
        })
        .await?;
    value["team"] = finish_team(projection, agents_for_read).await?;
    Ok(Json(value))
}

async fn assemble(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Assemble>,
) -> Result<Json<Value>, ApiError> {
    let agents = manager.agents.clone();
    warm_team_executables_async(agents.clone()).await;
    let agents_for_read = agents.clone();
    let (mut value, projection) = manager
        .project(&project)?
        .inspect(move |owner| {
            let added = assemble_team(owner, &agents, &body.command_id)?;
            let version = owner.state()?.version.to_string();
            Ok((
                json!({
                    "added": added
                        .iter()
                        .map(|instance| instance.instance_id.as_str())
                        .collect::<Vec<_>>(),
                    "version": version,
                }),
                team_projection(owner)?,
            ))
        })
        .await?;
    value["team"] = finish_team(projection, agents_for_read).await?;
    Ok(Json(value))
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Check {
    /// The members to check; none: every member not known to work.
    #[serde(default)]
    instance_ids: Vec<String>,
}

/// Starts the readiness checks and answers at once: the roster shows the
/// members as `checking` until each result reaches the health record.
async fn check(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    body: Option<Json<Check>>,
) -> Result<Json<Value>, ApiError> {
    let Json(body) = body.unwrap_or_default();
    let agents = manager.agents.clone();
    warm_team_executables_async(agents.clone()).await;
    let agents_for_refresh = agents.clone();
    let launcher = manager.launcher();
    let (started, projection) = manager
        .project(&project)?
        .inspect(move |owner| {
            let _ = refresh_stale_auto_profiles(owner, &agents_for_refresh);
            let started = crate::readiness::begin_requested(owner, &launcher, &body.instance_ids)?;
            Ok((started, team_projection(owner)?))
        })
        .await?;
    Ok(Json(
        json!({"started":started,"team":finish_team(projection, agents).await?}),
    ))
}

/// Starts the login status command of each idle member with no fresh
/// answer and answers at once; the roster shows them as `login_checking`
/// until each answer reaches the health record. No model request is made.
async fn login(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let agents = manager.agents.clone();
    let launcher = manager.launcher();
    let (started, projection) = manager
        .project(&project)?
        .inspect(move |owner| {
            let started = crate::login_status::begin_stale(owner, &launcher);
            Ok((started, team_projection(owner)?))
        })
        .await?;
    Ok(Json(
        json!({"started":started,"team":finish_team(projection, agents).await?}),
    ))
}

/// Pre-warms the 30s executable discovery cache outside `state.owned` so team
/// assembly and stale-profile refresh never hold the project controller lock
/// while scanning PATH / npm packages across all catalog runtimes.
pub(crate) fn warm_team_executables(agents: &AgentDirectory) {
    for entry in agents.entries() {
        match catalog_launch_support(entry) {
            CatalogLaunchSupport::Dedicated => {
                if let Some(native) = AgentRuntime::parse(&entry.id).and_then(|rt| runtime(&rt)) {
                    let _ = agents.native_executable_cached(native);
                }
            }
            CatalogLaunchSupport::Launchable { .. } => {
                let _ = agents.catalog_executables_cached(entry);
            }
            _ => {}
        }
    }
}

async fn warm_team_executables_async(agents: Arc<AgentDirectory>) {
    let _ = tokio::task::spawn_blocking(move || warm_team_executables(&agents)).await;
}

/// Conservative profile selection retained for login-status probes and
/// dedicated native Agents. Catalog probes require a verified, unambiguous
/// executable; automatic assembly uses `default_profile_any` instead.
fn default_profile(agents: &AgentDirectory, entry: &AgentEntry) -> Option<Value> {
    let environment = agents.environment();
    match catalog_launch_support(entry) {
        CatalogLaunchSupport::Dedicated => {
            let native = runtime(&AgentRuntime::parse(&entry.id)?)?;
            if agents.native_executable_cached(native).is_err()
                || direct_native_source(native, &environment).is_none()
            {
                return None;
            }
            serde_json::to_value(ProfileChoice {
                selection: NativeProfileSelection {
                    runtime: native,
                    source: NativeProfileSource::DirectLocal,
                },
                consent: NativeProfileConsent::default(),
            })
            .ok()
        }
        CatalogLaunchSupport::Launchable { verified: true } if !agents.custom(&entry.id) => {
            let found = agents.catalog_executables_cached(entry).ok()?;
            let [only] = found.as_slice() else {
                return None;
            };
            serde_json::to_value(CatalogLaunchAuthorization::new(entry, only).ok()?).ok()
        }
        _ => None,
    }
}

/// Selects the highest-priority local executable for explicit registration and
/// automatic assembly, including unverified launchable catalog runtimes.
pub(crate) fn default_profile_any(agents: &AgentDirectory, entry: &AgentEntry) -> Option<Value> {
    match catalog_launch_support(entry) {
        CatalogLaunchSupport::Dedicated => default_profile(agents, entry),
        CatalogLaunchSupport::Launchable { .. } => {
            let found = agents.catalog_executables_cached(entry).ok()?;
            serde_json::to_value(CatalogLaunchAuthorization::new(entry, found.first()?).ok()?).ok()
        }
        _ => None,
    }
}

pub(crate) fn default_profile_stale(agents: &AgentDirectory, instance: &AgentInstance) -> bool {
    if instance.profile.is_none() {
        return true;
    }
    let Some(entry) = agents.entry(instance.runtime.as_str()) else {
        return false;
    };
    if matches!(
        catalog_launch_support(entry),
        CatalogLaunchSupport::Dedicated
    ) {
        return crate::native::profile_choice(instance).is_none();
    }
    let Some(authorization) = crate::native::catalog_authorization(instance) else {
        return true;
    };
    let Ok(found) = agents.catalog_executables_cached(entry) else {
        return true;
    };
    if !authorization.matches(entry) || authorization.current(&found).is_none() {
        return true;
    }
    // The managed Antigravity ACP distribution takes precedence over a
    // previously registered pre-ACP executable. Other explicit choices stay.
    entry.id == "antigravity" && found.first().is_some_and(|first| {
        first.package_version.as_deref().is_some_and(|version| {
            let mut parts = version.split('.');
            matches!((parts.next().and_then(|v| v.parse::<u32>().ok()), parts.next().and_then(|v| v.parse::<u32>().ok())),
                (Some(major), Some(minor)) if major > 1 || major == 1 && minor >= 5)
        }) && authorization.current(&found) != Some(first)
    })
}

/// Refreshes stale launch profiles of already-registered `auto-*` instances
/// when opening or re-checking an existing conversation (for example after a
/// catalog recipe upgrade such as `shell_cli` or a CLI release path update like
/// Pi `1.7.0` -> `1.8.0`). Leaves manual instances, missing/unconfigured
/// instances (`profile: None`), models, and roster membership untouched.
pub(crate) fn refresh_stale_auto_profiles(
    owner: &mut ProjectController,
    agents: &AgentDirectory,
) -> Result<usize, ApiError> {
    let state = owner.state()?;
    if state.pending_handoff.is_some() {
        return Ok(0);
    }
    let stale: Vec<AgentInstance> = state
        .instances
        .values()
        .filter(|instance| {
            instance.instance_id == format!("auto-{}", instance.runtime.as_str())
                && instance.profile.is_some()
                && default_profile_stale(agents, instance)
        })
        .cloned()
        .collect();
    let mut refreshed_count = 0usize;
    for existing in stale {
        let Some(entry) = agents.entry(existing.runtime.as_str()) else {
            continue;
        };
        let Some(profile) = default_profile_any(agents, entry) else {
            continue;
        };
        if existing.profile.as_ref() == Some(&profile) {
            continue;
        }
        let mut refreshed = existing.clone();
        refreshed.profile = Some(profile);
        let command = format!(
            "auto-profile-refresh-{}-v{}",
            existing.instance_id, existing.version
        );
        if owner
            .put_instance(&command, existing.version, refreshed)
            .is_ok()
        {
            refreshed_count += 1;
        }
    }
    Ok(refreshed_count)
}

/// Adds catalog assistants allowed by the saved team preferences and refreshes
/// stale automatic profiles. Custom entries require explicit enablement;
/// existing non-stale profiles and unrelated instance configuration stay
/// untouched.
pub(crate) fn assemble_team(
    owner: &mut ProjectController,
    agents: &AgentDirectory,
    command: &str,
) -> Result<Vec<AgentInstance>, ApiError> {
    assemble_team_preserving(owner, agents, command, None)
}

fn assemble_team_preserving(
    owner: &mut ProjectController,
    agents: &AgentDirectory,
    command: &str,
    preserve_instance_id: Option<&str>,
) -> Result<Vec<AgentInstance>, ApiError> {
    let state = owner.state()?;
    let preferences = effective_preferences(owner, agents)?;
    let mut added = vec![];
    for entry in agents.entries() {
        let Some(runtime) = AgentRuntime::parse(&entry.id) else {
            continue;
        };
        let member_preference = preferences.members.get(&entry.id);
        let explicitly_enabled_custom = !agents.custom(&entry.id)
            || member_preference.is_some_and(|preference| preference.enabled);
        let enabled = match preferences.mode {
            crate::agent_config::TeamPreferenceMode::AllInstalled => {
                member_preference.is_none_or(|preference| preference.enabled)
            }
            crate::agent_config::TeamPreferenceMode::Selected => {
                member_preference.is_some_and(|preference| preference.enabled)
            }
        };
        let id = format!("auto-{}", entry.id);
        if !enabled || !explicitly_enabled_custom {
            if preserve_instance_id != Some(id.as_str()) && state.instances.contains_key(&id) {
                owner.prune_idle_auto_instance(&format!("{command}-{id}-prune"), &id)?;
            }
            continue;
        }
        if let Some(existing) = state.instances.get(&id) {
            let mut refreshed = existing.clone();
            let mut changed = false;
            if default_profile_stale(agents, existing)
                && let Some(profile) = default_profile_any(agents, entry)
            {
                refreshed.profile = Some(profile);
                changed = true;
            }
            if let Some(preference) = member_preference
                && refreshed.model != preference.default_model
            {
                refreshed.model = preference.default_model.clone();
                changed = true;
            }
            let role_description = member_preference
                .and_then(|preference| preference.role_description.clone())
                .filter(|description| !description.trim().is_empty());
            if refreshed.role_description != role_description {
                refreshed.role_description = role_description;
                changed = true;
            }
            if changed {
                owner.put_instance(
                    &format!("{command}-{id}-refresh"),
                    existing.version,
                    refreshed,
                )?;
            }
            continue;
        }
        if state
            .instances
            .values()
            .any(|instance| instance.runtime == runtime)
        {
            continue;
        }
        let Some(profile) = default_profile_any(agents, entry) else {
            continue;
        };
        added.push(
            owner.put_instance(
                &format!("{command}-{id}"),
                0,
                AgentInstance {
                    instance_id: id,
                    version: 0,
                    label: entry.display_name.clone(),
                    runtime,
                    model: member_preference
                        .and_then(|preference| preference.default_model.clone()),
                    role_description: member_preference
                        .and_then(|preference| preference.role_description.clone())
                        .filter(|description| !description.trim().is_empty()),
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    profile: Some(profile),
                },
            )?,
        );
    }
    Ok(added)
}

fn effective_preferences(
    owner: &ProjectController,
    agents: &AgentDirectory,
) -> Result<crate::agent_config::TeamPreferences, ApiError> {
    match crate::agent_config::read_team_preferences_in(
        owner.private_state(),
        crate::agent_config::CONVERSATION_TEAM_PREFERENCES_FILE,
    )? {
        Some(preferences) => Ok(preferences),
        None => crate::agent_config::load_team_preferences(agents),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use prismlab_collaboration::{
        Availability, ChannelContext, ChannelFactory, CollaborationError, NativeChannel,
    };
    use prismlab_domain::ProjectId;
    use prismlab_host::WorkspaceLease;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(1);

    struct NoopFactory;
    impl ChannelFactory for NoopFactory {
        fn availability(&self, _: &AgentInstance) -> Availability {
            Availability {
                availability: "available",
                detail: None,
            }
        }
        fn start(
            &mut self,
            _: &ChannelContext,
        ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
            unreachable!()
        }
    }

    #[test]
    fn refresh_stale_auto_profiles_updates_stale_shell_bridge_and_skips_manual_or_none() {
        let root = std::env::temp_dir().join(format!(
            "prismlab-team-refresh-{}-{}",
            std::process::id(),
            TEST_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let work = root.join("work");
        let private = root.join("private");
        let home = root.join("home");
        let bin = root.join("bin");
        let copilot_pkg = bin.join("node_modules").join("@github").join("copilot");
        for dir in [&work, &private, &home, &bin, &copilot_pkg] {
            std::fs::create_dir_all(dir).unwrap();
        }
        // Fake node + copilot npm-loader.js matching catalog identity_signals.
        let node_name = if cfg!(windows) { "node.exe" } else { "node" };
        let shim_name = if cfg!(windows) {
            "copilot.cmd"
        } else {
            "copilot"
        };
        let node_exe = bin.join(node_name);
        let mut pe = vec![0u8; 64 + 24 + 2];
        pe[..2].copy_from_slice(b"MZ");
        pe[60..64].copy_from_slice(&64u32.to_le_bytes());
        pe[64..68].copy_from_slice(b"PE\0\0");
        pe[64 + 6..64 + 8].copy_from_slice(&1u16.to_le_bytes());
        pe[64 + 20..64 + 22].copy_from_slice(&2u16.to_le_bytes());
        pe[64 + 24..64 + 26].copy_from_slice(&0x20bu16.to_le_bytes());
        std::fs::write(&node_exe, pe).unwrap();
        std::fs::write(
            copilot_pkg.join("package.json"),
            r#"{"name":"@github/copilot","version":"0.0.1","bin":{"copilot":"npm-loader.js"}}"#,
        )
        .unwrap();
        std::fs::write(copilot_pkg.join("npm-loader.js"), b"#!/usr/bin/env node\n").unwrap();
        if cfg!(windows) {
            std::fs::write(
                bin.join(shim_name),
                "@ECHO off\r\n\"%~dp0\\node.exe\" \"%~dp0\\node_modules\\@github\\copilot\\npm-loader.js\" %*\r\n",
            )
            .unwrap();
        } else {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&node_exe, std::fs::Permissions::from_mode(0o755))
                    .unwrap();
                std::os::unix::fs::symlink(copilot_pkg.join("npm-loader.js"), bin.join(shim_name))
                    .unwrap();
            }
        }
        let path_val = std::env::join_paths([&bin]).unwrap();
        let agents = AgentDirectory::load(None, |name| match name {
            "PATH" => Some(path_val.clone()),
            "USERPROFILE" | "HOME" => Some(home.clone().into_os_string()),
            _ => None,
        });
        let entry = agents.entry("copilot").expect("copilot in catalog");
        let fresh = default_profile_any(&agents, entry).expect("fresh copilot profile");
        assert_eq!(fresh["shell_bridge"], json!(true));

        // Simulate a legacy saved profile created before shell_bridge was added.
        let mut stale = fresh.clone();
        stale.as_object_mut().unwrap().remove("shell_bridge");

        let mut owner = ProjectController::open(
            WorkspaceLease::acquire(&work, &private, ProjectId::new("refresh-test").unwrap())
                .unwrap(),
            "Refresh".into(),
            "tok".into(),
            Box::new(NoopFactory),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap();

        let make = |id: &str, profile: Option<Value>| AgentInstance {
            instance_id: id.into(),
            version: 0,
            label: id.into(),
            runtime: AgentRuntime::parse("copilot").unwrap(),
            model: None,
            role_description: None,
            reasoning_effort: None,
            service_tier: None,
            fast_mode: None,
            ultracode: None,
            reasoning_native_reset: false,
            profile,
        };
        owner
            .put_instance("seed-auto", 0, make("auto-copilot", Some(stale.clone())))
            .unwrap();
        owner
            .put_instance(
                "seed-manual",
                0,
                make("custom-copilot", Some(stale.clone())),
            )
            .unwrap();
        owner
            .put_instance("seed-none", 0, make("auto-snow", None))
            .unwrap();

        let refreshed = refresh_stale_auto_profiles(&mut owner, &agents).unwrap();
        assert_eq!(refreshed, 1);

        let state = owner.state().unwrap();
        assert_eq!(
            state.instances["auto-copilot"].profile.as_ref().unwrap()["shell_bridge"],
            json!(true),
            "stale auto-copilot profile must auto-refresh"
        );
        assert!(
            state.instances["custom-copilot"]
                .profile
                .as_ref()
                .unwrap()
                .get("shell_bridge")
                .is_none(),
            "manual instance must stay untouched"
        );
        assert!(
            state.instances["auto-snow"].profile.is_none(),
            "unconfigured profile: None instance must stay untouched"
        );

        // Second call is an idempotent no-op.
        assert_eq!(refresh_stale_auto_profiles(&mut owner, &agents).unwrap(), 0);
        owner.shutdown().unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }
}
