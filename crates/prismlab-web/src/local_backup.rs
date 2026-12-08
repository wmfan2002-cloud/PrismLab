//! User-confirmed local backups and same-path offline recovery. The short
//! service fence captures Lab stores together; publication happens after it.
//! Credential-bearing native homes are never a capture source.

mod database;
mod files;
mod restore;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path as FsPath, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use prismlab_collaboration::{ConversationRegistration, DEFAULT_CONVERSATION, ProjectRegistration};
use prismlab_host::agent_config::ConfigBackupCapture;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    error::ApiError,
    projects::Projects,
    service::{Context, Phase},
};

pub const LOCAL_BACKUP_ARGUMENT: &str = "--local-backup";
pub const MAX_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;
const MAX_FILE_BYTES: usize = 256 * 1024 * 1024;
const MAX_CAPTURE_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_FILES: usize = 100_000;
const FORMAT: u32 = 1;
const CATALOG_LOCK: &str = ".prismlab-catalog-owner.lock";

fn failure(code: &'static str, message: &'static str) -> ApiError {
    ApiError {
        status: StatusCode::CONFLICT,
        code,
        message,
    }
}
fn storage() -> ApiError {
    ApiError {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        code: "local_backup_storage",
        message: "本机备份或恢复资料未能完整读写，请保留原目录并核对回执。",
    }
}
fn stale() -> ApiError {
    failure(
        "local_backup_changed",
        "备份范围或恢复目标已变化，请重新预览后确认。",
    )
}
fn now() -> Result<u64, ApiError> {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| storage())?
            .as_millis(),
    )
    .map_err(|_| storage())
}

/// Run before channel initialization, WorkspaceLease or SQLite opening. Resolve
/// the same catalog as Projects::new without creating directories or owners.
pub(crate) fn check_startup_restore(config: &crate::Config) -> Result<(), ApiError> {
    let private = files::checked_path(&config.private_state)?;
    let catalog = private
        .parent()
        .ok_or_else(storage)?
        .join("project-registry");
    restore::reject_unfinished(&files::checked_path(&catalog)?)
}

pub(crate) use files::OwnerLock as CatalogOwnerLock;

