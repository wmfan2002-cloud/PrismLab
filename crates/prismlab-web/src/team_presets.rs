//! Named user-level teams, copied into a conversation when explicitly applied.
//! Preset edits never publish changes to existing conversations. The snapshot
//! boundary follows `repo/antumi/packages/core/src/squad-{store,service}.ts`;
//! runtime roles and permissions remain PrismLab's collaboration contract.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::Path as FilePath,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State, rejection::JsonRejection},
    http::StatusCode,
    routing::{get, post, put},
};
use prismlab_collaboration::{AgentRuntime, ControlMode, ProjectController, Team, fresh_id};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    agent_config::{self, TeamMemberPreference, TeamPreferenceMode, TeamPreferences},
    agents::AgentDirectory,
    error::ApiError,
    projects::Projects,
    server::AppState,
};

const PRESETS_FILE: &str = "team-presets.json";
const MAX_BYTES: usize = 512 * 1024;
const MAX_PRESETS: usize = 64;
// All accesses reload the file under this gate; independent HTTP requests and
// conversation-scoped Projects handles cannot overwrite one another's edits.
static STORE_GATE: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TeamPreset {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub coordinator_runtime: Option<String>,
    pub coordinator_model: Option<String>,
    pub control_mode: Option<ControlMode>,
    pub parallel_limit: Option<u8>,
    pub mode: TeamPreferenceMode,
    pub members: BTreeMap<String, TeamMemberPreference>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TeamPresetsFile {
    version: u32,
    default_preset_id: Option<String>,
    items: Vec<TeamPreset>,
}

impl Default for TeamPresetsFile {
    fn default() -> Self {
        Self {
            version: 1,
            default_preset_id: None,
            items: Vec::new(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PresetInput {
    name: String,
    description: Option<String>,
    coordinator_runtime: Option<String>,
    coordinator_model: Option<String>,
    control_mode: Option<ControlMode>,
    parallel_limit: Option<u8>,
    #[serde(default)]
    mode: TeamPreferenceMode,
    #[serde(default)]
    members: BTreeMap<String, TeamMemberPreference>,
}

impl PresetInput {
    fn normalize(mut self) -> Result<Self, ApiError> {
        self.name = valid_name(&self.name)?;
        validate_description(self.description.as_deref())?;
        if self
            .parallel_limit
            .is_some_and(|limit| !(1..=32).contains(&limit))
        {
            return Err(invalid("parallel_limit 须在 1 到 32 之间。"));
        }
        if self
            .coordinator_runtime
            .as_deref()
            .is_some_and(|runtime| AgentRuntime::parse(runtime).is_none())
        {
            return Err(invalid("coordinator_runtime 须为合法的运行时标识。"));
        }
        if let Some(model) = self.coordinator_model.take() {
            let model = model.trim();
            if model.chars().count() > 200 {
                return Err(invalid("coordinator_model 最多 200 个字符。"));
            }
            self.coordinator_model = (!model.is_empty()).then(|| model.to_owned());
        }
        self.members = agent_config::sanitize_team_preferences(TeamPreferences {
            mode: self.mode,
            members: self.members,
        })
        .map_err(|_| invalid("members 须使用合法的运行时标识，并符合团队模型与分工长度限制。"))?
        .members;
        Ok(self)
    }

    fn into_preset(self, id: String, created_at_ms: u64, updated_at_ms: u64) -> TeamPreset {
        TeamPreset {
            id,
            name: self.name,
            description: self.description,
            coordinator_runtime: self.coordinator_runtime,
            coordinator_model: self.coordinator_model,
            control_mode: self.control_mode,
            parallel_limit: self.parallel_limit,
            mode: self.mode,
            members: self.members,
            created_at_ms,
            updated_at_ms,
        }
    }
}

fn invalid(message: &'static str) -> ApiError {
    ApiError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid_team_preset",
        message,
    }
}

fn too_large() -> ApiError {
    ApiError {
        status: StatusCode::PAYLOAD_TOO_LARGE,
        code: "team_presets_too_large",
        message: "团队预设文件最多 512 KiB，请减少预设内容后重试。",
    }
}

fn valid_name(value: &str) -> Result<String, ApiError> {
    let name = value.trim();
    if !(1..=80).contains(&name.chars().count()) {
        return Err(invalid("name 去除首尾空白后须为 1 到 80 个字符。"));
    }
    Ok(name.to_owned())
}

fn validate_description(value: Option<&str>) -> Result<(), ApiError> {
    if value.is_some_and(|description| description.chars().count() > 400) {
        return Err(invalid("description 最多 400 个字符。"));
    }
    Ok(())
}

fn json_body<T>(body: Result<Json<T>, JsonRejection>) -> Result<T, ApiError> {
    body.map(|Json(value)| value).map_err(|rejection| {
        if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
            too_large()
        } else {
            ApiError::invalid()
        }
    })
}

fn now_ms() -> Result<u64, ApiError> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ApiError::storage())?
        .as_millis()
        .try_into()
        .map_err(|_| ApiError::storage())
}

fn validate_preset(preset: &TeamPreset) -> Result<(), ApiError> {
    crate::dto::identity(&preset.id)?;
    PresetInput {
        name: preset.name.clone(),
        description: preset.description.clone(),
        coordinator_runtime: preset.coordinator_runtime.clone(),
        coordinator_model: preset.coordinator_model.clone(),
        control_mode: preset.control_mode,
        parallel_limit: preset.parallel_limit,
        mode: preset.mode,
        members: preset.members.clone(),
    }
    .normalize()?;
    Ok(())
}

fn read_presets(root: &FilePath) -> Result<TeamPresetsFile, ApiError> {
    let path = root.join(PRESETS_FILE);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(TeamPresetsFile::default());
        }
        Err(_) => return Err(ApiError::storage()),
    };
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || !crate::server::single_link(&path)
        || metadata.len() > MAX_BYTES as u64
    {
        return Err(ApiError::storage());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|_| ApiError::storage())?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ApiError::storage())?;
    if bytes.len() > MAX_BYTES {
        return Err(ApiError::storage());
    }
    let file: TeamPresetsFile = serde_json::from_slice(&bytes).map_err(|_| ApiError::storage())?;
    if file.version != 1 || file.items.len() > MAX_PRESETS {
        return Err(ApiError::storage());
    }
    let mut ids = BTreeSet::new();
    for preset in &file.items {
        validate_preset(preset).map_err(|_| ApiError::storage())?;
        if !ids.insert(preset.id.as_str()) {
            return Err(ApiError::storage());
        }
    }
    if file
        .default_preset_id
        .as_deref()
        .is_some_and(|id| !ids.contains(id))
    {
        return Err(ApiError::storage());
    }
    Ok(file)
}

