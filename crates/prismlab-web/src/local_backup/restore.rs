//! Offline, owner-fenced restore with same-directory originals and a durable
//! rollback journal. No process is stopped and no native input is replayed.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use prismlab_collaboration::{
    ConversationRegistration, DEFAULT_CONVERSATION, ProjectRegistration, read_private_database,
};
use prismlab_host::agent_config::{
    ConfigRestoreSummary, PreparedConfigRestore, PublicConfigBackup, prepare_local_config_restore,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{
    CATALOG_LOCK, DatabaseKind, Entry, FileRole, MAX_DOCUMENT_BYTES, MAX_FILE_BYTES, Machine,
    Manifest, ProjectScope, Scope, database, failure, files, now, operations_directory, stale,
    storage, validate_manifest,
};
use crate::error::ApiError;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OfflinePreview {
    preview_id: String,
    created_at_ms: u64,
    expires_at_ms: u64,
    manifest_path: PathBuf,
    manifest_digest: String,
    /// Stored in the private recovery journal, never returned as a hash of
    /// credential-bearing current configuration through HTTP or stdout.
    expected_files: BTreeMap<PathBuf, Option<String>>,
}

struct PreparedEdit {
    target: PathBuf,
    bytes: Option<Vec<u8>>,
    database: Option<DatabaseKind>,
}
struct PreparedRestore {
    manifest: Manifest,
    manifest_path: PathBuf,
    manifest_digest: String,
    frozen_skill_snapshots: Vec<String>,
    blocked_frozen_snapshots: Vec<String>,
    before_projects: Vec<ProjectScope>,
    _owners: Vec<File>,
    configuration: Option<PreparedConfigRestore>,
    edits: Vec<PreparedEdit>,
    expected_files: BTreeMap<PathBuf, Option<String>>,
    preview: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct JournalEdit {
    target: PathBuf,
    original: PathBuf,
    staged: PathBuf,
    before_digest: Option<String>,
    after_digest: Option<String>,
    has_replacement: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    schema_version: u32,
    restore_id: String,
    catalog_root: PathBuf,
    manifest_path: PathBuf,
    manifest_digest: String,
    scope: Scope,
    backup_manifest: Manifest,
    /// Public slot identities suffice to validate rollback targets even when
    /// the original backup bundle is no longer available.
    frozen_skill_snapshots: Vec<String>,
    blocked_frozen_snapshots: Vec<String>,
    /// Catalog entries before restore also remain part of rollback's owner
    /// fence after restoring an older catalog removes their registrations.
    before_projects: Vec<ProjectScope>,
    phase: String,
    started_at_ms: u64,
    completed_at_ms: Option<u64>,
    edits: Vec<JournalEdit>,
    configuration: Option<ConfigRestoreSummary>,
    public_receipt: Value,
}

fn journal_path(root: &Path, id: &str) -> Result<PathBuf, ApiError> {
    crate::dto::identity(id)?;
    Ok(root
        .parent()
        .ok_or_else(storage)?
        .join("local-restores")
        .join(format!("restore-{id}.json")))
}

pub(super) fn reject_unfinished(catalog_root: &Path) -> Result<(), ApiError> {
    let root = catalog_root
        .parent()
        .ok_or_else(storage)?
        .join("local-restores");
    if !files::directory(&root)? {
        return Ok(());
    }
    for entry in fs::read_dir(&root).map_err(|_| storage())? {
        let path = entry.map_err(|_| storage())?.path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !name.starts_with("restore-") || !name.ends_with(".json") {
            continue;
        }
        let journal: Journal = files::read_json(&path)?.ok_or_else(storage)?;
        if journal.schema_version != 1 {
            return Err(storage());
        }
        if files::same_path(&journal.catalog_root, catalog_root)
            && !matches!(journal.phase.as_str(), "restored" | "rolled_back")
        {
            return Err(failure(
                "local_restore_pending",
                "本机恢复尚待核对。请使用原恢复回执中的回退命令还原配套状态，再启动 Lab。",
            ));
        }
    }
    Ok(())
}

pub(super) fn last_receipt(catalog_root: &Path) -> Result<Option<Value>, ApiError> {
    let root = catalog_root
        .parent()
        .ok_or_else(storage)?
        .join("local-restores");
    files::read_json(&root.join("last-local-restore.json"))
}

fn load_bundle(path: &Path) -> Result<(Manifest, PathBuf, String), ApiError> {
    let path = files::checked_path(path)?;
    let bytes = files::read(&path, MAX_DOCUMENT_BYTES)?.ok_or_else(ApiError::not_found)?;
    let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|_| storage())?;
    validate_manifest(&manifest)?;
    let machine = Machine::current()?;
    if manifest.machine.os != machine.os
        || manifest.machine.architecture != machine.architecture
        || manifest.machine.host.to_lowercase() != machine.host.to_lowercase()
        || !files::same_path(&manifest.machine.user_directory, &machine.user_directory)
    {
        return Err(failure(
            "backup_machine_mismatch",
            "此备份属于不同机器或本机用户目录。当前恢复入口只支持同机原路径。",
        ));
    }
    Ok((manifest, path, files::digest_bytes(&bytes)))
}

fn current_projects(catalog: &Path) -> Result<Vec<ProjectScope>, ApiError> {
    let Some(reader) = read_private_database(catalog, "projects.sqlite")? else {
        return Ok(vec![]);
    };
    let result = projects_from_database(&reader)?;
    reader.verify_paths()?;
    Ok(result)
}

fn projects_from_database(reader: &Connection) -> Result<Vec<ProjectScope>, ApiError> {
    let identity = database::identity(&reader, DatabaseKind::Registry)?;
    let records = {
        let mut query = reader
            .prepare("SELECT record FROM project_catalog ORDER BY id")
            .map_err(|_| storage())?;
        query
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|_| storage())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| storage())?
    };
    let mut result = vec![];
    for record in records {
        let registration: ProjectRegistration =
            serde_json::from_str(&record).map_err(|_| storage())?;
        let mut conversations = vec![ConversationRegistration::default_for(&registration)];
        if identity.schema >= 3 {
            if let Some(name) = reader
                .query_row(
                    "SELECT name FROM project_conversations WHERE project=?1 AND id=?2",
                    rusqlite::params![&registration.project_id, DEFAULT_CONVERSATION],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(|_| storage())?
            {
                conversations[0].name = name;
            }
            let mut query = reader
                .prepare("SELECT id,name FROM project_conversations WHERE project=?1 AND id<>'default' ORDER BY id")
                .map_err(|_| storage())?;
            conversations.extend(
                query
                    .query_map([&registration.project_id], |row| {
                        Ok(ConversationRegistration {
                            project_id: registration.project_id.clone(),
                            conversation_id: row.get(0)?,
                            name: row.get(1)?,
                        })
                    })
                    .map_err(|_| storage())?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| storage())?,
            );
        }
        result.push(ProjectScope {
            registration,
            conversations,
        });
    }
    Ok(result)
}