/// One authority for the shared Project catalog throughout a service's life.
/// Offline recovery acquires this exact persistent empty lock, plus every
/// workspace/private/conversation owner for compatibility with older services.
pub(crate) fn acquire_catalog_owner(root: &FsPath) -> Result<Arc<CatalogOwnerLock>, ApiError> {
    files::ensure_private_root(root)?;
    let owner = Arc::new(files::owner(&root.join(CATALOG_LOCK))?);
    restore::reject_unfinished(root)?;
    Ok(owner)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    configuration: bool,
    lab_state: bool,
}
impl Selection {
    fn validate(&self) -> Result<(), ApiError> {
        if !self.configuration && !self.lab_state {
            Err(ApiError::invalid())
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProjectScope {
    registration: ProjectRegistration,
    conversations: Vec<ConversationRegistration>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    catalog_root: PathBuf,
    configuration_root: Option<PathBuf>,
    projects: Vec<ProjectScope>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Machine {
    os: String,
    architecture: String,
    host: String,
    user_directory: PathBuf,
}
impl Machine {
    fn current() -> Result<Self, ApiError> {
        let user_directory = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
            .map(PathBuf::from)
            .ok_or_else(storage)?;
        let host = std::env::var(if cfg!(windows) {
            "COMPUTERNAME"
        } else {
            "HOSTNAME"
        })
        .unwrap_or_default();
        Ok(Self {
            os: std::env::consts::OS.into(),
            architecture: std::env::consts::ARCH.into(),
            host,
            user_directory: files::checked_path(&user_directory)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DatabaseKind {
    Registry,
    Templates,
    Application,
    Collaboration,
    Drafts,
}
impl DatabaseKind {
    fn name(self) -> &'static str {
        match self {
            Self::Registry => "projects.sqlite",
            Self::Templates => "templates.sqlite",
            Self::Application => "lab.sqlite",
            Self::Collaboration => "collaboration.sqlite",
            Self::Drafts => "ui-drafts.sqlite",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum FileRole {
    CatalogDatabase {
        database: DatabaseKind,
    },
    ProjectDatabase {
        project_id: String,
        conversation_id: String,
        database: DatabaseKind,
    },
    Binding {
        project_id: String,
        conversation_id: String,
        location: String,
    },
    Material {
        project_id: String,
        conversation_id: String,
        published: bool,
        name: String,
    },
    ProjectDocument {
        project_id: String,
        name: String,
    },
    CatalogDocument {
        name: String,
    },
    NativeBinding {
        project_id: String,
        conversation_id: String,
        profile: String,
        session_id: String,
        native_id: String,
        runtime: String,
        binding: String,
    },
    PublicConfiguration,
}

fn project_scope<'a>(scope: &'a Scope, id: &str) -> Result<&'a ProjectScope, ApiError> {
    crate::dto::identity(id)?;
    scope
        .projects
        .iter()
        .find(|project| project.registration.project_id == id)
        .ok_or_else(stale)
}

fn conversation_root(
    scope: &Scope,
    project: &str,
    conversation: &str,
) -> Result<PathBuf, ApiError> {
    crate::dto::identity(conversation)?;
    let project = project_scope(scope, project)?;
    if !project
        .conversations
        .iter()
        .any(|value| value.conversation_id == conversation)
    {
        return Err(stale());
    }
    Ok(if conversation == DEFAULT_CONVERSATION {
        project.registration.private_state.clone()
    } else {
        project
            .registration
            .private_state
            .join("conversations")
            .join(conversation)
    })
}

impl FileRole {
    fn path(&self, scope: &Scope) -> Result<Option<PathBuf>, ApiError> {
        let path = match self {
            Self::CatalogDatabase { database }
                if matches!(database, DatabaseKind::Registry | DatabaseKind::Templates) =>
            {
                scope.catalog_root.join(database.name())
            }
            Self::ProjectDatabase {
                project_id,
                conversation_id,
                database,
            } if matches!(
                database,
                DatabaseKind::Application | DatabaseKind::Collaboration | DatabaseKind::Drafts
            ) =>
            {
                if *database == DatabaseKind::Drafts && conversation_id != DEFAULT_CONVERSATION {
                    return Err(stale());
                }
                conversation_root(scope, project_id, conversation_id)?.join(database.name())
            }
            Self::Binding {
                project_id,
                conversation_id,
                location,
            } => {
                let project = project_scope(scope, project_id)?;
                match location.as_str() {
                    "workspace" if conversation_id == DEFAULT_CONVERSATION => {
                        prismlab_host::workspace_lock_dir(&project.registration.workspace)
                            .map_err(|_| storage())?
                            .join("owner.json")
                    }
                    "private" if conversation_id == DEFAULT_CONVERSATION => project
                        .registration
                        .private_state
                        .join(".prismlab-private.json"),
                    "conversation" if conversation_id != DEFAULT_CONVERSATION => {
                        conversation_root(scope, project_id, conversation_id)?
                            .join(".prismlab-conversation.json")
                    }
                    _ => return Err(stale()),
                }
            }
            Self::Material {
                project_id,
                conversation_id,
                published,
                name,
            } => {
                if !name.starts_with("content-")
                    || name.len() <= 8
                    || !name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                {
                    return Err(stale());
                }
                if *published && conversation_id != DEFAULT_CONVERSATION {
                    return Err(stale());
                }
                conversation_root(scope, project_id, conversation_id)?
                    .join(if *published {
                        "published-material-content"
                    } else {
                        "material-content"
                    })
                    .join(name)
            }
            Self::ProjectDocument { project_id, name }
                if matches!(
                    name.as_str(),
                    "recent-failures.json"
                        | "primary-conversation.json"
                        | "conversation-flags.json"
                ) =>
            {
                project_scope(scope, project_id)?
                    .registration
                    .private_state
                    .join(name)
            }
            Self::CatalogDocument { name } if name == "concurrency.json" => {
                scope.catalog_root.join(name)
            }
            Self::NativeBinding {
                project_id,
                conversation_id,
                profile,
                session_id,
                native_id,
                binding,
                ..
            } => {
                crate::dto::identity(session_id)?;
                let pieces = profile.split('/').collect::<Vec<_>>();
                if pieces.len() != 3
                    || pieces[0] != "native"
                    || !pieces[1].starts_with("instance-")
                    || !(pieces[2].starts_with("source-") || pieces[2].starts_with("profile-"))
                    || pieces.iter().any(|piece| {
                        !piece
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                    })
                {
                    return Err(stale());
                }
                let root = conversation_root(scope, project_id, conversation_id)?.join(profile);
                match binding.as_str() {
                    "direct" => root
                        .join("direct-sessions")
                        .join(format!("{session_id}.json")),
                    "pi" => {
                        crate::dto::identity(native_id)?;
                        root.join("pi-sessions").join(format!("{native_id}.json"))
                    }
                    _ => return Err(stale()),
                }
            }
            Self::PublicConfiguration => return Ok(None),
            _ => return Err(stale()),
        };
        Ok(Some(files::checked_path(&path)?))
    }
    fn legacy_workspace_binding_path(&self, scope: &Scope) -> Result<Option<PathBuf>, ApiError> {
        match self {
            Self::Binding {
                project_id,
                conversation_id,
                location,
            } if location == "workspace" && conversation_id == DEFAULT_CONVERSATION => {
                let project = project_scope(scope, project_id)?;
                Ok(Some(files::checked_path(
                    &project.registration.workspace.join(".prismlab-owner.json"),
                )?))
            }
            _ => Ok(None),
        }
    }
    fn database(&self) -> Option<DatabaseKind> {
        match self {
            Self::CatalogDatabase { database } | Self::ProjectDatabase { database, .. } => {
                Some(*database)
            }
            _ => None,
        }
    }
    fn selected(&self, selection: &Selection) -> bool {
        match self {
            Self::PublicConfiguration
            | Self::CatalogDocument { .. }
            | Self::CatalogDatabase {
                database: DatabaseKind::Templates,
            } => selection.configuration,
            _ => selection.lab_state,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    role: FileRole,
    payload: String,
    status: String,
    bytes: u64,
    sha256: Option<String>,
    database: Option<database::DatabaseIdentity>,
    sanitized_fields: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: String,
    schema_version: u32,
    backup_id: String,
    created_at_ms: u64,
    product_version: String,
    source_pid: u32,
    machine: Machine,
    selection: Selection,
    scope: Scope,
    entries: Vec<Entry>,
    excluded: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BackupPreview {
    preview_id: String,
    created_at_ms: u64,
    expires_at_ms: u64,
    selection: Selection,
    scope: Scope,
    schemas: BTreeMap<String, Option<database::DatabaseIdentity>>,
    file_count: usize,
    estimated_source_bytes: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CaptureRequest {
    preview_id: String,
    confirmed: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoreRequest {
    backup_id: String,
}

pub(crate) fn routes(context: Context) -> Router {
    Router::new()
        .route("/api/v1/local-backups", get(list))
        .route("/api/v1/local-backups/preview", post(preview))
        .route("/api/v1/local-backups/create", post(create))
        .route(
            "/api/v1/local-backups/restore-preview",
            post(restore_preview),
        )
        .with_state(context)
}

fn scope(manager: &Projects) -> Result<Scope, ApiError> {
    let registry = manager.registry.lock().map_err(|_| storage())?;
    let projects = registry
        .list()?
        .into_iter()
        .map(|registration| {
            Ok(ProjectScope {
                conversations: registry.conversations(&registration.project_id)?,
                registration,
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    Ok(Scope {
        catalog_root: registry.private_root().to_owned(),
        configuration_root: manager
            .agents
            .resources()
            .map(|configuration| configuration.private_root().to_owned()),
        projects,
    })
}

fn backup_directory(scope: &Scope) -> Result<PathBuf, ApiError> {
    Ok(scope
        .catalog_root
        .parent()
        .ok_or_else(storage)?
        .join("local-backups"))
}
fn operations_directory(scope: &Scope) -> Result<PathBuf, ApiError> {
    Ok(scope
        .catalog_root
        .parent()
        .ok_or_else(storage)?
        .join("local-restores"))
}

fn preview_path(scope: &Scope, id: &str) -> Result<PathBuf, ApiError> {
    crate::dto::identity(id)?;
    Ok(operations_directory(scope)?.join(format!("backup-preview-{id}.json")))
}

fn manifest_path(scope: &Scope, id: &str) -> Result<PathBuf, ApiError> {
    crate::dto::identity(id)?;
    if !id.starts_with("backup-") {
        return Err(ApiError::invalid());
    }
    Ok(backup_directory(scope)?.join(id).join("manifest.json"))
}

fn payload_name(index: usize, role: &FileRole) -> String {
    format!(
        "files/{index:06}.{}",
        if role.database().is_some() {
            "sqlite"
        } else {
            "data"
        }
    )
}

fn fixed_roles(scope: &Scope, selection: &Selection) -> Vec<FileRole> {
    let mut roles = vec![
        FileRole::CatalogDatabase {
            database: DatabaseKind::Registry,
        },
        FileRole::CatalogDatabase {
            database: DatabaseKind::Templates,
        },
        FileRole::CatalogDocument {
            name: "concurrency.json".into(),
        },
        FileRole::PublicConfiguration,
    ];
    if selection.lab_state {
        for project in &scope.projects {
            let id = &project.registration.project_id;
            for location in ["workspace", "private"] {
                roles.push(FileRole::Binding {
                    project_id: id.clone(),
                    conversation_id: DEFAULT_CONVERSATION.into(),
                    location: location.into(),
                });
            }
            roles.push(FileRole::ProjectDocument {
                project_id: id.clone(),
                name: "recent-failures.json".into(),
            });
            roles.push(FileRole::ProjectDatabase {
                project_id: id.clone(),
                conversation_id: DEFAULT_CONVERSATION.into(),
                database: DatabaseKind::Drafts,
            });
            for conversation in &project.conversations {
                let conversation_id = &conversation.conversation_id;
                for database in [DatabaseKind::Application, DatabaseKind::Collaboration] {
                    roles.push(FileRole::ProjectDatabase {
                        project_id: id.clone(),
                        conversation_id: conversation_id.clone(),
                        database,
                    });
                }
                if conversation_id != DEFAULT_CONVERSATION {
                    roles.push(FileRole::Binding {
                        project_id: id.clone(),
                        conversation_id: conversation_id.clone(),
                        location: "conversation".into(),
                    });
                }
            }
        }
    }
    roles.retain(|role| role.selected(selection));
    roles
}

fn roles(scope: &Scope, selection: &Selection) -> Result<Vec<FileRole>, ApiError> {
    if selection.configuration && scope.configuration_root.is_none() {
        return Err(failure(
            "backup_configuration_unavailable",
            "渠道及资源配置尚未载入，请稍后重试；Lab 状态可以单独备份。",
        ));
    }
    let mut roles = fixed_roles(scope, selection);
    if selection.lab_state {
        for project in &scope.projects {
            let id = &project.registration.project_id;
            let has_primary_marker = files::existing(
                &project
                    .registration
                    .private_state
                    .join("primary-conversation.json"),
            )?
            .is_some();
            if has_primary_marker {
                roles.push(FileRole::ProjectDocument {
                    project_id: id.clone(),
                    name: "primary-conversation.json".into(),
                });
                roles.push(FileRole::ProjectDocument {
                    project_id: id.clone(),
                    name: "conversation-flags.json".into(),
                });
            }
            for conversation in &project.conversations {
                let conversation_id = &conversation.conversation_id;
                roles.extend(native_bindings(scope, id, conversation_id)?);
                for published in [false, true] {
                    if published && conversation_id != DEFAULT_CONVERSATION {
                        continue;
                    }
                    let root = conversation_root(scope, id, conversation_id)?.join(if published {
                        "published-material-content"
                    } else {
                        "material-content"
                    });
                    if files::directory(&root)? {
                        let mut names = fs::read_dir(&root)
                            .map_err(|_| storage())?
                            .map(|entry| {
                                entry.map_err(|_| storage()).and_then(|entry| {
                                    entry.file_name().into_string().map_err(|_| storage())
                                })
                            })
                            .collect::<Result<Vec<_>, _>>()?;
                        names.sort();
                        for name in names {
                            roles.push(FileRole::Material {
                                project_id: id.clone(),
                                conversation_id: conversation_id.clone(),
                                published,
                                name,
                            });
                        }
                    }
                }
            }
        }
    }
    if roles.len() > MAX_FILES {
        return Err(failure(
            "backup_capacity",
            "Lab 保存文件数超过本机备份上限，请减少范围后重新预览。",
        ));
    }
    Ok(roles)
}

/// Read only the Lab's recorded support-directory identities. Native histories
/// and configuration directories are not traversed to find these markers.
fn native_bindings(
    scope: &Scope,
    project_id: &str,
    conversation_id: &str,
) -> Result<Vec<FileRole>, ApiError> {
    let root = conversation_root(scope, project_id, conversation_id)?;
    let Some(reader) = prismlab_collaboration::read_private_database(&root, "lab.sqlite")? else {
        return Ok(vec![]);
    };
    if database::identity(&reader, DatabaseKind::Application)?.schema < 2 {
        return Ok(vec![]);
    }
    let mut query = reader
        .prepare("SELECT record FROM session_records ORDER BY id")
        .map_err(|_| storage())?;
    let records = query
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|_| storage())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| storage())?;
    let mut roles = vec![];
    for record in records {
        let record: prismlab_application::SessionRecord =
            serde_json::from_str(&record).map_err(|_| storage())?;
        if record.intent.project != project_id {
            return Err(stale());
        }
        let profile_root = files::checked_path(&record.intent.private_state_dir)?;
        let root = files::checked_path(&root)?;
        let Ok(relative) = profile_root.strip_prefix(&root) else {
            continue;
        };
        let profile = relative.to_string_lossy().replace('\\', "/");
        let pieces = profile.split('/').collect::<Vec<_>>();
        if pieces.len() != 3 || pieces[0] != "native" {
            continue;
        }
        let native_id = record.native_session_id.unwrap_or_default();
        if matches!(record.intent.runtime.as_str(), "codex" | "claude") {
            roles.push(FileRole::NativeBinding {
                project_id: project_id.into(),
                conversation_id: conversation_id.into(),
                profile,
                session_id: record.session_id,
                native_id,
                runtime: record.intent.runtime,
                binding: "direct".into(),
            });
        } else if crate::dto::identity(&native_id).is_ok() {
            let role = FileRole::NativeBinding {
                project_id: project_id.into(),
                conversation_id: conversation_id.into(),
                profile,
                session_id: record.session_id,
                native_id,
                runtime: record.intent.runtime,
                binding: "pi".into(),
            };
            // ACP sessions do not have a Pi marker; absence is not a reason to
            // enumerate their native profile directories.
            if files::existing(role.path(scope)?.as_deref().ok_or_else(storage)?)?.is_some() {
                roles.push(role);
            }
        }
    }
    reader.verify_paths()?;
    Ok(roles)
}

fn validate_native_marker(bytes: &[u8], role: &FileRole) -> Result<(), ApiError> {
    let FileRole::NativeBinding {
        session_id,
        native_id,
        runtime,
        binding,
        ..
    } = role
    else {
        return Ok(());
    };
    let value: Value = serde_json::from_slice(bytes).map_err(|_| storage())?;
    if binding == "direct" {
        if value.as_object().is_none_or(|object| object.len() != 3)
            || value["format"] != 1
            || value["runtime"].as_str() != Some(runtime)
            || value["native_config_root"]
                .as_str()
                .is_none_or(|path| !FsPath::new(path).is_absolute())
        {
            return Err(stale());
        }
    } else {
        let format = value["format"].as_u64().ok_or_else(stale)?;
        if !matches!(format, 1 | 2)
            || value
                .as_object()
                .is_none_or(|object| object.len() != if format == 1 { 4 } else { 5 })
            || value["lab_session"].as_str() != Some(session_id)
            || value["native_session"].as_str() != Some(native_id)
            || value["record"]
                .as_str()
                .is_none_or(|path| !FsPath::new(path).is_absolute())
            || (format == 2 && !value["prompt_attempted"].is_boolean())
        {
            return Err(stale());
        }
    }
    Ok(())
}

fn schemas(
    scope: &Scope,
    selection: &Selection,
) -> Result<BTreeMap<String, Option<database::DatabaseIdentity>>, ApiError> {
    let mut result = BTreeMap::new();
    for role in roles(scope, selection)?
        .iter()
        .filter(|role| role.database().is_some())
    {
        let path = role.path(scope)?.ok_or_else(storage)?;
        let identity = database::inspect(&path, role.database().ok_or_else(storage)?)?;
        if let FileRole::ProjectDatabase { project_id, .. } = role
            && identity
                .as_ref()
                .is_some_and(|identity| identity.project_id.as_ref() != Some(project_id))
        {
            return Err(stale());
        }
        result.insert(path.to_string_lossy().into_owned(), identity);
    }
    Ok(result)
}

async fn list(State(context): State<Context>) -> Result<Json<Value>, ApiError> {
    tokio::task::spawn_blocking(move || {
        let scope = scope(&context.projects)?;
        let root = backup_directory(&scope)?;
        let mut items = vec![];
        if files::directory(&root)? {
            for entry in fs::read_dir(&root).map_err(|_| storage())? {
                let entry = entry.map_err(|_| storage())?;
                let Some(id) = entry.file_name().to_str().map(str::to_owned) else { continue; };
                if !id.starts_with("backup-") || crate::dto::identity(&id).is_err() || !files::directory(&entry.path())? { continue; }
                let Some(manifest) = files::read_json::<Manifest>(&entry.path().join("manifest.json"))? else { continue; };
                validate_manifest(&manifest)?;
                items.push(manifest_summary(&manifest, &entry.path().join("manifest.json")));
            }
        }
        items.sort_by(|left, right| right["created_at_ms"].as_str().cmp(&left["created_at_ms"].as_str()));
        let last_restore = restore::last_receipt(&scope.catalog_root)?;
        Ok(Json(json!({"directory":root,"configuration_available":scope.configuration_root.is_some(), "items":items,"last_restore":last_restore})))
    }).await.map_err(|_| storage())?
}

async fn preview(
    State(context): State<Context>,
    Json(selection): Json<Selection>,
) -> Result<Json<Value>, ApiError> {
    selection.validate()?;
    let guard = context
        .service
        .gate
        .clone()
        .try_write_owned()
        .map_err(|_| ApiError::busy())?;
    if context.service.phase()? != Phase::Running {
        return Err(failure(
            "service_stopping",
            "服务正在退出，连接恢复后再建立备份。",
        ));
    }
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        let scope = scope(&context.projects)?;
        let mut estimated_source_bytes = 0u64;
        let roles = roles(&scope, &selection)?;
        for role in &roles {
            if let Some(path) = role.path(&scope)? {
                let file = match files::existing(&path)? {
                    Some(file) => Some(file),
                    None => match role.legacy_workspace_binding_path(&scope)? {
                        Some(legacy) => files::existing(&legacy)?,
                        None => None,
                    },
                };
                if let Some(file) = file {
                    estimated_source_bytes = estimated_source_bytes
                        .saturating_add(file.metadata().map_err(|_| storage())?.len());
                }
            }
        }
        let created = now()?;
        let preview = BackupPreview { preview_id: prismlab_collaboration::fresh_id("preview-")?, created_at_ms: created, expires_at_ms: created.saturating_add(10 * 60 * 1000),
            file_count: roles.len(), schemas: schemas(&scope, &selection)?, selection, scope, estimated_source_bytes };
        files::ensure_private_root(&operations_directory(&preview.scope)?)?;
        files::write_json_new(&preview_path(&preview.scope, &preview.preview_id)?, &preview)?;
        Ok(Json(json!({"preview_id":preview.preview_id,"selection":preview.selection,"projects":preview.scope.projects.iter().map(|project| &project.registration).collect::<Vec<_>>(),
            "file_count":preview.file_count,"estimated_source_bytes":preview.estimated_source_bytes.to_string(),"schemas":preview.schemas,
            "directory":backup_directory(&preview.scope)?,"expires_at_ms":preview.expires_at_ms.to_string(),
            "content":["已保存的渠道与资源公开配置、Skills 及模板","Lab 计划、任务、消息、输入回执、登记会话与草稿","Lab 已持有的资料版本与发布副本"],
            "excluded":["API 密钥、MCP 参数／环境／请求头值及 OAuth 凭据","Agent 原生配置、登录与会话正文目录","用户工作区中的普通文件"],
            "credential_restore":"相同本机连接保留当前凭据；缺值或连接含义变化会逐项列出。"})))
    }).await.map_err(|_| storage())?
}

enum CapturedContent {
    Database(database::CapturedDatabase),
    Bytes(Vec<u8>),
    Missing,
    Excluded,
}
struct Capture {
    manifest: Manifest,
    content: Vec<CapturedContent>,
    filter: Option<ConfigBackupCapture>,
}

async fn create(
    State(context): State<Context>,
    Json(request): Json<CaptureRequest>,
) -> Result<Json<Value>, ApiError> {
    if !request.confirmed {
        return Err(ApiError::invalid());
    }
    crate::dto::identity(&request.preview_id)?;
    let guard = context
        .service
        .gate
        .clone()
        .try_write_owned()
        .map_err(|_| ApiError::busy())?;
    if context.service.phase()? != Phase::Running {
        return Err(failure(
            "service_stopping",
            "服务正在退出，请先恢复连接再备份。",
        ));
    }
    tokio::task::spawn_blocking(move || {
        let current = scope(&context.projects)?;
        let preview =
            files::read_json::<BackupPreview>(&preview_path(&current, &request.preview_id)?)?
                .ok_or_else(stale)?;
        let backup_id = format!("backup-{}", request.preview_id);
        let destination = backup_directory(&current)?.join(&backup_id);
        if let Some(manifest) = files::read_json::<Manifest>(&destination.join("manifest.json"))? {
            if manifest.backup_id != backup_id
                || manifest.selection != preview.selection
                || manifest.scope != preview.scope
            {
                return Err(stale());
            }
            validate_manifest(&manifest)?;
            return Ok(Json(manifest_summary(
                &manifest,
                &destination.join("manifest.json"),
            )));
        }
        if now()? > preview.expires_at_ms
            || current != preview.scope
            || schemas(&current, &preview.selection)? != preview.schemas
        {
            return Err(stale());
        }
        let opened = context.projects.opened()?;
        let owners = opened
            .iter()
            .map(|app| app.owned.lock().map_err(|_| storage()))
            .collect::<Result<Vec<_>, _>>()?;
        let _templates = context.projects.templates.lock().map_err(|_| storage())?;
        let _registry = context.projects.registry.lock().map_err(|_| storage())?;
        let mut filter = context
            .projects
            .agents
            .resources()
            .map(|service| service.capture_local_config_backup())
            .transpose()
            .map_err(crate::agent_config::agent_error)?;
        let mut manifest = Manifest {
            format: "prismlab-local-backup".into(),
            schema_version: FORMAT,
            backup_id,
            created_at_ms: now()?,
            product_version: env!("CARGO_PKG_VERSION").into(),
            source_pid: std::process::id(),
            machine: Machine::current()?,
            selection: preview.selection,
            scope: current,
            entries: vec![],
            excluded: vec![
                "native_agent_configuration_and_credentials".into(),
                "native_transcript_directories".into(),
                "raw_private_channel_applied_checks_files".into(),
                "private_mcp_frozen_snapshots".into(),
                "workspace_files".into(),
            ],
        };
        let mut content = vec![];
        let mut total = 0u64;
        for (index, role) in roles(&manifest.scope, &manifest.selection)?
            .into_iter()
            .enumerate()
        {
            let payload = payload_name(index, &role);
            let path = role.path(&manifest.scope)?;
            let captured = if let Some(kind) = role.database() {
                match database::capture(
                    path.as_deref().ok_or_else(storage)?,
                    kind,
                    filter.as_ref(),
                )? {
                    Some(database) => CapturedContent::Database(database),
                    None => CapturedContent::Missing,
                }
            } else if role == FileRole::PublicConfiguration {
                CapturedContent::Bytes(
                    serde_json::to_vec_pretty(&filter.as_ref().ok_or_else(storage)?.snapshot)
                        .map_err(|_| storage())?,
                )
            } else if let Some(bytes) =
                match files::read(path.as_deref().ok_or_else(storage)?, MAX_FILE_BYTES)? {
                    Some(bytes) => Some(bytes),
                    None => match role.legacy_workspace_binding_path(&manifest.scope)? {
                        Some(legacy) => files::read(&legacy, MAX_FILE_BYTES)?,
                        None => None,
                    },
                }
            {
                if matches!(
                    role,
                    FileRole::Material { .. } | FileRole::NativeBinding { .. }
                ) && filter.as_ref().map_or_else(
                    || ConfigBackupCapture::contains_credential_context_bytes(&bytes),
                    |filter| filter.contains_credential_bytes(&bytes),
                ) {
                    // Keep the exact version/digest metadata, not altered bytes
                    // masquerading as that immutable scientific material.
                    CapturedContent::Excluded
                } else {
                    validate_native_marker(&bytes, &role)?;
                    let bytes = if !matches!(
                        role,
                        FileRole::Material { .. } | FileRole::NativeBinding { .. }
                    ) {
                        let text = std::str::from_utf8(&bytes).map_err(|_| storage())?;
                        filter
                            .as_ref()
                            .map_or_else(
                                || ConfigBackupCapture::redact_credential_context(text),
                                |filter| filter.redact_text(text),
                            )
                            .into_bytes()
                    } else {
                        bytes
                    };
                    CapturedContent::Bytes(bytes)
                }
            } else {
                CapturedContent::Missing
            };
            let (status, bytes, database_identity, sanitized_fields) = match &captured {
                CapturedContent::Database(database) => {
                    let count: u64 = database
                        .connection
                        .pragma_query_value(None, "page_count", |row| row.get(0))
                        .map_err(|_| storage())?;
                    let size: u64 = database
                        .connection
                        .pragma_query_value(None, "page_size", |row| row.get(0))
                        .map_err(|_| storage())?;
                    (
                        "present",
                        count.saturating_mul(size),
                        Some(database.identity.clone()),
                        database.sanitized_fields,
                    )
                }
                CapturedContent::Bytes(bytes) => (
                    "present",
                    bytes.len() as u64,
                    None,
                    if role == FileRole::PublicConfiguration {
                        filter
                            .as_ref()
                            .map_or(0, |filter| filter.snapshot.redacted_fields)
                    } else {
                        0
                    },
                ),
                CapturedContent::Missing => ("missing", 0, None, 0),
                CapturedContent::Excluded => ("excluded_sensitive_content", 0, None, 0),
            };
            if bytes > MAX_FILE_BYTES as u64 {
                return Err(failure(
                    "backup_capacity",
                    "单份 Lab 数据超过 256 MiB 备份上限，请减少范围后重新预览。",
                ));
            }
            total = total.saturating_add(bytes);
            if total > MAX_CAPTURE_BYTES {
                return Err(failure(
                    "backup_capacity",
                    "本机配套备份超过 1 GiB 上限，请减少范围后重试。",
                ));
            }
            manifest.entries.push(Entry {
                role,
                payload,
                status: status.into(),
                bytes,
                sha256: None,
                database: database_identity,
                sanitized_fields,
            });
            content.push(captured);
        }
        // Frozen database pages, public configuration and owned immutable
        // material bytes are now in memory. Release entry fences before disk
        // publication; normal work can continue during the bundle write.
        if let Some(filter) = &mut filter {
            filter.release_lock();
        }
        drop(_registry);
        drop(_templates);
        drop(owners);
        drop(guard);
        publish_capture(
            Capture {
                manifest,
                content,
                filter,
            },
            &destination,
        )
        .map(Json)
    })
    .await
    .map_err(|_| storage())?
}

fn publish_capture(capture: Capture, destination: &FsPath) -> Result<Value, ApiError> {
    let Capture {
        mut manifest,
        content,
        filter,
    } = capture;
    drop(filter);
    let root = destination.parent().ok_or_else(storage)?;
    files::ensure_private_root(root)?;
    let staging = root.join(format!(".{}.staging", manifest.backup_id));
    if files::directory(&staging)? || files::directory(destination)? {
        return Err(failure(
            "backup_incomplete_capture",
            "此备份有未发布的暂存目录。请重新预览，创建独立新备份。",
        ));
    }
    files::ensure_directory(&staging)?;
    for (entry, content) in manifest.entries.iter_mut().zip(content) {
        if entry.status != "present" {
            continue;
        }
        let target = staging.join(&entry.payload);
        match content {
            CapturedContent::Database(database) => {
                database::publish(&database.connection, &target)?
            }
            CapturedContent::Bytes(bytes) => files::write_new(&target, &bytes)?,
            _ => return Err(storage()),
        }
        entry.bytes = files::existing(&target)?
            .ok_or_else(storage)?
            .metadata()
            .map_err(|_| storage())?
            .len();
        entry.sha256 = files::digest_file(&target)?;
    }
    validate_manifest(&manifest)?;
    files::write_json_new(&staging.join("manifest.json"), &manifest)?;
    fs::rename(&staging, destination).map_err(|_| storage())?;
    Ok(manifest_summary(
        &manifest,
        &destination.join("manifest.json"),
    ))
}

fn manifest_summary(manifest: &Manifest, path: &FsPath) -> Value {
    json!({"backup_id":manifest.backup_id,"created_at_ms":manifest.created_at_ms.to_string(),"selection":manifest.selection,
        "manifest_path":path,"product_version":manifest.product_version,"file_count":manifest.entries.iter().filter(|entry| entry.status == "present").count(),
        "bytes":manifest.entries.iter().map(|entry| entry.bytes).sum::<u64>().to_string(),
        "project_count":manifest.scope.projects.len(),"sanitized_fields":manifest.entries.iter().map(|entry| entry.sanitized_fields).sum::<usize>(),
        "excluded_sensitive_files":manifest.entries.iter().filter(|entry| entry.status == "excluded_sensitive_content").count()})
}

fn validate_scope(scope: &Scope) -> Result<(), ApiError> {
    let catalog = files::checked_path(&scope.catalog_root)?;
    let mut projects = BTreeSet::new();
    for project in &scope.projects {
        crate::dto::identity(&project.registration.project_id)?;
        if !projects.insert(project.registration.project_id.clone()) {
            return Err(stale());
        }
        let workspace = files::checked_path(&project.registration.workspace)?;
        let private = files::checked_path(&project.registration.private_state)?;
        if workspace.starts_with(&private)
            || private.starts_with(&workspace)
            || workspace.starts_with(&catalog)
            || catalog.starts_with(&workspace)
            || catalog.starts_with(&private)
            || (private.starts_with(&catalog)
                && !files::same_path(&private, &catalog.join(&project.registration.project_id)))
        {
            return Err(stale());
        }
        let mut conversations = BTreeSet::new();
        for conversation in &project.conversations {
            crate::dto::identity(&conversation.conversation_id)?;
            if conversation.project_id != project.registration.project_id
                || !conversations.insert(conversation.conversation_id.clone())
            {
                return Err(stale());
            }
        }
        if !conversations.contains(DEFAULT_CONVERSATION) {
            return Err(stale());
        }
    }
    if let Some(root) = &scope.configuration_root {
        let root = files::checked_path(root)?;
        for project in &scope.projects {
            if root.starts_with(&project.registration.workspace)
                || project.registration.workspace.starts_with(&root)
            {
                return Err(stale());
            }
        }
    }
    Ok(())
}

fn validate_manifest(manifest: &Manifest) -> Result<(), ApiError> {
    if manifest.format != "prismlab-local-backup" || manifest.schema_version != FORMAT {
        return Err(failure(
            "backup_unsupported_schema",
            "备份 manifest 格式不受当前版本支持，未修改恢复目标。",
        ));
    }
    crate::dto::identity(&manifest.backup_id)?;
    if !manifest.backup_id.starts_with("backup-") || manifest.entries.len() > MAX_FILES {
        return Err(stale());
    }
    manifest.selection.validate()?;
    validate_scope(&manifest.scope)?;
    if manifest.selection.configuration && manifest.scope.configuration_root.is_none() {
        return Err(stale());
    }
    let mut paths = BTreeSet::new();
    let mut role_identities = BTreeSet::new();
    let mut total = 0u64;
    for (index, entry) in manifest.entries.iter().enumerate() {
        if entry.payload != payload_name(index, &entry.role)
            || !entry.role.selected(&manifest.selection)
            || !matches!(
                entry.status.as_str(),
                "present" | "missing" | "excluded_sensitive_content"
            )
            || entry.bytes > MAX_FILE_BYTES as u64
            || (entry.status != "present" && entry.bytes != 0)
            || (entry.role == FileRole::PublicConfiguration && entry.status != "present")
            || (entry.status == "excluded_sensitive_content"
                && !matches!(
                    entry.role,
                    FileRole::Material { .. } | FileRole::NativeBinding { .. }
                ))
            || (entry.status == "present") != entry.sha256.is_some()
            || entry.sha256.as_ref().is_some_and(|digest| {
                digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit())
            })
        {
            return Err(stale());
        }
        if !role_identities.insert(serde_json::to_string(&entry.role).map_err(|_| storage())?) {
            return Err(stale());
        }
        total = total.checked_add(entry.bytes).ok_or_else(stale)?;
        if let Some(path) = entry.role.path(&manifest.scope)?
            && !paths.insert(path)
        {
            return Err(stale());
        }
        if entry.database.is_some()
            != (entry.status == "present" && entry.role.database().is_some())
        {
            return Err(stale());
        }
    }
    if total > MAX_CAPTURE_BYTES {
        return Err(stale());
    }
    for role in fixed_roles(&manifest.scope, &manifest.selection) {
        if !role_identities.contains(&serde_json::to_string(&role).map_err(|_| storage())?) {
            return Err(stale());
        }
    }
    Ok(())
}

async fn restore_preview(
    State(context): State<Context>,
    Json(request): Json<RestoreRequest>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&request.backup_id)?;
    let guard = context.service.gate.clone().read_owned().await;
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        let scope = scope(&context.projects)?;
        let path = manifest_path(&scope, &request.backup_id)?;
        restore::online_preview(&path).map(Json)
    })
    .await
    .map_err(|_| storage())?
}

/// Recognized by main before runtime/process-group initialization. The same
/// packaged executable performs offline preview, restore and rollback.
pub fn run_local_backup_cli() -> std::process::ExitCode {
    restore::run_cli()
}

/// Runs the local backup CLI with caller-supplied arguments starting with
/// `LOCAL_BACKUP_ARGUMENT`, preserving every preview/confirm/restore safeguard.
pub fn run_local_backup_cli_with_args(
    args: impl IntoIterator<Item = std::ffi::OsString>,
) -> std::process::ExitCode {
    restore::run_cli_with_args(args)
}