fn write_presets(root: &FilePath, file: &TeamPresetsFile) -> Result<(), ApiError> {
    let bytes = serde_json::to_vec(file).map_err(|_| ApiError::storage())?;
    if bytes.len() > MAX_BYTES {
        return Err(too_large());
    }
    let path = root.join(PRESETS_FILE);
    let temporary = root.join(format!("{}.tmp", fresh_id("team-presets-")?));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut output = options.open(&temporary).map_err(|_| ApiError::storage())?;
    let result = output.write_all(&bytes).and_then(|()| output.sync_all());
    drop(output);
    if result.and_then(|()| fs::rename(&temporary, &path)).is_err() {
        let _ = fs::remove_file(&temporary);
        return Err(ApiError::storage());
    }
    Ok(())
}

async fn store_operation<T: Send + 'static>(
    agents: &AgentDirectory,
    operation: impl FnOnce(&FilePath) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let configuration = agents.resources().ok_or(ApiError {
        status: StatusCode::SERVICE_UNAVAILABLE,
        code: "agent_config_unavailable",
        message: "Agent 配置存储尚未就绪，请稍后重试。",
    })?;
    tokio::task::spawn_blocking(move || {
        let _gate = STORE_GATE.lock().map_err(|_| ApiError::storage())?;
        let _lock = lock_store(configuration.private_root())?;
        operation(configuration.private_root())
    })
    .await
    .map_err(|_| ApiError::storage())?
}