fn add_lock_path(paths: &mut BTreeMap<String, PathBuf>, lock_path: &Path) -> Result<(), ApiError> {
    let checked = files::checked_path(lock_path)?;
    let key = if cfg!(windows) {
        checked.to_string_lossy().to_lowercase()
    } else {
        checked.to_string_lossy().into_owned()
    };
    paths.entry(key).or_insert(checked);
    Ok(())
}

fn add_owner_path(
    paths: &mut BTreeMap<String, PathBuf>,
    root: &Path,
    private: bool,
    required: bool,
) -> Result<(), ApiError> {
    let root = files::checked_path(root)?;
    if !files::directory(&root)? {
        if !required {
            if !private
                && let Ok(lock_dir) = prismlab_host::workspace_lock_dir(&root)
                && files::existing(&lock_dir.join("owner.lock"))?.is_some()
            {
                add_lock_path(paths, &lock_dir.join("owner.lock"))?;
            }
            return Ok(());
        }
        if !private {
            return Err(failure(
                "backup_workspace_missing",
                "原项目工作区路径不存在。请先恢复该目录，再恢复 Lab 的配套状态。",
            ));
        }
        files::ensure_private_root(&root)?;
    } else if private && required {
        files::ensure_private_root(&root)?;
    }
    if private {
        add_lock_path(paths, &root.join(".prismlab-owner.lock"))?;
    } else {
        let lock_dir = prismlab_host::ensure_workspace_lock_dir(&root).map_err(|_| storage())?;
        add_lock_path(paths, &lock_dir.join("owner.lock"))?;
        // Respect any legacy in-workspace lock held by an older binary without
        // ever creating `.prismlab-owner.lock` inside the workspace directory.
        let legacy_lock = root.join(".prismlab-owner.lock");
        if files::existing(&legacy_lock)?.is_some() {
            add_lock_path(paths, &legacy_lock)?;
        }
    }
    Ok(())
}

fn owner_paths(
    scope: &Scope,
    extra: &[ProjectScope],
    lab_state: bool,
) -> Result<Vec<PathBuf>, ApiError> {
    let mut paths = BTreeMap::new();
    for project in scope.projects.iter().chain(extra) {
        let target = if lab_state {
            scope
                .projects
                .iter()
                .find(|target| target.registration.project_id == project.registration.project_id)
        } else {
            None
        };
        add_owner_path(
            &mut paths,
            &project.registration.workspace,
            false,
            target.is_some(),
        )?;
        add_owner_path(
            &mut paths,
            &project.registration.private_state,
            true,
            target.is_some(),
        )?;
        for conversation in &project.conversations {
            if conversation.conversation_id == DEFAULT_CONVERSATION {
                continue;
            }
            crate::dto::identity(&conversation.conversation_id)?;
            let root = project
                .registration
                .private_state
                .join("conversations")
                .join(&conversation.conversation_id);
            let required = target.is_some_and(|target| {
                target
                    .conversations
                    .iter()
                    .any(|saved| saved.conversation_id == conversation.conversation_id)
            });
            add_owner_path(&mut paths, &root, true, required)?;
        }
    }
    Ok(paths.into_values().collect())
}

fn validate_owner_inventory(scope: &Scope, projects: &[ProjectScope]) -> Result<(), ApiError> {
    super::validate_scope(&Scope {
        projects: projects.to_vec(),
        ..scope.clone()
    })
}

fn acquire_owners(
    scope: &Scope,
    original: &[ProjectScope],
    lab_state: bool,
) -> Result<(Vec<File>, Vec<ProjectScope>), ApiError> {
    files::ensure_private_root(&scope.catalog_root)?;
    let mut owners = vec![files::owner(&scope.catalog_root.join(CATALOG_LOCK))?];
    let before = current_projects(&scope.catalog_root)?;
    validate_owner_inventory(scope, &before)?;
    validate_owner_inventory(scope, original)?;
    let inventory = before.iter().chain(original).cloned().collect::<Vec<_>>();
    if lab_state {
        let mut identities: BTreeMap<&str, &ProjectRegistration> = BTreeMap::new();
        for project in scope.projects.iter().chain(&inventory) {
            if let Some(prior) =
                identities.insert(&project.registration.project_id, &project.registration)
            {
                if !files::same_path(&prior.workspace, &project.registration.workspace)
                    || !files::same_path(&prior.private_state, &project.registration.private_state)
                {
                    return Err(stale());
                }
            }
        }
    }
    for path in owner_paths(scope, &inventory, lab_state)? {
        owners.push(files::owner(&path)?);
    }
    // Older binaries do not hold the new catalog lock. Their Project owner
    // still prevents recovery, and a changed registry after that inventory
    // refuses rather than restoring only part of the service's actual scope.
    if current_projects(&scope.catalog_root)? != before {
        return Err(stale());
    }
    Ok((owners, before))
}

fn validate_binding(bytes: &[u8], role: &FileRole, scope: &Scope) -> Result<(), ApiError> {
    let FileRole::Binding {
        project_id,
        conversation_id,
        location,
    } = role else {
        if let FileRole::ProjectDocument { project_id, name } = role {
            if name == "primary-conversation.json" {
                let value: Value = serde_json::from_slice(bytes).map_err(|_| storage())?;
                let conversation = value
                    .get("conversation_id")
                    .and_then(Value::as_str)
                    .ok_or_else(stale)?;
                if value.as_object().is_none_or(|fields| {
                    fields.len() != 1 || !fields.contains_key("conversation_id")
                }) || !super::project_scope(scope, project_id)?
                    .conversations
                    .iter()
                    .any(|item| item.conversation_id == conversation)
                {
                    return Err(stale());
                }
                crate::dto::identity(conversation)?;
            } else if name == "conversation-flags.json" {
                let value: Value = serde_json::from_slice(bytes).map_err(|_| storage())?;
                if value.get("deleted_default") != Some(&Value::Bool(true)) {
                    return Err(stale());
                }
            }
        }
        return Ok(());
    };
    let value: Value = serde_json::from_slice(bytes).map_err(|_| storage())?;
    let project = super::project_scope(scope, project_id)?;
    let private = if location == "conversation" {
        super::conversation_root(scope, project_id, conversation_id)?
    } else {
        project.registration.private_state.clone()
    };
    let workspace = value
        .get("workspace")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(stale)?;
    let bound_private = value
        .get("private_directory")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(stale)?;
    let expected_keys = if location == "conversation" {
        vec![
            "format",
            "project",
            "conversation",
            "workspace",
            "private_directory",
        ]
    } else {
        vec!["format", "project", "workspace", "private_directory"]
    };
    if value.as_object().is_none_or(|object| {
        object.len() != expected_keys.len()
            || expected_keys.iter().any(|key| !object.contains_key(*key))
    }) || value["format"] != 1
        || value["project"].as_str() != Some(project_id)
        || !files::same_path(&workspace, &project.registration.workspace)
        || !files::same_path(&bound_private, &private)
        || (location == "conversation" && value["conversation"].as_str() != Some(conversation_id))
    {
        return Err(stale());
    }
    Ok(())
}