#[derive(Debug)]
struct StoreLock(fs::File);

impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn lock_store(root: &FilePath) -> Result<StoreLock, ApiError> {
    // Several Lab processes may share the user-level configuration directory.
    // Lock a stable sibling, since atomically replacing the JSON changes its inode.
    let path = root.join("team-presets.lock");
    match fs::symlink_metadata(&path) {
        Ok(metadata)
            if metadata.is_file()
                && !metadata.file_type().is_symlink()
                && crate::server::single_link(&path) => {}
        Ok(_) => return Err(ApiError::storage()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(ApiError::storage()),
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(path).map_err(|_| ApiError::storage())?;
    match file.try_lock() {
        Ok(()) => Ok(StoreLock(file)),
        Err(fs::TryLockError::WouldBlock) => Err(ApiError::busy()),
        Err(fs::TryLockError::Error(_)) => Err(ApiError::storage()),
    }
}

fn create_preset(root: &FilePath, input: PresetInput) -> Result<TeamPreset, ApiError> {
    let input = input.normalize()?;
    let mut file = read_presets(root)?;
    if file.items.len() >= MAX_PRESETS {
        return Err(ApiError {
            status: StatusCode::CONFLICT,
            code: "team_preset_limit",
            message: "最多保存 64 套团队预设，请先删除不再使用的预设。",
        });
    }
    let now = now_ms()?;
    let preset = input.into_preset(fresh_id("team-preset-")?, now, now);
    file.items.push(preset.clone());
    write_presets(root, &file)?;
    Ok(preset)
}

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route("/api/v1/agent-config/team-presets", get(list).post(create))
        .route(
            "/api/v1/agent-config/team-presets/default",
            put(set_default),
        )
        .route(
            "/api/v1/agent-config/team-presets/{id}",
            put(update).delete(remove),
        )
        .route("/api/v1/projects/{project}/team/apply-preset", post(apply))
        .route(
            "/api/v1/projects/{project}/team/save-as-preset",
            post(save_as),
        )
        // Explicit aliases also work when this router is merged at server.rs,
        // outside the legacy conversation forwarding router in projects.rs.
        .route(
            "/api/v1/projects/{project}/conversations/{conversation}/team/apply-preset",
            post(apply),
        )
        .route(
            "/api/v1/projects/{project}/conversations/{conversation}/team/save-as-preset",
            post(save_as),
        )
        .layer(DefaultBodyLimit::max(MAX_BYTES))
}

async fn list(State(manager): State<Arc<Projects>>) -> Result<Json<Value>, ApiError> {
    store_operation(&manager.agents, |root| {
        let file = read_presets(root)?;
        Ok(Json(
            json!({"default_preset_id": file.default_preset_id, "items": file.items}),
        ))
    })
    .await
}

async fn create(
    State(manager): State<Arc<Projects>>,
    body: Result<Json<PresetInput>, JsonRejection>,
) -> Result<Json<TeamPreset>, ApiError> {
    let input = json_body(body)?.normalize()?;
    store_operation(&manager.agents, move |root| {
        create_preset(root, input).map(Json)
    })
    .await
}

async fn update(
    State(manager): State<Arc<Projects>>,
    Path(id): Path<String>,
    body: Result<Json<PresetInput>, JsonRejection>,
) -> Result<Json<TeamPreset>, ApiError> {
    crate::dto::identity(&id)?;
    let input = json_body(body)?.normalize()?;
    store_operation(&manager.agents, move |root| {
        let mut file = read_presets(root)?;
        let existing = file
            .items
            .iter_mut()
            .find(|preset| preset.id == id)
            .ok_or_else(ApiError::not_found)?;
        let updated_at_ms = now_ms()?.max(existing.updated_at_ms);
        let preset = input.into_preset(id, existing.created_at_ms, updated_at_ms);
        *existing = preset.clone();
        write_presets(root, &file)?;
        Ok(Json(preset))
    })
    .await
}

async fn remove(
    State(manager): State<Arc<Projects>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&id)?;
    store_operation(&manager.agents, move |root| {
        let mut file = read_presets(root)?;
        let index = file
            .items
            .iter()
            .position(|preset| preset.id == id)
            .ok_or_else(ApiError::not_found)?;
        file.items.remove(index);
        if file.default_preset_id.as_deref() == Some(id.as_str()) {
            file.default_preset_id = None;
        }
        write_presets(root, &file)?;
        Ok(Json(
            json!({"deleted": true, "id": id, "default_preset_id": file.default_preset_id}),
        ))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DefaultPreset {
    preset_id: Option<String>,
}

async fn set_default(
    State(manager): State<Arc<Projects>>,
    body: Result<Json<DefaultPreset>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let body = json_body(body)?;
    if let Some(id) = &body.preset_id {
        crate::dto::identity(id)?;
    }
    store_operation(&manager.agents, move |root| {
        let mut file = read_presets(root)?;
        if body
            .preset_id
            .as_ref()
            .is_some_and(|id| !file.items.iter().any(|preset| &preset.id == id))
        {
            return Err(ApiError::not_found());
        }
        file.default_preset_id = body.preset_id;
        write_presets(root, &file)?;
        Ok(Json(json!({"default_preset_id": file.default_preset_id})))
    })
    .await
}

#[derive(Deserialize)]
struct OwnerPath {
    project: String,
    conversation: Option<String>,
}

impl OwnerPath {
    fn owner(&self, manager: &Projects) -> Result<AppState, ApiError> {
        match &self.conversation {
            Some(conversation) => manager.conversation(&self.project, conversation),
            None => manager.project(&self.project),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplyPreset {
    command_id: String,
    preset_id: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct ApplyPresetResponse {
    pub applied_preset_id: String,
    pub applied_preset_name: String,
    pub recommended_coordinator_instance_id: Option<String>,
    pub control_mode: Option<ControlMode>,
    pub team: Team,
}

/// Copies values into this owner's private preferences. The caller holds the
/// owner lock (HTTP uses AppState::inspect). Coordinator selection and control
/// mode remain explicit decisions at their existing entry points.
pub(crate) fn apply_preset_to_owner(
    owner: &mut ProjectController,
    agents: &AgentDirectory,
    command_id: &str,
    preset: &TeamPreset,
) -> Result<ApplyPresetResponse, ApiError> {
    crate::dto::identity(command_id)?;
    validate_preset(preset)?;
    agent_config::write_team_preferences_in(
        owner.private_state(),
        agent_config::CONVERSATION_TEAM_PREFERENCES_FILE,
        TeamPreferences {
            mode: preset.mode,
            members: preset.members.clone(),
        },
    )?;
    if let Some(limit) = preset.parallel_limit {
        owner.set_parallel_limit(&format!("{command_id}-preset-parallel"), Some(limit))?;
    }
    crate::team::assemble_team(owner, agents, command_id)?;
    let state = owner.state()?;
    let recommended_coordinator_instance_id = if state.coordinator.is_none() {
        preset.coordinator_runtime.as_deref().and_then(|runtime| {
            state
                .instances
                .values()
                .filter(|instance| {
                    instance.runtime.as_str() == runtime && owner.can_coordinate(instance)
                })
                .min_by_key(|instance| {
                    (
                        preset.coordinator_model.is_some()
                            && instance.model != preset.coordinator_model,
                        instance.instance_id != format!("auto-{runtime}"),
                    )
                })
                .map(|instance| instance.instance_id.clone())
        })
    } else {
        None
    };
    Ok(ApplyPresetResponse {
        applied_preset_id: preset.id.clone(),
        applied_preset_name: preset.name.clone(),
        recommended_coordinator_instance_id,
        control_mode: preset.control_mode,
        team: owner.team()?,
    })
}

async fn apply(
    State(manager): State<Arc<Projects>>,
    Path(path): Path<OwnerPath>,
    body: Result<Json<ApplyPreset>, JsonRejection>,
) -> Result<Json<ApplyPresetResponse>, ApiError> {
    let ApplyPreset {
        command_id,
        preset_id,
    } = json_body(body)?;
    crate::dto::identity(&command_id)?;
    crate::dto::identity(&preset_id)?;
    let preset = store_operation(&manager.agents, move |root| {
        read_presets(root)?
            .items
            .into_iter()
            .find(|preset| preset.id == preset_id)
            .ok_or_else(ApiError::not_found)
    })
    .await?;
    let agents = manager.agents.clone();
    path.owner(&manager)?
        .inspect(move |owner| apply_preset_to_owner(owner, &agents, &command_id, &preset).map(Json))
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveAsPreset {
    name: String,
    description: Option<String>,
}

fn capture_preset(
    owner: &ProjectController,
    agents: &AgentDirectory,
    body: SaveAsPreset,
) -> Result<PresetInput, ApiError> {
    let state = owner.state()?;
    let team = owner.team()?;
    let coordinator = state
        .coordinator
        .as_ref()
        .and_then(|selected| state.instances.get(&selected.instance_id));
    let mut instance_ids: BTreeSet<&str> = team
        .members
        .iter()
        .map(|member| member.instance_id.as_str())
        .collect();
    if let Some(instance) = coordinator {
        instance_ids.insert(&instance.instance_id);
    }
    let model = |instance: &prismlab_collaboration::AgentInstance| {
        instance
            .model
            .clone()
            .or_else(|| crate::models::configured_model_for_instance(owner, agents, instance))
    };
    let mut members = BTreeMap::new();
    for id in instance_ids {
        let instance = state.instances.get(id).ok_or_else(ApiError::storage)?;
        let preference = TeamMemberPreference {
            enabled: true,
            default_model: model(instance),
            role_description: instance.role_description.clone(),
        };
        let runtime = instance.runtime.as_str().to_owned();
        if members
            .get(&runtime)
            .is_some_and(|previous| previous != &preference)
        {
            return Err(ApiError {
                status: StatusCode::CONFLICT,
                code: "team_preset_runtime_conflict",
                message: "当前团队含同一运行时的不同模型或分工；预设每个运行时只能保存一份成员配置，请通过预设编辑入口指定配置。",
            });
        }
        members.insert(runtime, preference);
    }
    PresetInput {
        name: body.name,
        description: body.description,
        coordinator_runtime: coordinator.map(|instance| instance.runtime.as_str().to_owned()),
        coordinator_model: coordinator.and_then(model),
        control_mode: Some(state.mode),
        parallel_limit: Some(
            team.parallel_limit
                .try_into()
                .map_err(|_| ApiError::storage())?,
        ),
        // Capture the roster now, rather than enrolling future installations.
        mode: TeamPreferenceMode::Selected,
        members,
    }
    .normalize()
}

async fn save_as(
    State(manager): State<Arc<Projects>>,
    Path(path): Path<OwnerPath>,
    body: Result<Json<SaveAsPreset>, JsonRejection>,
) -> Result<Json<TeamPreset>, ApiError> {
    let mut body = json_body(body)?;
    body.name = valid_name(&body.name)?;
    validate_description(body.description.as_deref())?;
    let agents = manager.agents.clone();
    let input = path
        .owner(&manager)?
        .inspect(move |owner| capture_preset(owner, &agents, body))
        .await?;
    store_operation(&manager.agents, move |root| {
        create_preset(root, input).map(Json)
    })
    .await
}

#[cfg(test)]
#[path = "tests/team_presets_http.rs"]
mod tests;