fn payload(
    manifest: &Manifest,
    manifest_path: &Path,
    entry: &Entry,
) -> Result<Option<Vec<u8>>, ApiError> {
    if entry.status != "present" {
        return Ok(None);
    }
    let source = manifest_path
        .parent()
        .ok_or_else(storage)?
        .join(&entry.payload);
    let bytes = files::read(&source, MAX_FILE_BYTES)?.ok_or_else(storage)?;
    if bytes.len() as u64 != entry.bytes || Some(files::digest_bytes(&bytes)) != entry.sha256 {
        return Err(failure(
            "backup_integrity_mismatch",
            "备份成员缺失或已改变，未覆盖恢复目标。请使用完整配套备份。",
        ));
    }
    if let Some(kind) = entry.role.database() {
        let connection = Connection::open_with_flags(
            &source,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(|_| storage())?;
        let identity = database::identity(&connection, kind)?;
        if Some(&identity) != entry.database.as_ref() {
            return Err(stale());
        }
        if let FileRole::ProjectDatabase { project_id, .. } = &entry.role {
            if identity.project_id.as_ref() != Some(project_id) {
                return Err(stale());
            }
        }
        if kind == DatabaseKind::Registry {
            // A restored catalog must describe exactly this manifest's
            // Project/path identities, not an unrelated database with its schema.
            let projects = projects_from_database(&connection)?;
            let mut expected = manifest.scope.projects.clone();
            expected.sort_by(|left, right| {
                left.registration
                    .project_id
                    .cmp(&right.registration.project_id)
            });
            for project in &mut expected {
                project.conversations.sort_by(|left, right| {
                    (
                        left.conversation_id != DEFAULT_CONVERSATION,
                        &left.conversation_id,
                    )
                        .cmp(&(
                            right.conversation_id != DEFAULT_CONVERSATION,
                            &right.conversation_id,
                        ))
                });
            }
            if projects != expected {
                return Err(stale());
            }
        }
    }
    validate_binding(&bytes, &entry.role, &manifest.scope)?;
    super::validate_native_marker(&bytes, &entry.role)?;
    Ok(Some(bytes))
}

fn check_target_identity(
    entry: &Entry,
    current: Option<&database::DatabaseIdentity>,
) -> Result<(), ApiError> {
    if let FileRole::ProjectDatabase { project_id, .. } = &entry.role {
        if current.is_some_and(|current| current.project_id.as_ref() != Some(project_id)) {
            return Err(stale());
        }
        if let (Some(saved), Some(current)) = (&entry.database, current) {
            if saved.conversation_identity.is_some()
                && current.conversation_identity.is_some()
                && saved.conversation_identity != current.conversation_identity
            {
                return Err(stale());
            }
        }
    }
    Ok(())
}

fn public_preview(
    manifest: &Manifest,
    path: &Path,
    configuration: Option<&ConfigRestoreSummary>,
    changes: &[Value],
    owner_active: bool,
) -> Result<Value, ApiError> {
    let executable = std::env::current_exe().map_err(|_| storage())?;
    let restore_command = command(&executable, "restore", "--manifest", path, false, None);
    Ok(
        json!({"backup_id":manifest.backup_id,"manifest_path":path,"selection":manifest.selection,
        "same_machine":true,"original_paths_only":true,"owner_active":owner_active,"configuration":configuration,
        "files":changes,"excluded_sensitive_files":manifest.entries.iter().filter(|entry| entry.status == "excluded_sensitive_content").count(),
        "restore_command":restore_command,"preview_command":command(&executable,"preview","--manifest",path,false,None),
        "state_after_restore":if manifest.selection.lab_state { "paused" } else { "kept_current" },"native_configuration":"kept_current",
        "instructions":"正常退出所属 Lab 服务后运行恢复命令；终端会显示最终漂移预览，按 Enter 才恢复。",
        "credential_instructions":"无凭据配置恢复到原目录。相同连接保留当前凭据；缺值项列为待补充，原生登录与已应用配置保持现状。"}),
    )
}

pub(super) fn online_preview(path: &Path) -> Result<Value, ApiError> {
    let (manifest, path, _) = load_bundle(path)?;
    let mut changes = vec![];
    let mut public_config = None;
    for entry in &manifest.entries {
        let bytes = payload(&manifest, &path, entry)?;
        if entry.role == FileRole::PublicConfiguration {
            let saved: PublicConfigBackup =
                serde_json::from_slice(bytes.as_deref().ok_or_else(storage)?)
                    .map_err(|_| storage())?;
            let root = manifest
                .scope
                .configuration_root
                .as_deref()
                .ok_or_else(stale)?;
            let prepared = prepare_local_config_restore(root, &saved)
                .map_err(crate::agent_config::agent_error)?;
            for (target, _) in prepared.files() {
                changes.push(json!({"path":target,"operation":"restore_public_configuration_with_current_credentials","compatible":true}));
            }
            for target in prepared.blocked_files() {
                changes.push(json!({"path":target,"operation":"block_unmatched_frozen_snapshot","compatible":true}));
            }
            public_config = Some(prepared.summary.clone());
            continue;
        }
        let target = entry.role.path(&manifest.scope)?.ok_or_else(storage)?;
        let current = if let Some(kind) = entry.role.database() {
            database::inspect(&target, kind)?
        } else {
            None
        };
        check_target_identity(entry, current.as_ref())?;
        changes.push(json!({"path":target,"operation":if entry.status == "excluded_sensitive_content" { "keep_current" } else if entry.status == "missing" { "restore_absence" } else { "restore" },
            "backup_bytes":entry.bytes.to_string(),"backup_schema":entry.database.as_ref().map(|identity|identity.schema),"current_schema":current.map(|identity|identity.schema),"compatible":true}));
    }
    public_preview(&manifest, &path, public_config.as_ref(), &changes, true)
}

fn prepare(
    manifest: Manifest,
    path: PathBuf,
    manifest_digest: String,
) -> Result<PreparedRestore, ApiError> {
    let (owners, before_projects) =
        acquire_owners(&manifest.scope, &[], manifest.selection.lab_state)?;
    reject_unfinished(&manifest.scope.catalog_root)?;
    let mut edits = vec![];
    let mut changes = vec![];
    let mut configuration = None;
    let mut frozen_skill_snapshots = vec![];
    let mut blocked_frozen_snapshots = vec![];
    let mut targets = BTreeSet::new();
    for entry in &manifest.entries {
        let bytes = payload(&manifest, &path, entry)?;
        if entry.role == FileRole::PublicConfiguration {
            let saved: PublicConfigBackup =
                serde_json::from_slice(bytes.as_deref().ok_or_else(storage)?)
                    .map_err(|_| storage())?;
            let root = manifest
                .scope
                .configuration_root
                .as_deref()
                .ok_or_else(stale)?;
            files::ensure_private_root(root)?;
            let prepared = prepare_local_config_restore(root, &saved)
                .map_err(crate::agent_config::agent_error)?;
            frozen_skill_snapshots.extend(
                saved
                    .resources
                    .frozen_skills
                    .iter()
                    .map(|frozen| frozen.snapshot_id.clone()),
            );
            for (target, bytes) in prepared.files() {
                if !targets.insert(target.clone()) {
                    return Err(stale());
                }
                edits.push(PreparedEdit {
                    target: target.clone(),
                    bytes: Some(bytes.clone()),
                    database: None,
                });
                changes.push(json!({"path":target,"operation":"restore_public_configuration_with_current_credentials","compatible":true}));
            }
            for target in prepared.blocked_files() {
                if !targets.insert(target.clone()) {
                    return Err(stale());
                }
                let id = target
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .ok_or_else(stale)?
                    .to_owned();
                prismlab_application::ContentDigest::try_from(id.clone()).map_err(|_| stale())?;
                blocked_frozen_snapshots.push(id);
                edits.push(PreparedEdit {
                    target: target.clone(),
                    bytes: None,
                    database: None,
                });
                changes.push(json!({"path":target,"operation":"block_unmatched_frozen_snapshot","compatible":true}));
            }
            configuration = Some(prepared);
            continue;
        }
        let target = entry.role.path(&manifest.scope)?.ok_or_else(storage)?;
        if entry.status == "excluded_sensitive_content" {
            changes.push(json!({"path":target,"operation":"keep_current_sensitive_material","compatible":true}));
            continue;
        }
        if let Some(current) = files::read(&target, MAX_FILE_BYTES)? {
            validate_binding(&current, &entry.role, &manifest.scope)?;
        }
        let current_schema = entry
            .role
            .database()
            .map(|kind| database::inspect(&target, kind))
            .transpose()?
            .flatten();
        check_target_identity(entry, current_schema.as_ref())?;
        if !targets.insert(target.clone()) {
            return Err(stale());
        }
        edits.push(PreparedEdit {
            target: target.clone(),
            bytes,
            database: entry.role.database(),
        });
        changes.push(json!({"path":target,"operation":if entry.status == "missing" { "restore_absence" } else { "restore" },
            "backup_schema":entry.database.as_ref().map(|identity|identity.schema),"current_schema":current_schema.map(|identity|identity.schema),"compatible":true}));
        if entry.role.database().is_some() {
            for suffix in ["-wal", "-shm", "-journal"] {
                let sidecar = target.with_file_name(format!(
                    "{}{suffix}",
                    target
                        .file_name()
                        .and_then(|name| name.to_str())
                        .ok_or_else(storage)?
                ));
                if !targets.insert(sidecar.clone()) {
                    return Err(stale());
                }
                edits.push(PreparedEdit {
                    target: sidecar,
                    bytes: None,
                    database: None,
                });
            }
        }
    }
    let expected_files = edits
        .iter()
        .map(|edit| Ok((edit.target.clone(), files::digest_file(&edit.target)?)))
        .collect::<Result<BTreeMap<_, _>, ApiError>>()?;
    let preview = public_preview(
        &manifest,
        &path,
        configuration
            .as_ref()
            .map(|configuration| &configuration.summary),
        &changes,
        false,
    )?;
    Ok(PreparedRestore {
        manifest,
        manifest_path: path,
        manifest_digest,
        frozen_skill_snapshots,
        blocked_frozen_snapshots,
        before_projects,
        _owners: owners,
        configuration,
        edits,
        expected_files,
        preview,
    })
}

fn save_preview(prepared: &PreparedRestore, id: &str) -> Result<OfflinePreview, ApiError> {
    let created = now()?;
    let preview = OfflinePreview {
        preview_id: id.into(),
        created_at_ms: created,
        expires_at_ms: created.saturating_add(30 * 60 * 1000),
        manifest_path: prepared.manifest_path.clone(),
        manifest_digest: prepared.manifest_digest.clone(),
        expected_files: prepared.expected_files.clone(),
    };
    let root = operations_directory(&prepared.manifest.scope)?;
    files::ensure_private_root(&root)?;
    files::write_json_new(&root.join(format!("offline-preview-{id}.json")), &preview)?;
    Ok(preview)
}

fn confirm_preview(prepared: &PreparedRestore, id: &str) -> Result<(), ApiError> {
    crate::dto::identity(id)?;
    let path =
        operations_directory(&prepared.manifest.scope)?.join(format!("offline-preview-{id}.json"));
    let preview: OfflinePreview = files::read_json(&path)?.ok_or_else(stale)?;
    if preview.preview_id != id
        || now()? > preview.expires_at_ms
        || !files::same_path(&preview.manifest_path, &prepared.manifest_path)
        || preview.manifest_digest != prepared.manifest_digest
        || preview.expected_files != prepared.expected_files
    {
        return Err(stale());
    }
    Ok(())
}

fn persist(journal: &Journal) -> Result<(), ApiError> {
    let path = journal_path(&journal.catalog_root, &journal.restore_id)?;
    files::replace_json(&path, journal)
}

fn perform(prepared: PreparedRestore, id: &str) -> Result<Value, ApiError> {
    let PreparedRestore {
        manifest,
        manifest_path,
        manifest_digest,
        frozen_skill_snapshots,
        blocked_frozen_snapshots,
        before_projects,
        _owners,
        configuration,
        edits,
        expected_files,
        ..
    } = prepared;
    let path = journal_path(&manifest.scope.catalog_root, id)?;
    if files::existing(&path)?.is_some() {
        return Err(failure(
            "local_restore_operation_exists",
            "此恢复编号已有回执，请查看原回执或使用其回退命令。",
        ));
    }
    let executable = std::env::current_exe().map_err(|_| storage())?;
    let rollback_command = command(&executable, "rollback", "--receipt", &path, false, None);
    let summary = configuration
        .as_ref()
        .map(|configuration| configuration.summary.clone());
    let partial = summary
        .as_ref()
        .is_some_and(|summary| summary.status != "complete")
        || manifest
            .entries
            .iter()
            .any(|entry| entry.status == "excluded_sensitive_content");
    let public_receipt = json!({"restore_id":id,"manifest_path":manifest_path,"receipt_path":path,"status":"preparing",
        "selection":manifest.selection,"configuration":summary,"lab_state":if manifest.selection.lab_state { "pending" } else { "not_selected" },
        "excluded_sensitive_files":manifest.entries.iter().filter(|entry| entry.status == "excluded_sensitive_content").count(),
        "native_configuration":"kept_current","rollback_command":rollback_command});
    let journal_edits = edits
        .iter()
        .enumerate()
        .map(|(index, edit)| {
            let parent = edit.target.parent().ok_or_else(storage)?;
            Ok(JournalEdit {
                target: edit.target.clone(),
                original: parent.join(format!(".prismlab-original-{id}-{index}")),
                staged: parent.join(format!(".prismlab-restoring-{id}-{index}")),
                before_digest: expected_files
                    .get(&edit.target)
                    .cloned()
                    .ok_or_else(storage)?,
                after_digest: None,
                has_replacement: edit.bytes.is_some(),
            })
        })
        .collect::<Result<Vec<_>, ApiError>>()?;
    let mut journal = Journal {
        schema_version: 1,
        restore_id: id.into(),
        catalog_root: manifest.scope.catalog_root.clone(),
        manifest_path,
        manifest_digest,
        scope: manifest.scope.clone(),
        phase: "preparing".into(),
        started_at_ms: now()?,
        completed_at_ms: None,
        backup_manifest: manifest.clone(),
        frozen_skill_snapshots,
        blocked_frozen_snapshots,
        before_projects,
        edits: journal_edits,
        configuration: summary,
        public_receipt,
    };
    files::write_json_new(&path, &journal)?;
    let outcome = (|| {
        for (edit, record) in edits.into_iter().zip(journal.edits.iter_mut()) {
            files::ensure_directory(record.target.parent().ok_or_else(storage)?)?;
            if files::existing(&record.original)?.is_some()
                || files::existing(&record.staged)?.is_some()
            {
                return Err(stale());
            }
            if let Some(bytes) = edit.bytes {
                files::write_new(&record.staged, &bytes)?;
                if edit.database == Some(DatabaseKind::Collaboration) {
                    database::pause_restored(&record.staged)?;
                }
                record.after_digest = files::digest_file(&record.staged)?;
            }
        }
        journal.phase = "prepared".into();
        persist(&journal)?;
        for edit in &journal.edits {
            if files::digest_file(&edit.target)? != edit.before_digest {
                return Err(stale());
            }
        }
        journal.phase = "applying".into();
        persist(&journal)?;
        for edit in &journal.edits {
            files::checked_path(&edit.target)?;
            files::checked_path(&edit.original)?;
            files::checked_path(&edit.staged)?;
            if edit.before_digest.is_some() {
                fs::rename(&edit.target, &edit.original).map_err(|_| storage())?;
            }
            if edit.has_replacement {
                if files::existing(&edit.target)?.is_some() {
                    return Err(stale());
                }
                fs::rename(&edit.staged, &edit.target).map_err(|_| storage())?;
            }
        }
        journal.phase = "restored".into();
        journal.completed_at_ms = Some(now()?);
        journal.public_receipt["status"] =
            Value::String(if partial { "partial" } else { "complete" }.into());
        journal.public_receipt["lab_state"] = Value::String(
            if manifest.selection.lab_state {
                "restored_paused"
            } else {
                "not_selected"
            }
            .into(),
        );
        journal.public_receipt["completed_at_ms"] =
            Value::String(journal.completed_at_ms.ok_or_else(storage)?.to_string());
        journal.public_receipt["files_restored"] = json!(
            journal
                .edits
                .iter()
                .filter(|edit| edit.has_replacement)
                .count()
        );
        let message = match (manifest.selection.lab_state, partial) {
            (true, true) => "Lab 配套状态已恢复并暂停；配置缺值和排除的资料见清单。",
            (true, false) => "所选配套数据已恢复；Lab 工作保持暂停。",
            (false, true) => "公开配置已恢复；缺值及保留当前项见清单，Lab 工作状态保持。",
            (false, false) => "所选公开配置已恢复；Lab 工作状态保持。",
        };
        journal.public_receipt["message"] = Value::String(message.into());
        persist(&journal)?;
        files::replace_json(
            &operations_directory(&manifest.scope)?.join("last-local-restore.json"),
            &journal.public_receipt,
        )?;
        Ok(journal.public_receipt.clone())
    })();
    if outcome.is_err() {
        journal.phase = "needs_attention".into();
        journal.public_receipt["status"] = json!("needs_attention");
        let _ = persist(&journal);
        if rollback_journal(&mut journal).is_ok() {
            return Err(failure(
                "local_restore_rolled_back",
                "恢复未完成，已还原全部原目标。请查看原回执后重新预览。",
            ));
        }
        let _ = files::replace_json(
            &operations_directory(&manifest.scope)?.join("last-local-restore.json"),
            &journal.public_receipt,
        );
        return Err(failure(
            "local_restore_needs_attention",
            "恢复待核对，服务保持停止。原文件保留在各自目录，请按恢复回执中的回退命令处理。",
        ));
    }
    outcome
}

fn validate_journal(journal: &Journal) -> Result<(), ApiError> {
    if journal.schema_version != 1
        || !files::same_path(&journal.catalog_root, &journal.scope.catalog_root)
        || !matches!(
            journal.phase.as_str(),
            "preparing"
                | "prepared"
                | "applying"
                | "restored"
                | "needs_attention"
                | "rolling_back"
                | "rolled_back"
        )
        || journal.manifest_digest.len() != 64
        || !journal
            .manifest_digest
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(stale());
    }
    crate::dto::identity(&journal.restore_id)?;
    let manifest = &journal.backup_manifest;
    validate_manifest(manifest)?;
    let machine = Machine::current()?;
    if machine.os != manifest.machine.os
        || machine.architecture != manifest.machine.architecture
        || machine.host.to_lowercase() != manifest.machine.host.to_lowercase()
        || !files::same_path(&machine.user_directory, &manifest.machine.user_directory)
    {
        return Err(failure(
            "backup_machine_mismatch",
            "此恢复回执属于不同机器或本机用户目录。",
        ));
    }
    if manifest.scope != journal.scope {
        return Err(stale());
    }
    validate_owner_inventory(&journal.scope, &journal.before_projects)?;
    files::checked_path(&journal.manifest_path)?;
    let mut allowed = BTreeSet::new();
    let mut blocked = BTreeSet::new();
    for entry in &manifest.entries {
        if let Some(path) = entry.role.path(&manifest.scope)? {
            if entry.status == "excluded_sensitive_content" {
                continue;
            }
            allowed.insert(path.clone());
            if entry.role.database().is_some() {
                for suffix in ["-wal", "-shm", "-journal"] {
                    allowed.insert(path.with_file_name(format!(
                            "{}{suffix}",
                            path.file_name()
                                .and_then(|name| name.to_str())
                                .ok_or_else(storage)?
                        )));
                }
            }
        } else if let Some(root) = &manifest.scope.configuration_root {
            for name in ["channels.json", "resources.json", "resource-routing.json"] {
                allowed.insert(root.join(name));
            }
            for id in &journal.frozen_skill_snapshots {
                prismlab_application::ContentDigest::try_from(id.clone()).map_err(|_| stale())?;
                if !allowed.insert(root.join("resource-snapshots").join(format!("{id}.json"))) {
                    return Err(stale());
                }
            }
            for id in &journal.blocked_frozen_snapshots {
                prismlab_application::ContentDigest::try_from(id.clone()).map_err(|_| stale())?;
                let path = root.join("resource-snapshots").join(format!("{id}.json"));
                if !allowed.insert(path.clone()) {
                    return Err(stale());
                }
                blocked.insert(path);
            }
        }
    }
    if (!journal.frozen_skill_snapshots.is_empty() || !journal.blocked_frozen_snapshots.is_empty())
        && !manifest.selection.configuration
    {
        return Err(stale());
    }
    let mut targets = BTreeSet::new();
    for (index, edit) in journal.edits.iter().enumerate() {
        let parent = edit.target.parent().ok_or_else(storage)?;
        if !allowed.contains(&edit.target)
            || !targets.insert(edit.target.clone())
            || (blocked.contains(&edit.target)
                && (edit.has_replacement || edit.after_digest.is_some()))
            || edit.original
                != parent.join(format!(".prismlab-original-{}-{index}", journal.restore_id))
            || edit.staged
                != parent.join(format!(
                    ".prismlab-restoring-{}-{index}",
                    journal.restore_id
                ))
        {
            return Err(stale());
        }
        files::checked_path(&edit.target)?;
        files::checked_path(&edit.original)?;
        files::checked_path(&edit.staged)?;
    }
    Ok(())
}

fn rollback_journal(journal: &mut Journal) -> Result<Value, ApiError> {
    validate_journal(journal)?;
    if journal.phase == "rolled_back" {
        return Ok(journal.public_receipt.clone());
    }
    // Refuse every changed destination before undoing the first one. Current
    // user edits are never overwritten by a partially successful rollback.
    for edit in &journal.edits {
        let original = files::digest_file(&edit.original)?;
        let current = files::digest_file(&edit.target)?;
        if original.is_some() {
            if original != edit.before_digest || (current.is_some() && current != edit.after_digest)
            {
                return Err(stale());
            }
        } else if edit.before_digest.is_some() {
            if current != edit.before_digest {
                return Err(stale());
            }
        } else if current.is_some() && current != edit.after_digest {
            return Err(stale());
        }
    }
    journal.phase = "rolling_back".into();
    persist(journal)?;
    for edit in journal.edits.iter().rev() {
        if files::existing(&edit.original)?.is_some() {
            if files::existing(&edit.target)?.is_some() {
                fs::remove_file(&edit.target).map_err(|_| storage())?;
            }
            fs::rename(&edit.original, &edit.target).map_err(|_| storage())?;
        } else if edit.before_digest.is_none() && files::existing(&edit.target)?.is_some() {
            fs::remove_file(&edit.target).map_err(|_| storage())?;
        }
        if files::existing(&edit.staged)?.is_some() {
            fs::remove_file(&edit.staged).map_err(|_| storage())?;
        }
    }
    journal.phase = "rolled_back".into();
    journal.completed_at_ms = Some(now()?);
    journal.public_receipt["status"] = json!("rolled_back");
    journal.public_receipt["lab_state"] = json!("original_restored");
    journal.public_receipt["message"] = json!("配套原状态已还原。原暂停与未知输入屏障保持。");
    journal.public_receipt["completed_at_ms"] =
        json!(journal.completed_at_ms.ok_or_else(storage)?.to_string());
    persist(journal)?;
    files::replace_json(
        &operations_directory(&journal.scope)?.join("last-local-restore.json"),
        &journal.public_receipt,
    )?;
    Ok(journal.public_receipt.clone())
}

fn quote(value: &str) -> String {
    format!(
        "'{}'",
        value.replace('\'', if cfg!(windows) { "''" } else { "'\\''" })
    )
}
fn command(
    executable: &Path,
    action: &str,
    flag: &str,
    path: &Path,
    confirmed: bool,
    preview: Option<&str>,
) -> String {
    let mut command = format!(
        "{}{} --local-backup {action} {flag} {}",
        if cfg!(windows) { "& " } else { "" },
        quote(&executable.to_string_lossy()),
        quote(&path.to_string_lossy())
    );
    if let Some(preview) = preview {
        command.push_str(&format!(" --preview-id {}", quote(preview)));
    }
    if confirmed {
        command.push_str(" --confirmed");
    }
    command
}

struct Arguments {
    action: String,
    manifest: Option<PathBuf>,
    receipt: Option<PathBuf>,
    preview_id: Option<String>,
    confirmed: bool,
}
fn arguments(arguments: impl Iterator<Item = OsString>) -> Result<Arguments, ApiError> {
    let mut arguments = arguments;
    if arguments.next().as_deref() != Some(std::ffi::OsStr::new(super::LOCAL_BACKUP_ARGUMENT)) {
        return Err(ApiError::invalid());
    }
    let action = arguments
        .next()
        .and_then(|argument| argument.into_string().ok())
        .ok_or_else(ApiError::invalid)?;
    if !matches!(action.as_str(), "preview" | "restore" | "rollback") {
        return Err(ApiError::invalid());
    }
    let mut manifest = None;
    let mut receipt = None;
    let mut preview_id = None;
    let mut confirmed = false;
    while let Some(argument) = arguments.next() {
        let argument = argument.into_string().map_err(|_| ApiError::invalid())?;
        match argument.as_str() {
            "--confirmed" if !confirmed => confirmed = true,
            "--manifest" if manifest.is_none() => {
                manifest = Some(PathBuf::from(
                    arguments.next().ok_or_else(ApiError::invalid)?,
                ))
            }
            "--receipt" if receipt.is_none() => {
                receipt = Some(PathBuf::from(
                    arguments.next().ok_or_else(ApiError::invalid)?,
                ))
            }
            "--preview-id" if preview_id.is_none() => {
                preview_id = Some(
                    arguments
                        .next()
                        .and_then(|argument| argument.into_string().ok())
                        .ok_or_else(ApiError::invalid)?,
                )
            }
            _ => return Err(ApiError::invalid()),
        }
    }
    if (action == "rollback") != receipt.is_some()
        || (action != "rollback") != manifest.is_some()
        || (action == "preview" && (confirmed || preview_id.is_some()))
        || (action == "rollback" && preview_id.is_some())
        || (confirmed && action == "restore" && preview_id.is_none())
    {
        return Err(ApiError::invalid());
    }
    Ok(Arguments {
        action,
        manifest,
        receipt,
        preview_id,
        confirmed,
    })
}

fn ask(action_label: &str) -> Result<bool, ApiError> {
    eprintln!("按 Enter 执行上述{action_label}；Ctrl+C 取消。输入其他内容并按 Enter 会取消。");
    io::stderr().flush().map_err(|_| storage())?;
    let mut input = String::new();
    let read = io::stdin().read_line(&mut input).map_err(|_| storage())?;
    Ok(read > 0 && input.trim().is_empty())
}

fn execute(arguments: Arguments) -> Result<Value, ApiError> {
    if arguments.action == "rollback" {
        let path =
            files::checked_path(arguments.receipt.as_deref().ok_or_else(ApiError::invalid)?)?;
        let mut journal: Journal = files::read_json(&path)?.ok_or_else(ApiError::not_found)?;
        validate_journal(&journal)?;
        if !files::same_path(
            &path,
            &journal_path(&journal.catalog_root, &journal.restore_id)?,
        ) {
            return Err(stale());
        }
        let (_owners, _current_projects) = acquire_owners(
            &journal.scope,
            &journal.before_projects,
            journal.backup_manifest.selection.lab_state,
        )?;
        // Configuration is part of the journal's original files. Hold its
        // existing lock for rollback too; do not parse/apply a native target.
        let _configuration = if let Some(root) = &journal.scope.configuration_root {
            Some(files::owner(&root.join(".agent-config.lock"))?)
        } else {
            None
        };
        if !arguments.confirmed {
            eprintln!(
                "{}",
                serde_json::to_string_pretty(&journal.public_receipt).map_err(|_| storage())?
            );
            if !ask("回退")? {
                return Ok(json!({"status":"cancelled","message":"已取消；当前数据保持。"}));
            }
        }
        return rollback_journal(&mut journal);
    }
    let (manifest, manifest_path, manifest_digest) = load_bundle(
        arguments
            .manifest
            .as_deref()
            .ok_or_else(ApiError::invalid)?,
    )?;
    if arguments.action == "restore" {
        if let Some(id) = &arguments.preview_id {
            let path = journal_path(&manifest.scope.catalog_root, id)?;
            if let Some(journal) = files::read_json::<Journal>(&path)? {
                validate_journal(&journal)?;
                if journal.restore_id != *id
                    || !files::same_path(&journal.manifest_path, &manifest_path)
                    || journal.manifest_digest != manifest_digest
                    || journal.backup_manifest.backup_id != manifest.backup_id
                {
                    return Err(stale());
                }
                // A replay reads the historical result, not today's targets or
                // an expired preview. Unfinished operations never apply twice.
                return if matches!(journal.phase.as_str(), "restored" | "rolled_back") {
                    Ok(journal.public_receipt)
                } else {
                    Err(failure(
                        "local_restore_pending",
                        "此恢复编号尚待核对。请查看原恢复回执并使用其中的回退命令；当前命令未再次应用备份。",
                    ))
                };
            }
        }
    }
    let prepared = prepare(manifest, manifest_path, manifest_digest)?;
    if arguments.action == "preview" {
        let id = prismlab_collaboration::fresh_id("restore-preview-")?;
        save_preview(&prepared, &id)?;
        let mut preview = prepared.preview;
        preview["preview_id"] = json!(id);
        preview["restore_command"] = json!(command(
            &std::env::current_exe().map_err(|_| storage())?,
            "restore",
            "--manifest",
            &prepared.manifest_path,
            true,
            Some(&id)
        ));
        return Ok(preview);
    }
    let id = if let Some(id) = arguments.preview_id {
        confirm_preview(&prepared, &id)?;
        id
    } else {
        let id = prismlab_collaboration::fresh_id("restore-preview-")?;
        save_preview(&prepared, &id)?;
        id
    };
    if !arguments.confirmed {
        let mut preview = prepared.preview.clone();
        preview["preview_id"] = json!(id);
        eprintln!(
            "{}",
            serde_json::to_string_pretty(&preview).map_err(|_| storage())?
        );
        if !ask("恢复")? {
            return Ok(json!({"status":"cancelled","message":"已取消；当前数据保持。"}));
        }
        confirm_preview(&prepared, &id)?;
    }
    perform(prepared, &id)
}

pub(super) fn run_cli() -> ExitCode {
    match arguments(std::env::args_os().skip(1)).and_then(execute) {
        Ok(value) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".into())
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{}", json!({"code":error.code,"message":error.message}));
            if error.code == "invalid_request" {
                eprintln!(
                    "用法：prismlab-web --local-backup preview --manifest ABS；restore --manifest ABS（终端确认）；或 restore --manifest ABS --preview-id ID --confirmed；rollback --receipt ABS（终端确认）。"
                );
            }
            ExitCode::FAILURE
        }
    }
}
