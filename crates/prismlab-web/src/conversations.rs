//! Explicit team routing. Legacy Project URLs remain pinned to `default`.
use std::{
    collections::BTreeMap,
    path::{Path as FilePath, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::SystemTime,
};

use axum::{
    Json, Router,
    extract::{Path, Query, Request, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{any, get, post},
};
use prismlab_collaboration::{ConversationRegistration, ProjectRegistration};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::{
    error::ApiError,
    projects::{Projects, project_value, read_project, snapshot_value},
};

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route(
            "/api/v1/conversations/resolve/{conversation}",
            get(resolve_conversation),
        )
        .route(
            "/api/v1/projects/{project}/conversations",
            get(list).post(create),
        )
        .route(
            "/api/v1/projects/{project}/conversations/{conversation}",
            get(snapshot).delete(remove),
        )
        .route(
            "/api/v1/projects/{project}/conversations/{conversation}/open",
            post(open),
        )
        .route(
            "/api/v1/projects/{project}/conversations/{conversation}/rename",
            post(rename),
        )
        .route(
            "/api/v1/projects/{project}/conversations/{conversation}/fork",
            post(fork),
        )
        .route(
            "/api/v1/projects/{project}/conversations/{conversation}/flags",
            axum::routing::put(set_flags),
        )
        .route(
            "/api/v1/projects/{project}/conversations/{conversation}/{*tail}",
            any(forward),
        )
}

pub(crate) fn summary(
    project: &ProjectRegistration,
    conversation: &ConversationRegistration,
    value: Value,
    updated_at_ms: Option<u64>,
) -> Value {
    let mut out = json!({
        "project_id": project.project_id,
        "conversation_id": conversation.conversation_id,
        "name": conversation.name,
        "workspace": project.workspace,
        "open": value["open"],
        "status": value["status"],
        "updated_at_ms": updated_at_ms
    });
    if let Some(runtime) = value.get("coordinator_runtime").and_then(Value::as_str) {
        out["coordinator_runtime"] = json!(runtime);
    }
    if let Some(label) = value.get("coordinator_label").and_then(Value::as_str) {
        out["coordinator_label"] = json!(label);
    }
    out
}

fn conversation_private_state(
    project: &ProjectRegistration,
    conversation: &ConversationRegistration,
) -> std::path::PathBuf {
    if conversation.conversation_id == prismlab_collaboration::DEFAULT_CONVERSATION {
        project.private_state.clone()
    } else {
        project
            .private_state
            .join("conversations")
            .join(&conversation.conversation_id)
    }
}

/// Whether the legacy default conversation has real content. This uses a
/// read-only connection so listing scratch projects never creates a database.
pub(crate) fn conversation_has_messages(private_state: &std::path::Path) -> bool {
    use rusqlite::{Connection, OpenFlags};

    let path = private_state.join("collaboration.sqlite");
    let Ok(metadata) = std::fs::symlink_metadata(&path) else {
        return false;
    };
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || !crate::server::single_link(&path)
    {
        return false;
    }
    let Ok(connection) = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return false;
    };
    if connection
        .busy_timeout(std::time::Duration::from_millis(200))
        .is_err()
    {
        return false;
    }
    connection
        .query_row("SELECT EXISTS(SELECT 1 FROM messages LIMIT 1)", [], |row| {
            row.get::<_, bool>(0)
        })
        .unwrap_or(false)
}

/// Conversations users can actually see, accounting for the scratch default
/// (which is useful only once it contains messages) and deleted defaults.
pub(crate) fn filter_visible_conversations(
    registration: &ProjectRegistration,
    conversations: Vec<ConversationRegistration>,
    flags: &Flags,
) -> Vec<ConversationRegistration> {
    let scratch = crate::projects::is_scratch_project(registration);
    let default_has_messages = !scratch || conversation_has_messages(&registration.private_state);
    conversations
        .into_iter()
        .filter(|conversation| {
            if conversation.conversation_id != prismlab_collaboration::DEFAULT_CONVERSATION {
                return true;
            }
            !flags.deleted_default && default_has_messages
        })
        .collect()
}

/// Picks the legacy default for ordinary projects, or a visible peer when
/// that default was explicitly deleted.
pub(crate) fn preferred_open_conversation(
    registration: &ProjectRegistration,
    conversations: Vec<ConversationRegistration>,
    flags: &Flags,
) -> Result<String, ApiError> {
    if !flags.deleted_default {
        return Ok(prismlab_collaboration::DEFAULT_CONVERSATION.into());
    }
    filter_visible_conversations(registration, conversations, flags)
        .into_iter()
        .find(|conversation| {
            conversation.conversation_id != prismlab_collaboration::DEFAULT_CONVERSATION
        })
        .map(|conversation| conversation.conversation_id)
        .ok_or_else(ApiError::not_found)
}

/// Gives successive blank conversations distinct, readable default titles.
pub(crate) fn deduplicate_placeholder_name(
    requested: &str,
    existing: &[ConversationRegistration],
) -> String {
    let requested = requested.trim();
    if !requested.is_empty() && requested != "新对话" {
        return requested.to_owned();
    }

    let names: std::collections::BTreeSet<String> = existing
        .iter()
        .map(|conversation| conversation.name.trim().to_owned())
        .collect();
    if !names.contains("新对话") {
        return "新对话".into();
    }
    for number in 2u64.. {
        let candidate = format!("新对话 {number}");
        if !names.contains(&candidate) {
            return candidate;
        }
    }
    unreachable!("the placeholder name suffix space is not exhausted")
}

/// Persists a unique display name while keeping retries for the original
/// placeholder command idempotent as the set of existing names changes.
pub(crate) fn create_conversation_with_placeholder(
    registry: &mut prismlab_collaboration::ProjectRegistry,
    project: &str,
    command: &str,
    requested: &str,
    existing: &[ConversationRegistration],
) -> Result<ConversationRegistration, prismlab_collaboration::CollaborationError> {
    let requested_name = requested.trim();
    let name = deduplicate_placeholder_name(requested, existing);
    match registry.create_conversation(project, command, &name) {
        Ok(conversation) => Ok(conversation),
        Err(prismlab_collaboration::CollaborationError::IdempotencyConflict) => {
            let mut retries = std::collections::BTreeSet::from([requested_name.to_owned()]);
            if requested_name != requested {
                retries.insert(requested.to_owned());
            }
            if requested_name.is_empty() || requested_name == "新对话" {
                retries.extend(
                    existing
                        .iter()
                        .map(|conversation| conversation.name.trim().to_owned())
                        .filter(|name| is_placeholder_title(name)),
                );
            }
            for retry_name in retries {
                if retry_name == name {
                    continue;
                }
                match registry.create_conversation(project, command, &retry_name) {
                    Ok(conversation) => return Ok(conversation),
                    Err(prismlab_collaboration::CollaborationError::IdempotencyConflict) => {}
                    Err(error) => return Err(error),
                }
            }
            Err(prismlab_collaboration::CollaborationError::IdempotencyConflict)
        }
        Err(error) => Err(error),
    }
}

fn is_placeholder_title(name: &str) -> bool {
    let name = name.trim();
    if name == "新对话" {
        return true;
    }
    let Some(suffix) = name.strip_prefix("新对话 ") else {
        return false;
    };
    suffix
        .parse::<u64>()
        .is_ok_and(|number| number >= 2 && suffix == number.to_string())
}

fn modified_at_ms(path: &std::path::Path) -> Option<u64> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || !crate::server::single_link(path)
    {
        return None;
    }
    metadata
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis()
        .try_into()
        .ok()
}

fn metadata_updated_at_ms(private_state: &std::path::Path) -> Option<u64> {
    ["collaboration.sqlite", "collaboration.sqlite-wal"]
        .into_iter()
        .filter_map(|name| modified_at_ms(&private_state.join(name)))
        .max()
}

#[derive(Clone, Default)]
struct PersistedConversationMeta {
    updated_at_ms: Option<u64>,
    coordinator_runtime: Option<String>,
    coordinator_label: Option<String>,
}

type MetaSignature = [Option<(SystemTime, u64)>; 2];

#[derive(Default)]
struct CachedConversationMeta {
    signature: Option<MetaSignature>,
    observation: Option<Option<u64>>,
    full: Option<PersistedConversationMeta>,
}

type ConversationMetaCells = BTreeMap<PathBuf, Arc<Mutex<CachedConversationMeta>>>;
static CONVERSATION_META: OnceLock<Mutex<ConversationMetaCells>> = OnceLock::new();

fn metadata_signature(private_state: &FilePath) -> Option<MetaSignature> {
    fn file(path: &FilePath) -> Result<Option<(SystemTime, u64)>, ()> {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(()),
        };
        if !metadata.is_file()
            || metadata.file_type().is_symlink()
            || !crate::server::single_link(path)
        {
            return Err(());
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x0400 != 0 {
                return Err(());
            }
        }
        Ok(Some((metadata.modified().map_err(|_| ())?, metadata.len())))
    }
    let database = file(&private_state.join("collaboration.sqlite")).ok()??;
    // SHM is checked for safety but is not content identity: readers update
    // its coordination state without changing persisted conversation data.
    file(&private_state.join("collaboration.sqlite-shm")).ok()?;
    Some([
        Some(database),
        file(&private_state.join("collaboration.sqlite-wal")).ok()?,
    ])
}

fn cached_meta(private_state: &FilePath, include_coordinator: bool) -> PersistedConversationMeta {
    let Some(signature) = metadata_signature(private_state) else {
        return PersistedConversationMeta::default();
    };
    let cell = {
        let mut entries = CONVERSATION_META
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if entries.len() >= 256 && !entries.contains_key(private_state) {
            entries.pop_first();
        }
        entries.entry(private_state.to_owned()).or_default().clone()
    };
    let mut cache = cell.lock().unwrap_or_else(|error| error.into_inner());
    if cache.signature.as_ref() != Some(&signature) {
        *cache = CachedConversationMeta {
            signature: Some(signature),
            ..Default::default()
        };
    }
    if include_coordinator {
        if let Some(meta) = &cache.full {
            return meta.clone();
        }
    } else if let Some(observed) = cache.observation {
        return PersistedConversationMeta {
            updated_at_ms: observed,
            ..Default::default()
        };
    }
    let meta = read_persisted_conversation_meta(private_state, include_coordinator);
    cache.observation = Some(meta.updated_at_ms);
    if include_coordinator {
        cache.full = Some(meta.clone());
    }
    meta
}

fn open_readonly_sqlite(private_state: &std::path::Path) -> Option<rusqlite::Connection> {
    use rusqlite::{Connection, OpenFlags};
    metadata_signature(private_state)?;
    let path = private_state.join("collaboration.sqlite");
    let metadata = std::fs::symlink_metadata(&path).ok()?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || !crate::server::single_link(&path)
    {
        return None;
    }
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    connection
        .busy_timeout(std::time::Duration::from_millis(200))
        .ok()?;
    Some(connection)
}

fn extract_coordinator_from_state_json(raw: &str) -> (Option<String>, Option<String>) {
    let Ok(state) = serde_json::from_str::<Value>(raw) else {
        return (None, None);
    };
    let Some(coord_id) = state
        .get("coordinator")
        .and_then(|coord| coord.get("instance_id"))
        .and_then(Value::as_str)
    else {
        return (None, None);
    };
    let Some(instance) = state
        .get("instances")
        .and_then(|instances| instances.get(coord_id))
    else {
        return (None, None);
    };
    let runtime = instance
        .get("runtime")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let label = instance
        .get("label")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    (runtime, label)
}

fn persisted_conversation_meta(private_state: &std::path::Path) -> PersistedConversationMeta {
    cached_meta(private_state, true)
}

fn read_persisted_conversation_meta(
    private_state: &FilePath,
    include_coordinator: bool,
) -> PersistedConversationMeta {
    let Some(connection) = open_readonly_sqlite(private_state) else {
        return PersistedConversationMeta {
            updated_at_ms: metadata_updated_at_ms(private_state),
            ..Default::default()
        };
    };
    let updated_at_ms = connection
        .query_row(
            "SELECT max(timestamp) FROM (
                SELECT max(observed_ms) AS timestamp FROM messages
                UNION ALL SELECT max(started_ms) FROM turns
                UNION ALL SELECT max(ended_ms) FROM turns
                UNION ALL SELECT max(json_extract(record, '$.last_activity_at_ms')) FROM turns
                UNION ALL SELECT max(json_extract(record, '$.started_at_ms')) FROM activities
                UNION ALL SELECT max(json_extract(record, '$.ended_at_ms')) FROM activities
            )",
            [],
            |row| row.get::<_, Option<u64>>(0),
        )
        .ok()
        .flatten()
        .or_else(|| metadata_updated_at_ms(private_state));
    if !include_coordinator {
        return PersistedConversationMeta {
            updated_at_ms,
            ..Default::default()
        };
    }
    let (coordinator_runtime, coordinator_label) = connection
        .query_row(
            "SELECT state FROM lab_state WHERE singleton = 1",
            [],
            |row| row.get::<_, String>(0),
        )
        .ok()
        .map(|raw| extract_coordinator_from_state_json(&raw))
        .unwrap_or((None, None));
    PersistedConversationMeta {
        updated_at_ms,
        coordinator_runtime,
        coordinator_label,
    }
}

fn persisted_observation_ms(private_state: &std::path::Path) -> Option<u64> {
    cached_meta(private_state, false).updated_at_ms
}

fn truncate_excerpt(input: &str, max_chars: usize) -> String {
    let mut cleaned = input.trim().to_owned();
    // Strip any previously injected cross-conversation reference blocks to avoid nested bloat.
    while let Some(start) = cleaned.find("<referenced_conversations>") {
        if let Some(rel_end) = cleaned[start..].find("</referenced_conversations>") {
            let end = start + rel_end + "</referenced_conversations>".len();
            cleaned.replace_range(start..end, "");
        } else {
            break;
        }
    }
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let prefix: String = trimmed.chars().take(max_chars).collect();
    format!("{prefix}…")
}

fn read_conversation_excerpt(
    private_state: &std::path::Path,
    include_excerpt: bool,
) -> (u64, Vec<Value>) {
    let Some(connection) = open_readonly_sqlite(private_state) else {
        return (0, Vec::new());
    };
    let message_count = connection
        .query_row(
            "SELECT COUNT(*) FROM messages
             WHERE json_extract(record, '$.author') IN ('user', 'coordinator')
               AND json_extract(record, '$.kind') = 'text'",
            [],
            |row| row.get::<_, u64>(0),
        )
        .unwrap_or(0);
    if !include_excerpt || message_count == 0 {
        return (message_count, Vec::new());
    }
    let Ok(mut stmt) = connection.prepare(
        "SELECT json_extract(record, '$.author'), json_extract(record, '$.text')
         FROM messages
         WHERE json_extract(record, '$.author') IN ('user', 'coordinator')
           AND json_extract(record, '$.kind') = 'text'
         ORDER BY seq DESC
         LIMIT 6",
    ) else {
        return (message_count, Vec::new());
    };
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<String>>(1)?,
            ))
        })
        .ok();
    let mut items = Vec::new();
    if let Some(rows) = rows {
        for row in rows.flatten() {
            if let (Some(author), Some(text)) = row {
                let text = truncate_excerpt(&text, 400);
                if !text.is_empty() {
                    items.push(json!({ "author": author, "text": text }));
                }
            }
        }
    }
    items.reverse();
    (message_count, items)
}

pub(crate) fn closed_updated_at_ms(
    project: &ProjectRegistration,
    conversation: &ConversationRegistration,
) -> Option<u64> {
    let private_state = conversation_private_state(project, conversation);
    persisted_observation_ms(&private_state).or_else(|| metadata_updated_at_ms(&private_state))
}

pub(crate) fn conversation_updated_at_ms(
    owner: &prismlab_collaboration::ProjectController,
) -> Option<u64> {
    owner.conversation.last_activity_at_ms().ok().flatten()
}

pub(crate) async fn project_conversation_items(
    manager: &Arc<Projects>,
    registration: &ProjectRegistration,
    conversations: Vec<ConversationRegistration>,
) -> Result<(Vec<Value>, Vec<String>), ApiError> {
    let conversation_count = conversations.len();
    let total = conversation_count;
    let reg_for_read = registration.clone();
    let manager_for_read = manager.clone();
    let (flags, lineage, base_value, conversations) = tokio::task::spawn_blocking(move || {
        let flags = Flags::read(&reg_for_read)?;
        let lineage = Lineage::read(&reg_for_read)?;
        let base_value = project_value(&reg_for_read, None)?;
        let reads = conversations
            .into_iter()
            .map(|conversation| {
                let opened = manager_for_read
                    .opened_conversation(&reg_for_read.project_id, &conversation.conversation_id)?;
                Ok((conversation, opened))
            })
            .collect::<Result<Vec<_>, ApiError>>()?;
        Ok::<_, ApiError>((flags, lineage, base_value, reads))
    })
    .await
    .map_err(|_| ApiError::storage())??;
    let mut set = tokio::task::JoinSet::new();
    for (idx, (conversation, opened)) in conversations.into_iter().enumerate() {
        let project_id = registration.project_id.clone();
        let registration = registration.clone();
        let manager = Arc::clone(manager);
        let base_value = base_value.clone();
        set.spawn(async move {
            let (mut value, open_status, updated_at_ms) = if let Some(state) = opened {
                let (value, updated_at_ms) = read_project(state, |owner| {
                    Ok((
                        project_value(&owner.registration, Some(owner))?,
                        conversation_updated_at_ms(owner),
                    ))
                })
                .await?;
                let status = value["status"]
                    .as_str()
                    .ok_or_else(ApiError::storage)?
                    .to_owned();
                (value, Some(status), updated_at_ms)
            } else {
                let mut closed_value = base_value;
                let private_state = conversation_private_state(&registration, &conversation);
                let meta = tokio::task::spawn_blocking(move || {
                    persisted_conversation_meta(&private_state)
                })
                .await
                .map_err(|_| ApiError::storage())?;
                if let Some(runtime) = meta.coordinator_runtime {
                    closed_value["coordinator_runtime"] = json!(runtime);
                }
                if let Some(label) = meta.coordinator_label {
                    closed_value["coordinator_label"] = json!(label);
                }
                (closed_value, None, meta.updated_at_ms)
            };
            value["conversation_count"] = json!(conversation_count);
            let mut item = summary(&registration, &conversation, value, updated_at_ms);
            if let Some(error) =
                manager.conversation_open_problem(&project_id, &conversation.conversation_id)
            {
                item["status"] = json!("needs_attention");
                item["open_problem"] = json!({
                    "error_code": error.code,
                    "message": error.message,
                });
            }
            Ok::<_, ApiError>((idx, item, open_status))
        });
    }

    let mut ordered: Vec<Option<(Value, Option<String>)>> = vec![None; total];
    while let Some(res) = set.join_next().await {
        let (idx, item, open_status) = res.map_err(|_| ApiError::storage())??;
        ordered[idx] = Some((item, open_status));
    }
    let mut items = Vec::with_capacity(total);
    let mut open_statuses = Vec::new();
    for (mut item, open_status) in ordered.into_iter().flatten() {
        flags.mark(&mut item);
        lineage.mark(&mut item);
        items.push(item);
        if let Some(status) = open_status {
            open_statuses.push(status);
        }
    }
    Ok((items, open_statuses))
}

#[derive(Deserialize)]
struct ResolveQuery {
    #[serde(default)]
    include_excerpt: bool,
}

async fn resolve_conversation(
    State(manager): State<Arc<Projects>>,
    Path(conversation_id): Path<String>,
    Query(query): Query<ResolveQuery>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&conversation_id)?;
    let candidates: Vec<(ProjectRegistration, ConversationRegistration)> = {
        let registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
        let mut found = Vec::new();
        for project in registry.list()? {
            if let Ok(conversations) = registry.conversations(&project.project_id) {
                for conversation in conversations {
                    if conversation.conversation_id == conversation_id {
                        found.push((project.clone(), conversation));
                    }
                }
            }
        }
        found
    };
    let mut matched: Option<(ProjectRegistration, ConversationRegistration, Flags)> = None;
    for (project, conversation) in candidates {
        let project_for_flags = project.clone();
        let flags = tokio::task::spawn_blocking(move || Flags::read(&project_for_flags))
            .await
            .map_err(|_| ApiError::storage())??;
        if conversation.conversation_id == prismlab_collaboration::DEFAULT_CONVERSATION
            && flags.deleted_default
        {
            continue;
        }
        matched = Some((project, conversation, flags));
        break;
    }
    let Some((project, conversation, flags)) = matched else {
        return Ok(Json(json!({
            "found": false,
            "conversation_id": conversation_id,
        })));
    };
    let private_state = conversation_private_state(&project, &conversation);
    let (open, status, coordinator_runtime, coordinator_label, updated_at_ms) = if let Some(state) =
        manager.opened_conversation(&project.project_id, &conversation.conversation_id)?
    {
        let (value, updated_at_ms) = read_project(state, |owner| {
            Ok((
                project_value(&owner.registration, Some(owner))?,
                conversation_updated_at_ms(owner),
            ))
        })
        .await?;
        (
            true,
            value["status"].as_str().unwrap_or("idle").to_owned(),
            value
                .get("coordinator_runtime")
                .and_then(Value::as_str)
                .map(str::to_owned),
            value
                .get("coordinator_label")
                .and_then(Value::as_str)
                .map(str::to_owned),
            updated_at_ms,
        )
    } else {
        let state_path = private_state.clone();
        let meta = tokio::task::spawn_blocking(move || persisted_conversation_meta(&state_path))
            .await
            .map_err(|_| ApiError::storage())?;
        (
            false,
            "closed".to_owned(),
            meta.coordinator_runtime,
            meta.coordinator_label,
            meta.updated_at_ms,
        )
    };
    let include_excerpt = query.include_excerpt;
    let excerpt_path = private_state;
    let (message_count, excerpt) = tokio::task::spawn_blocking(move || {
        read_conversation_excerpt(&excerpt_path, include_excerpt)
    })
    .await
    .map_err(|_| ApiError::storage())?;
    let mut payload = json!({
        "found": true,
        "project_id": project.project_id,
        "project_name": project.name,
        "workspace": project.workspace,
        "is_scratch": crate::projects::is_scratch_project(&project),
        "conversation_id": conversation.conversation_id,
        "name": conversation.name,
        "open": open,
        "status": status,
        "pinned": flags.pinned.contains(&conversation.conversation_id),
        "archived": flags.archived.contains(&conversation.conversation_id),
        "coordinator_runtime": coordinator_runtime,
        "coordinator_label": coordinator_label,
        "updated_at_ms": updated_at_ms,
        "message_count": message_count,
    });
    if include_excerpt {
        payload["excerpt"] = json!(excerpt);
    }
    Ok(Json(payload))
}

async fn list(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let (registration, conversations) = {
        let registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
        (
            registry.project(&project)?,
            registry.conversations(&project)?,
        )
    };
    let conversations =
        filter_visible_conversations(&registration, conversations, &Flags::read(&registration)?);
    let (items, _) = project_conversation_items(&manager, &registration, conversations).await?;
    Ok(Json(json!({"items":items})))
}

/// How the user keeps the list in order: pinned conversations first,
/// archived ones out of the way. A preference of this machine's list only;
/// nothing about the conversation itself, its team or its records changes.
/// Kept beside the Project's other private files rather than in the
/// registry, so that the registry's format stays as older versions read it.
#[derive(Default, serde::Serialize, Deserialize)]
pub(crate) struct Flags {
    #[serde(default)]
    pinned: std::collections::BTreeSet<String>,
    #[serde(default)]
    archived: std::collections::BTreeSet<String>,
    #[serde(default)]
    pub(crate) deleted_default: bool,
    /// The default's tombstone is written but its private files may remain:
    /// repeating its delete finishes the cleanup (`remove`).
    #[serde(default)]
    default_cleanup_pending: bool,
}

impl Flags {
    fn path(registration: &ProjectRegistration) -> std::path::PathBuf {
        registration.private_state.join("conversation-flags.json")
    }
    pub(crate) fn read(registration: &ProjectRegistration) -> Result<Self, ApiError> {
        let bytes = match std::fs::read(Self::path(registration)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(_) => return Err(ApiError::storage()),
        };
        serde_json::from_slice(&bytes).map_err(|_| ApiError::storage())
    }
    fn write(&self, registration: &ProjectRegistration) -> Result<(), ApiError> {
        let path = Self::path(registration);
        let partial = path.with_extension("json.partial");
        let bytes = serde_json::to_vec_pretty(self).map_err(|_| ApiError::storage())?;
        std::fs::write(&partial, bytes).map_err(|_| ApiError::storage())?;
        std::fs::rename(&partial, &path).map_err(|_| ApiError::storage())
    }
    fn mark(&self, item: &mut Value) {
        let id = item["conversation_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        item["pinned"] = json!(self.pinned.contains(&id));
        item["archived"] = json!(self.archived.contains(&id));
    }
}

/// Conversation ancestry lives beside the list preferences, not in the
/// registry database, so older registry versions continue to read it.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Lineage {
    edges: std::collections::BTreeMap<String, LineageRecord>,
    fork_commands: std::collections::BTreeMap<String, ForkCommandRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct LineageRecord {
    parent_conversation_id: String,
    fork_source_message_id: Option<String>,
    fork_source_label: Option<String>,
    created_at_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ForkRequestRecord {
    parent_conversation_id: String,
    name: Option<String>,
    fork_source_message_id: Option<String>,
    fork_source_label: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct ForkCommandRecord {
    request: ForkRequestRecord,
    resolved_name: String,
    conversation_id: Option<String>,
}

impl Lineage {
    fn path(registration: &ProjectRegistration) -> std::path::PathBuf {
        registration.private_state.join("conversation-lineage.json")
    }

    fn read(registration: &ProjectRegistration) -> Result<Self, ApiError> {
        let bytes = match std::fs::read(Self::path(registration)) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(_) => return Err(ApiError::storage()),
        };
        let lineage: Self = serde_json::from_slice(&bytes).map_err(|_| ApiError::storage())?;
        lineage.validate()?;
        Ok(lineage)
    }

    /// The registry mutex orders sidecar writers; rename publishes the
    /// complete replacement, matching Flags' atomic-write convention.
    fn write(&self, registration: &ProjectRegistration) -> Result<(), ApiError> {
        self.validate()?;
        let path = Self::path(registration);
        let partial = path.with_extension("json.partial");
        let bytes = serde_json::to_vec_pretty(self).map_err(|_| ApiError::storage())?;
        std::fs::write(&partial, bytes).map_err(|_| ApiError::storage())?;
        std::fs::rename(&partial, &path).map_err(|_| ApiError::storage())
    }

    fn validate(&self) -> Result<(), ApiError> {
        for child in self.edges.keys() {
            let mut visited = std::collections::BTreeSet::new();
            let mut current = child.as_str();
            while let Some(edge) = self.edges.get(current) {
                if !visited.insert(current) || edge.parent_conversation_id == current {
                    return Err(ApiError::storage());
                }
                current = edge.parent_conversation_id.as_str();
            }
        }
        Ok(())
    }

    fn ensure_acyclic_edge(&self, child: &str, parent: &str) -> Result<(), ApiError> {
        if child == parent {
            return Err(ApiError::invalid());
        }
        let mut visited = std::collections::BTreeSet::new();
        let mut current = parent;
        loop {
            if current == child {
                return Err(ApiError::invalid());
            }
            if !visited.insert(current) {
                return Err(ApiError::storage());
            }
            let Some(edge) = self.edges.get(current) else {
                return Ok(());
            };
            current = &edge.parent_conversation_id;
        }
    }

    fn mark(&self, item: &mut Value) {
        let id = item["conversation_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if let Some(edge) = self.edges.get(&id) {
            item["parent_conversation_id"] = json!(edge.parent_conversation_id);
            item["fork_source_message_id"] = json!(edge.fork_source_message_id);
            item["fork_source_label"] = json!(edge.fork_source_label);
        } else {
            item["parent_conversation_id"] = Value::Null;
            item["fork_source_message_id"] = Value::Null;
            item["fork_source_label"] = Value::Null;
        }
    }

    fn default_fork_name(
        &self,
        parent: &ConversationRegistration,
        conversations: &[ConversationRegistration],
    ) -> String {
        let sibling_ids: std::collections::BTreeSet<&str> = self
            .edges
            .iter()
            .filter(|(_, edge)| edge.parent_conversation_id == parent.conversation_id)
            .map(|(id, _)| id.as_str())
            .collect();
        let sibling_names: std::collections::BTreeSet<&str> = conversations
            .iter()
            .filter(|conversation| sibling_ids.contains(conversation.conversation_id.as_str()))
            .map(|conversation| conversation.name.as_str())
            .collect();

        let parent_name = parent.name.trim();
        for number in 1u64.. {
            let suffix = if number == 1 {
                " · 分支".to_owned()
            } else {
                format!(" · 分支 {number}")
            };
            let max_base_chars = 120usize.saturating_sub(suffix.chars().count());
            let base = parent_name
                .chars()
                .take(max_base_chars)
                .collect::<String>()
                .trim_end()
                .to_owned();
            let candidate = format!("{base}{suffix}");
            if !sibling_names.contains(candidate.as_str()) {
                return candidate;
            }
        }
        unreachable!("the fork title suffix space is not exhausted")
    }

    fn remove(&mut self, conversation_id: &str) {
        self.edges.remove(conversation_id);
        self.fork_commands
            .retain(|_, record| record.conversation_id.as_deref() != Some(conversation_id));
    }
}

async fn remove(
    State(manager): State<Arc<Projects>>,
    Path((project, conversation)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let manager_for_delete = Arc::clone(&manager);
    let project_for_delete = project.clone();
    let conversation_for_delete = conversation.clone();
    let (result, evicted) = tokio::task::spawn_blocking(move || {
        manager_for_delete.with_conversation_removal(
            &project_for_delete,
            &conversation_for_delete,
            |evict, set_conversation_count| {
                let mut registry = manager_for_delete
                    .registry
                    .lock()
                    .map_err(|_| ApiError::storage())?;
                let registration = registry.project(&project_for_delete)?;
                let mut flags = Flags::read(&registration)?;
                let mut lineage = Lineage::read(&registration)?;
                let conversations = registry.conversations(&project_for_delete)?;
                if !conversations
                    .iter()
                    .any(|item| item.conversation_id == conversation_for_delete)
                    || (conversation_for_delete == prismlab_collaboration::DEFAULT_CONVERSATION
                        && flags.deleted_default
                        && !flags.default_cleanup_pending)
                {
                    return Err(ApiError::not_found());
                }

                let remaining = filter_visible_conversations(
                    &registration,
                    conversations
                        .iter()
                        .filter(|item| item.conversation_id != conversation_for_delete)
                        .cloned()
                        .collect(),
                    &flags,
                );
                if remaining.is_empty() && !crate::projects::is_scratch_project(&registration) {
                    return Err(ApiError {
                        status: StatusCode::CONFLICT,
                        code: "cannot_delete_last_conversation",
                        message: "项目至少保留一个对话；先新建其他对话后再删除，或直接重命名。",
                    });
                }

                evict()?;
                let is_default =
                    conversation_for_delete == prismlab_collaboration::DEFAULT_CONVERSATION;
                if is_default {
                    // Persist the tombstone before removing data so a failed
                    // cleanup cannot reopen the deleted legacy conversation;
                    // the pending mark lets the same delete finish it.
                    flags.deleted_default = true;
                    flags.default_cleanup_pending = true;
                    flags
                        .pinned
                        .remove(prismlab_collaboration::DEFAULT_CONVERSATION);
                    flags
                        .archived
                        .remove(prismlab_collaboration::DEFAULT_CONVERSATION);
                    flags.write(&registration)?;
                    registry.clear_default_conversation_override(&project_for_delete)?;
                }

                // Private files go before what keeps this delete reachable (a
                // peer's registry row, the default's pending mark), so a failed
                // cleanup can be finished by the same delete. Each step
                // tolerates an earlier partial run.
                crate::drafts::delete_conversation_drafts(
                    &registration.private_state,
                    &registration.project_id,
                    &conversation_for_delete,
                )?;
                if is_default {
                    remove_default_conversation_databases(&registration.private_state)?;
                } else {
                    let directory = registration
                        .private_state
                        .join("conversations")
                        .join(&conversation_for_delete);
                    remove_conversation_directory(&directory)?;
                }

                lineage.remove(&conversation_for_delete);
                lineage.write(&registration)?;

                if is_default {
                    flags.default_cleanup_pending = false;
                    flags.write(&registration)?;
                } else {
                    flags.pinned.remove(&conversation_for_delete);
                    flags.archived.remove(&conversation_for_delete);
                    flags.write(&registration)?;
                    if !registry
                        .delete_conversation(&project_for_delete, &conversation_for_delete)?
                    {
                        return Err(ApiError::not_found());
                    }
                }

                let remaining = filter_visible_conversations(
                    &registration,
                    registry.conversations(&project_for_delete)?,
                    &flags,
                )
                .into_iter()
                .map(|item| item.conversation_id)
                .collect::<Vec<_>>();
                set_conversation_count(remaining.len());
                Ok(remaining)
            },
        )
    })
    .await
    .map_err(|_| ApiError::storage())??;
    if evicted {
        manager
            .shutdown_conversation_session(&project, &conversation)
            .await;
    }
    let remaining = result?;
    Ok(Json(json!({
        "deleted": true,
        "project_id": project,
        "conversation_id": conversation,
        "remaining_conversation_ids": remaining,
    })))
}
fn remove_conversation_directory(path: &std::path::Path) -> Result<(), ApiError> {
    for attempt in 0..5 {
        match std::fs::remove_dir_all(path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) if removable_after_retry(&error) && attempt < 4 => {
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
            Err(_) => return Err(ApiError::storage()),
        }
    }
    Ok(())
}

fn removable_after_retry(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::PermissionDenied
        || matches!(error.raw_os_error(), Some(32 | 33))
}

fn remove_default_conversation_databases(private_state: &std::path::Path) -> Result<(), ApiError> {
    const DATABASE_PREFIXES: [&str; 6] = [
        "collaboration.sqlite",
        "lab.sqlite",
        "application.sqlite",
        "activity.sqlite",
        "materials.sqlite",
        "sessions.sqlite",
    ];

    for entry in std::fs::read_dir(private_state).map_err(|_| ApiError::storage())? {
        let entry = entry.map_err(|_| ApiError::storage())?;
        let file_type = entry.file_type().map_err(|_| ApiError::storage())?;
        let name = entry.file_name();
        if file_type.is_file()
            && name.to_str().is_some_and(|name| {
                DATABASE_PREFIXES
                    .iter()
                    .any(|prefix| name.starts_with(prefix))
            })
        {
            let path = entry.path();
            for attempt in 0..5 {
                match std::fs::remove_file(&path) {
                    Ok(()) => break,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
                    Err(error) if removable_after_retry(&error) && attempt < 4 => {
                        std::thread::sleep(std::time::Duration::from_millis(30));
                    }
                    Err(_) => return Err(ApiError::storage()),
                }
            }
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rename {
    command_id: String,
    name: String,
}

/// Renaming is idempotent: the same name twice leaves the same result.
async fn rename(
    State(manager): State<Arc<Projects>>,
    Path((project, conversation)): Path<(String, String)>,
    Json(body): Json<Rename>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&body.command_id)?;
    let name = body.name.trim().to_owned();
    let (registration, renamed, flags, lineage) = {
        let mut registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
        let registration = registry.project(&project)?;
        let flags = Flags::read(&registration)?;
        if conversation == prismlab_collaboration::DEFAULT_CONVERSATION && flags.deleted_default {
            return Err(ApiError::not_found());
        }
        let lineage = Lineage::read(&registration)?;
        let renamed = registry.rename_conversation(&project, &conversation, &name)?;
        (registration, renamed, flags, lineage)
    };
    let (value, updated_at_ms) =
        if let Some(state) = manager.opened_conversation(&project, &conversation)? {
            let name = name.clone();
            state
                .inspect(move |owner| {
                    // An open conversation shows its name from its controller.
                    owner.conversation_registration.name = name;
                    Ok((
                        project_value(&owner.registration, Some(owner))?,
                        conversation_updated_at_ms(owner),
                    ))
                })
                .await?
        } else {
            (
                project_value(&registration, None)?,
                closed_updated_at_ms(&registration, &renamed),
            )
        };
    let mut item = summary(&registration, &renamed, value, updated_at_ms);
    flags.mark(&mut item);
    lineage.mark(&mut item);
    Ok(Json(item))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fork {
    command_id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    source_message_id: Option<String>,
    #[serde(default)]
    source_label: Option<String>,
}

fn normalize_fork_name(name: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(name) = name else {
        return Ok(None);
    };
    let name = name.trim();
    if name.is_empty() {
        return Ok(None);
    }
    if name.len() > 16 * 1024 {
        return Err(ApiError::invalid());
    }
    Ok(Some(name.to_owned()))
}

fn normalize_source_message_id(value: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.chars().any(char::is_control) {
        return Err(ApiError::invalid());
    }
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 128 {
        return Err(ApiError::invalid());
    }
    Ok(Some(value.to_owned()))
}

fn normalize_source_label(value: Option<String>) -> Result<Option<String>, ApiError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.chars().any(char::is_control) {
        return Err(ApiError::invalid());
    }
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().count() > 160 {
        return Err(ApiError::invalid());
    }
    Ok(Some(value.to_owned()))
}

fn now_ms() -> Result<u64, ApiError> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| elapsed.as_millis().try_into().ok())
        .ok_or_else(ApiError::storage)
}

async fn fork(
    State(manager): State<Arc<Projects>>,
    Path((project, parent_id)): Path<(String, String)>,
    Json(body): Json<Fork>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&body.command_id)?;
    let request = ForkRequestRecord {
        parent_conversation_id: parent_id.clone(),
        name: normalize_fork_name(body.name)?,
        fork_source_message_id: normalize_source_message_id(body.source_message_id)?,
        fork_source_label: normalize_source_label(body.source_label)?,
    };
    let command_id = body.command_id;

    let (registration, conversation, flags, lineage, count) = {
        let mut registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
        let registration = registry.project(&project)?;
        let flags = Flags::read(&registration)?;
        if parent_id == prismlab_collaboration::DEFAULT_CONVERSATION && flags.deleted_default {
            return Err(ApiError::not_found());
        }
        let parent = registry.conversation(&project, &parent_id)?;
        let mut lineage = Lineage::read(&registration)?;
        let existing = registry.conversations(&project)?;

        if let Some(previous) = lineage.fork_commands.get(&command_id) {
            if previous.request != request {
                return Err(prismlab_collaboration::CollaborationError::IdempotencyConflict.into());
            }
            if let Some(conversation_id) = &previous.conversation_id {
                let conversation = registry.conversation(&project, conversation_id)?;
                let Some(record) = lineage.edges.get(conversation_id) else {
                    return Err(ApiError::storage());
                };
                if record.parent_conversation_id != request.parent_conversation_id
                    || record.fork_source_message_id != request.fork_source_message_id
                    || record.fork_source_label != request.fork_source_label
                {
                    return Err(ApiError::storage());
                }
                let count = filter_visible_conversations(&registration, existing, &flags).len();
                (registration, conversation, flags, lineage, count)
            } else {
                let resolved_name = previous.resolved_name.clone();
                create_or_resume_fork(
                    &mut registry,
                    &registration,
                    &project,
                    &command_id,
                    &parent,
                    request,
                    resolved_name,
                    true,
                    &existing,
                    flags,
                    lineage,
                )?
            }
        } else {
            let resolved_name = request
                .name
                .clone()
                .unwrap_or_else(|| lineage.default_fork_name(&parent, &existing));
            if resolved_name.trim().is_empty() || resolved_name.len() > 16 * 1024 {
                return Err(ApiError::invalid());
            }
            lineage.fork_commands.insert(
                command_id.clone(),
                ForkCommandRecord {
                    request: request.clone(),
                    resolved_name: resolved_name.clone(),
                    conversation_id: None,
                },
            );
            lineage.write(&registration)?;
            create_or_resume_fork(
                &mut registry,
                &registration,
                &project,
                &command_id,
                &parent,
                request,
                resolved_name,
                false,
                &existing,
                flags,
                lineage,
            )?
        }
    };

    manager.update_conversation_count(&project, count)?;
    let (value, updated_at_ms) = if let Some(state) =
        manager.opened_conversation(&project, &conversation.conversation_id)?
    {
        let (value, updated_at_ms) = read_project(state, |owner| {
            Ok((
                project_value(&owner.registration, Some(owner))?,
                conversation_updated_at_ms(owner),
            ))
        })
        .await?;
        (value, updated_at_ms)
    } else {
        (
            project_value(&registration, None)?,
            closed_updated_at_ms(&registration, &conversation),
        )
    };
    let mut item = summary(&registration, &conversation, value, updated_at_ms);
    flags.mark(&mut item);
    lineage.mark(&mut item);
    Ok(Json(item))
}

#[allow(clippy::too_many_arguments)]
fn create_or_resume_fork(
    registry: &mut prismlab_collaboration::ProjectRegistry,
    registration: &ProjectRegistration,
    project: &str,
    command_id: &str,
    parent: &ConversationRegistration,
    request: ForkRequestRecord,
    resolved_name: String,
    resume_pending: bool,
    existing: &[ConversationRegistration],
    flags: Flags,
    mut lineage: Lineage,
) -> Result<
    (
        ProjectRegistration,
        ConversationRegistration,
        Flags,
        Lineage,
        usize,
    ),
    ApiError,
> {
    let known_conversation_ids = existing
        .iter()
        .map(|item| item.conversation_id.as_str())
        .collect::<std::collections::BTreeSet<_>>();

    let created = match registry.create_conversation(project, command_id, &resolved_name) {
        Ok(created) => created,
        Err(error) => {
            if !resume_pending {
                lineage.fork_commands.remove(command_id);
                lineage.write(registration)?;
            }
            return Err(error.into());
        }
    };
    if !resume_pending && known_conversation_ids.contains(created.conversation_id.as_str()) {
        lineage.fork_commands.remove(command_id);
        lineage.write(registration)?;
        return Err(prismlab_collaboration::CollaborationError::IdempotencyConflict.into());
    }
    lineage.ensure_acyclic_edge(&created.conversation_id, &parent.conversation_id)?;
    let record = LineageRecord {
        parent_conversation_id: request.parent_conversation_id.clone(),
        fork_source_message_id: request.fork_source_message_id.clone(),
        fork_source_label: request.fork_source_label.clone(),
        created_at_ms: now_ms()?,
    };
    lineage
        .edges
        .insert(created.conversation_id.clone(), record);
    let Some(command) = lineage.fork_commands.get_mut(command_id) else {
        return Err(ApiError::storage());
    };
    command.conversation_id = Some(created.conversation_id.clone());
    lineage.write(registration)?;

    let count =
        filter_visible_conversations(registration, registry.conversations(project)?, &flags).len();
    Ok((registration.clone(), created, flags, lineage, count))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetFlags {
    pinned: Option<bool>,
    archived: Option<bool>,
}

async fn set_flags(
    State(manager): State<Arc<Projects>>,
    Path((project, conversation)): Path<(String, String)>,
    Json(body): Json<SetFlags>,
) -> Result<Json<Value>, ApiError> {
    // The registry lock orders writers of the file.
    let registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
    let registration = registry.project(&project)?;
    let mut flags = Flags::read(&registration)?;
    if conversation == prismlab_collaboration::DEFAULT_CONVERSATION && flags.deleted_default {
        return Err(ApiError::not_found());
    }
    let identity = registry.conversation(&project, &conversation)?;
    let id = identity.conversation_id;
    for (set, wanted) in [
        (&mut flags.pinned, body.pinned),
        (&mut flags.archived, body.archived),
    ] {
        match wanted {
            Some(true) => {
                set.insert(id.clone());
            }
            Some(false) => {
                set.remove(&id);
            }
            None => {}
        }
    }
    flags.write(&registration)?;
    Ok(Json(
        json!({"conversation_id": id, "pinned": flags.pinned.contains(&id), "archived": flags.archived.contains(&id)}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    command_id: String,
    name: String,
}

async fn create(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Create>,
) -> Result<Json<Value>, ApiError> {
    let (registration, conversation, count, flags, lineage) = {
        let mut registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
        let registration = registry.project(&project)?;
        let flags = Flags::read(&registration)?;
        let lineage = Lineage::read(&registration)?;
        let existing = registry.conversations(&project)?;
        let conversation = create_conversation_with_placeholder(
            &mut registry,
            &project,
            &body.command_id,
            &body.name,
            &existing,
        )?;
        let count =
            filter_visible_conversations(&registration, registry.conversations(&project)?, &flags)
                .len();
        (registration, conversation, count, flags, lineage)
    };
    manager.update_conversation_count(&project, count)?;
    let (value, updated_at_ms) =
        if let Ok(state) = manager.conversation(&project, &conversation.conversation_id) {
            state
                .inspect(|owner| {
                    Ok((
                        project_value(&owner.registration, Some(owner))?,
                        conversation_updated_at_ms(owner),
                    ))
                })
                .await?
        } else {
            (
                project_value(&registration, None)?,
                closed_updated_at_ms(&registration, &conversation),
            )
        };
    let mut item = summary(&registration, &conversation, value, updated_at_ms);
    flags.mark(&mut item);
    lineage.mark(&mut item);
    Ok(Json(item))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    command_id: String,
}

async fn open(
    State(manager): State<Arc<Projects>>,
    Path((project, conversation)): Path<(String, String)>,
    Json(body): Json<Open>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&body.command_id)?;
    if conversation == prismlab_collaboration::DEFAULT_CONVERSATION {
        let registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
        let registration = registry.project(&project)?;
        if Flags::read(&registration)?.deleted_default {
            return Err(ApiError::not_found());
        }
    }
    Ok(Json(manager.open_and_warmup(project, conversation).await?))
}

async fn snapshot(
    State(manager): State<Arc<Projects>>,
    Path((project, conversation)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    manager
        .registry
        .lock()
        .map_err(|_| ApiError::storage())?
        .conversation(&project, &conversation)?;
    manager
        .conversation(&project, &conversation)?
        .inspect(|owner| Ok(Json(snapshot_value(owner)?)))
        .await
}

async fn forward(
    State(manager): State<Arc<Projects>>,
    Path((project, conversation, tail)): Path<(String, String, String)>,
    mut request: Request,
) -> Response {
    let allowed = matches!(
        tail.split('/').next(),
        Some(
            "instances"
                | "agent-models"
                | "coordinator"
                | "authorize"
                | "messages"
                | "control"
                | "coordinator-wakeup"
                | "recovery"
                | "session-recovery"
                | "tasks"
                | "task-records"
                | "sessions"
                | "process-resources"
                | "native-background"
                | "native-quota"
                | "questions"
                | "approvals"
                | "side-questions"
                | "feed"
                | "activities"
                | "materials"
                | "conventions"
                | "experiment-ledgers"
                | "experiment-ledger-proposals"
                | "experiment-ledger-adoptions"
                | "experiment-ledger-declines"
                | "experiment-ledger-resume"
                | "material-comments"
                | "material-comment-replies"
                | "material-comment-status"
                | "plans"
                | "material-imports"
                | "dispatch-rules"
                | "rule-enforcement"
                | "workspace-file"
                | "ui-drafts"
                | "team"
                | "turns"
                | "usage-pricing"
        )
    );
    if !allowed {
        return ApiError::not_found().into_response();
    }
    let validated = manager
        .registry
        .lock()
        .map_err(|_| ApiError::storage())
        .and_then(|registry| {
            registry
                .conversation(&project, &conversation)
                .map_err(ApiError::from)
        });
    if let Err(error) = validated {
        return error.into_response();
    }
    if let Err(error) = manager.conversation(&project, &conversation) {
        return error.into_response();
    }
    // Use the already validated encoded path, not decoded user segments, when
    // rewriting. The inner router extracts its own scoped path parameters.
    let path = request.uri().path();
    let prefix = path.split('/').take(5).collect::<Vec<_>>().join("/");
    let encoded_tail = path.split('/').skip(7).collect::<Vec<_>>().join("/");
    let target = format!(
        "{prefix}/{encoded_tail}{}",
        request
            .uri()
            .query()
            .map(|query| format!("?{query}"))
            .unwrap_or_default()
    );
    let Ok(uri) = target.parse::<Uri>() else {
        return ApiError::invalid().into_response();
    };
    *request.uri_mut() = uri;
    request.extensions_mut().clear();
    match crate::projects::routes(manager.scoped(&project, &conversation))
        .oneshot(request)
        .await
    {
        Ok(response) => response,
        Err(error) => match error {},
    }
}

#[cfg(test)]
mod fork_tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use http_body_util::BodyExt;
    use hyper_util::rt::TokioIo;
    use std::{
        net::SocketAddr,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };
    use tokio::{net::TcpStream, task::JoinHandle};

    const PROJECT: &str = "/api/v1/projects/fork-project";
    static NEXT: AtomicU64 = AtomicU64::new(1);

    #[test]
    fn closed_metadata_cache_separates_timestamp_and_coordinator_reads() {
        let root = std::env::temp_dir()
            .join(prismlab_collaboration::fresh_id("prismlab-meta-cache-").unwrap());
        std::fs::create_dir(&root).unwrap();
        let mut store = prismlab_collaboration::ConversationStore::open(
            &root.join("collaboration.sqlite"),
            "project",
        )
        .unwrap();
        let first = persisted_observation_ms(&root);
        let cell = CONVERSATION_META.get().unwrap().lock().unwrap()[&root].clone();
        assert!(cell.lock().unwrap().full.is_none());
        assert_eq!(persisted_observation_ms(&root), first);
        let _ = persisted_conversation_meta(&root);
        assert!(cell.lock().unwrap().full.is_some());
        store
            .append(prismlab_collaboration::ChatMessage {
                id: "new-message".into(),
                sequence: 0,
                author: prismlab_collaboration::MessageAuthor::User,
                instance_id: None,
                task_id: None,
                run_id: None,
                kind: prismlab_collaboration::MessageKind::Text,
                text: "new activity".into(),
                delivery: prismlab_collaboration::MessageDelivery::Queued,
                turn_id: None,
                recipient: None,
                source_outbox: None,
                target_run: None,
            })
            .unwrap();
        let updated = persisted_observation_ms(&root);
        assert!(updated.is_some());
        assert!(cell.lock().unwrap().full.is_none());
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn closed_metadata_rejects_a_linked_wal_instead_of_treating_it_as_absent() {
        let root = std::env::temp_dir()
            .join(prismlab_collaboration::fresh_id("prismlab-meta-linked-").unwrap());
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("collaboration.sqlite"), b"not opened").unwrap();
        let outside = root.join("outside");
        std::fs::write(&outside, b"outside").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("collaboration.sqlite-wal")).unwrap();
        assert!(metadata_signature(&root).is_none());
        assert!(open_readonly_sqlite(&root).is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    struct TestServer {
        root: PathBuf,
        private_state: PathBuf,
        default_project: Option<crate::server::AppState>,
        address: SocketAddr,
        token: String,
        stop: Option<tokio::sync::oneshot::Sender<()>>,
        task: Option<JoinHandle<Result<(), crate::StartupError>>>,
    }

    impl TestServer {
        async fn start() -> Self {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "prismlab-fork-http-{}-{now}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(root.join("workspace")).unwrap();
            std::fs::create_dir_all(root.join("private")).unwrap();
            std::fs::create_dir_all(root.join("web")).unwrap();
            std::fs::write(
                root.join("web/index.html"),
                "<!doctype html><html><body>PrismLab</body></html>",
            )
            .unwrap();

            let config = crate::Config {
                workspace: root.join("workspace"),
                private_state: root.join("private"),
                project: prismlab_domain::ProjectId::new("fork-project").unwrap(),
                web_dir: root.join("web"),
                port: 0,
                ready_file: None,
                parent_stdin: false,
                agent_config_root: None,
            };
            let agents = crate::agents::AgentDirectory::load(None, |_| None);
            let server = crate::server::LocalServer::bind_with_agents(config, agents)
                .await
                .unwrap();
            let address = server.address();
            let token = server
                .launch_url()
                .split_once("#token=")
                .map(|(_, token)| token.to_owned())
                .unwrap();
            let default_project = server.default_project();
            let private_state = default_project
                .owned
                .lock()
                .unwrap()
                .registration
                .private_state
                .clone();
            let (stop, stopped) = tokio::sync::oneshot::channel();
            let task = tokio::spawn(server.run_until(async move {
                let _ = stopped.await;
            }));
            Self {
                root,
                private_state,
                default_project: Some(default_project),
                address,
                token,
                stop: Some(stop),
                task: Some(task),
            }
        }

        async fn request(
            &self,
            method: &str,
            path: &str,
            body: Value,
            authorized: bool,
        ) -> (axum::http::StatusCode, Value) {
            let stream = TcpStream::connect(self.address).await.unwrap();
            let (mut sender, connection) =
                hyper::client::conn::http1::handshake::<_, Body>(TokioIo::new(stream))
                    .await
                    .unwrap();
            tokio::spawn(async move {
                let _ = connection.await;
            });
            let uri = format!("http://{}{}", self.address, path);
            let mut request = Request::builder()
                .method(method)
                .uri(uri)
                .header("host", self.address.to_string())
                .header("content-type", "application/json");
            if authorized {
                request = request.header("authorization", format!("Bearer {}", self.token));
            }
            let response = sender
                .send_request(request.body(Body::from(body.to_string())).unwrap())
                .await
                .unwrap();
            let status = response.status();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            let value = serde_json::from_slice(&bytes).unwrap();
            (status, value)
        }

        async fn shutdown(mut self) {
            self.default_project.take();
            if let Some(stop) = self.stop.take() {
                let _ = stop.send(());
            }
            if let Some(task) = self.task.take() {
                let _ = task.await;
            }
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.default_project.take();
            if let Some(stop) = self.stop.take() {
                let _ = stop.send(());
            }
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    async fn create_conversation(server: &TestServer, command: &str, name: &str) -> String {
        let (status, item) = server
            .request(
                "POST",
                &format!("{PROJECT}/conversations"),
                json!({"command_id":command,"name":name}),
                true,
            )
            .await;
        assert_eq!(status, axum::http::StatusCode::OK, "{item}");
        item["conversation_id"].as_str().unwrap().to_owned()
    }

    async fn fork_conversation(
        server: &TestServer,
        parent: &str,
        extra: Value,
    ) -> (axum::http::StatusCode, Value) {
        server
            .request(
                "POST",
                &format!("{PROJECT}/conversations/{parent}/fork"),
                extra,
                true,
            )
            .await
    }

    #[tokio::test]
    async fn fork_requires_bearer_authentication() {
        let server = TestServer::start().await;
        let (status, _) = server
            .request(
                "POST",
                &format!("{PROJECT}/conversations/default/fork"),
                json!({"command_id":"unauthorized-fork"}),
                false,
            )
            .await;
        assert_eq!(status, axum::http::StatusCode::UNAUTHORIZED);
        server.shutdown().await;
    }

    #[tokio::test]
    async fn fork_creates_independent_conversation_and_persists_lineage_in_list() {
        let server = TestServer::start().await;
        let parent = create_conversation(&server, "fork-parent", "研究主线").await;
        let parent_path = format!("{PROJECT}/conversations/{parent}");
        let (status, opened) = server
            .request(
                "POST",
                &format!("{parent_path}/open"),
                json!({"command_id":"open-fork-parent"}),
                true,
            )
            .await;
        assert_eq!(status, axum::http::StatusCode::OK, "{opened}");

        let parent_state = server.private_state.join("conversations").join(&parent);
        assert!(parent_state.join("collaboration.sqlite").is_file());
        std::fs::write(parent_state.join("parent-only-marker"), b"parent state").unwrap();

        let (status, child) = fork_conversation(
            &server,
            &parent,
            json!({
                "command_id":"fork-from-parent",
                "source_message_id":"message-42",
                "source_label":"  实验结果  "
            }),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::OK, "{child}");
        let child_id = child["conversation_id"].as_str().unwrap().to_owned();
        assert_ne!(child_id, parent);
        assert_eq!(child["name"], "研究主线 · 分支");
        assert_eq!(child["parent_conversation_id"], parent);
        assert_eq!(child["fork_source_message_id"], "message-42");
        assert_eq!(child["fork_source_label"], "实验结果");
        assert_eq!(child["pinned"], false);
        assert_eq!(child["archived"], false);
        for field in [
            "project_id",
            "conversation_id",
            "name",
            "workspace",
            "open",
            "status",
            "updated_at_ms",
            "pinned",
            "archived",
            "parent_conversation_id",
            "fork_source_message_id",
            "fork_source_label",
        ] {
            assert!(child.get(field).is_some(), "missing field {field}");
        }

        let child_state = server.private_state.join("conversations").join(&child_id);
        assert!(!child_state.exists());
        let lineage: Value = serde_json::from_slice(
            &std::fs::read(server.private_state.join("conversation-lineage.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            lineage["edges"][&child_id]["parent_conversation_id"],
            parent
        );
        assert_eq!(
            lineage["edges"][&child_id]["fork_source_message_id"],
            "message-42"
        );

        let (status, opened_child) = server
            .request(
                "POST",
                &format!("{PROJECT}/conversations/{child_id}/open"),
                json!({"command_id":"open-fork-child"}),
                true,
            )
            .await;
        assert_eq!(status, axum::http::StatusCode::OK, "{opened_child}");
        assert!(child_state.join("collaboration.sqlite").is_file());
        assert_ne!(
            std::fs::canonicalize(parent_state.join("collaboration.sqlite")).unwrap(),
            std::fs::canonicalize(child_state.join("collaboration.sqlite")).unwrap()
        );
        assert!(!child_state.join("parent-only-marker").exists());

        let (status, listed) = server
            .request(
                "GET",
                &format!("{PROJECT}/conversations"),
                Value::Null,
                true,
            )
            .await;
        assert_eq!(status, axum::http::StatusCode::OK, "{listed}");
        let items = listed["items"].as_array().unwrap();
        let child_item = items
            .iter()
            .find(|item| item["conversation_id"] == child_id)
            .unwrap();
        assert_eq!(child_item["parent_conversation_id"], parent);
        assert_eq!(child_item["fork_source_message_id"], "message-42");
        assert_eq!(child_item["fork_source_label"], "实验结果");
        let parent_item = items
            .iter()
            .find(|item| item["conversation_id"] == parent)
            .unwrap();
        assert_eq!(parent_item["parent_conversation_id"], Value::Null);
        assert_eq!(parent_item["fork_source_message_id"], Value::Null);
        server.shutdown().await;
    }

    #[tokio::test]
    async fn fork_replays_same_command_and_rejects_different_request() {
        let server = TestServer::start().await;
        let parent = create_conversation(&server, "fork-idempotency-parent", "研究").await;
        let body = json!({
            "command_id":"fork-idempotency",
            "source_message_id":"message-7"
        });
        let (first_status, first) = fork_conversation(&server, &parent, body.clone()).await;
        let (second_status, second) = fork_conversation(&server, &parent, body).await;
        assert_eq!(first_status, axum::http::StatusCode::OK, "{first}");
        assert_eq!(second_status, axum::http::StatusCode::OK, "{second}");
        assert_eq!(first["conversation_id"], second["conversation_id"]);

        let (status, conflict) = fork_conversation(
            &server,
            &parent,
            json!({
                "command_id":"fork-idempotency",
                "source_message_id":"message-8"
            }),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::CONFLICT, "{conflict}");
        assert_eq!(conflict["error"]["code"], "idempotency_conflict");

        let (third_status, third) =
            fork_conversation(&server, &parent, json!({"command_id":"fork-sibling-two"})).await;
        assert_eq!(third_status, axum::http::StatusCode::OK, "{third}");
        assert_eq!(third["name"], "研究 · 分支 2");
        server.shutdown().await;
    }

    #[tokio::test]
    async fn deleting_a_fork_removes_only_its_own_lineage_and_keeps_parent() {
        let server = TestServer::start().await;
        let parent = create_conversation(&server, "fork-delete-parent", "父对话").await;
        let (status, child) =
            fork_conversation(&server, &parent, json!({"command_id":"fork-delete-child"})).await;
        assert_eq!(status, axum::http::StatusCode::OK, "{child}");
        let child_id = child["conversation_id"].as_str().unwrap().to_owned();

        let (status, deleted) = server
            .request(
                "DELETE",
                &format!("{PROJECT}/conversations/{child_id}"),
                Value::Null,
                true,
            )
            .await;
        assert_eq!(status, axum::http::StatusCode::OK, "{deleted}");
        let lineage: Value = serde_json::from_slice(
            &std::fs::read(server.private_state.join("conversation-lineage.json")).unwrap(),
        )
        .unwrap();
        assert!(lineage["edges"].get(&child_id).is_none());

        let (status, listed) = server
            .request(
                "GET",
                &format!("{PROJECT}/conversations"),
                Value::Null,
                true,
            )
            .await;
        assert_eq!(status, axum::http::StatusCode::OK, "{listed}");
        assert!(listed["items"].as_array().unwrap().iter().any(|item| {
            item["conversation_id"] == parent && item["parent_conversation_id"] == Value::Null
        }));
        assert!(
            !listed["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["conversation_id"] == child_id)
        );
        server.shutdown().await;
    }

    #[tokio::test]
    async fn deleting_parent_keeps_child_listable_with_missing_parent_reference() {
        let server = TestServer::start().await;
        let parent = create_conversation(&server, "fork-orphan-parent", "即将删除的父对话").await;
        let (status, child) =
            fork_conversation(&server, &parent, json!({"command_id":"fork-orphan-child"})).await;
        assert_eq!(status, axum::http::StatusCode::OK, "{child}");
        let child_id = child["conversation_id"].as_str().unwrap().to_owned();

        let (status, deleted) = server
            .request(
                "DELETE",
                &format!("{PROJECT}/conversations/{parent}"),
                Value::Null,
                true,
            )
            .await;
        assert_eq!(status, axum::http::StatusCode::OK, "{deleted}");

        let (status, listed) = server
            .request(
                "GET",
                &format!("{PROJECT}/conversations"),
                Value::Null,
                true,
            )
            .await;
        assert_eq!(status, axum::http::StatusCode::OK, "{listed}");
        let child_item = listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["conversation_id"] == child_id)
            .unwrap();
        assert_eq!(child_item["parent_conversation_id"], parent);
        assert_eq!(child_item["fork_source_message_id"], Value::Null);
        server.shutdown().await;
    }

    #[tokio::test]
    async fn conversation_scoped_side_questions_route_is_forwarded() {
        let server = TestServer::start().await;
        let conv = create_conversation(&server, "side-q-conv", "旁路测试对话").await;
        let conv_path = format!("{PROJECT}/conversations/{conv}/side-questions");

        // Unopened conversation is recognized by forward (not rejected as 404).
        let (status, unopened) = server
            .request(
                "POST",
                &conv_path,
                json!({"command_id":"side-q-unopened","question":"尚未打开"}),
                true,
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{unopened}");
        assert_eq!(unopened["error"]["code"], "invalid_transition");

        // Open the conversation and verify forwarding reaches `projects::side_question`.
        let (status, opened) = server
            .request(
                "POST",
                &format!("{PROJECT}/conversations/{conv}/open"),
                json!({"command_id":"open-side-q-conv"}),
                true,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{opened}");

        let (status, refused) = server
            .request(
                "POST",
                &conv_path,
                json!({"command_id":"side-q-conv-ask","question":"请解释当前分支"}),
                true,
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["error"]["code"], "side_question_unavailable");
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains("主控")
        );

        // Invalid payload on the default conversation-scoped path returns 400, not 404.
        let (status, invalid) = server
            .request(
                "POST",
                &format!("{PROJECT}/conversations/default/side-questions"),
                json!({"command_id":"side-q-default-bad","question":""}),
                true,
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
        assert_eq!(invalid["error"]["code"], "invalid_request");

        // Missing bearer auth and unknown conversation remain properly guarded.
        let (status, _) = server
            .request(
                "POST",
                &conv_path,
                json!({"command_id":"side-q-unauth","question":"未认证"}),
                false,
            )
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        let (status, missing) = server
            .request(
                "POST",
                &format!("{PROJECT}/conversations/missing-conv/side-questions"),
                json!({"command_id":"side-q-missing","question":"不存在的对话"}),
                true,
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
        assert_eq!(missing["error"]["code"], "not_found");

        server.shutdown().await;
    }

    #[tokio::test]
    async fn side_question_checks_idempotency_before_availability() {
        let server = TestServer::start().await;
        let question = "为什么选这个基线？";
        let exchange: prismlab_collaboration::SideQuestionExchange =
            serde_json::from_value(json!({
                "id": "side-question-recorded-1",
                "command_id": "side-q-recorded",
                "question": question,
                "answer": "为了与先前消融保持可比性。",
                "status": "answered",
                "error": null,
                "asked_at_ms": 1_700_000_000_000u64,
                "answered_at_ms": 1_700_000_001_000u64
            }))
            .unwrap();
        let fingerprint = ("side_question", question.to_owned());
        server
            .default_project
            .as_ref()
            .unwrap()
            .owned
            .lock()
            .unwrap()
            .conversation
            .decide("side-q-recorded", None, &fingerprint, |state| {
                state.side_questions.insert(exchange.id.clone(), exchange);
                Ok(())
            })
            .unwrap();

        // 1. Unavailable (no coordinator): idempotent replay succeeds (200),
        // conflicting reuse returns 409 idempotency_conflict (never masked),
        // and fresh commands return 409 side_question_unavailable with reason.
        for path in [
            format!("{PROJECT}/side-questions"),
            format!("{PROJECT}/conversations/default/side-questions"),
        ] {
            let (status, replayed) = server
                .request(
                    "POST",
                    &path,
                    json!({"command_id":"side-q-recorded","question":"  为什么选这个基线？  "}),
                    true,
                )
                .await;
            assert_eq!(status, StatusCode::OK, "{path}: {replayed}");
            assert!(
                replayed["side_questions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|item| item["id"] == "side-question-recorded-1"),
                "{path}: {replayed}"
            );

            let (status, conflict) = server
                .request(
                    "POST",
                    &path,
                    json!({"command_id":"side-q-recorded","question":"换一个不同的问题"}),
                    true,
                )
                .await;
            assert_eq!(status, StatusCode::CONFLICT, "{path}: {conflict}");
            assert_eq!(conflict["error"]["code"], "idempotency_conflict");
        }

        let (status, unavailable) = server
            .request(
                "POST",
                &format!("{PROJECT}/side-questions"),
                json!({"command_id":"side-q-fresh-no-coord","question":"新问题"}),
                true,
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{unavailable}");
        assert_eq!(unavailable["error"]["code"], "side_question_unavailable");
        assert!(
            unavailable["error"]["message"]
                .as_str()
                .unwrap()
                .contains("主控")
        );

        // 2. Paused conversation (with a coordinator that supports `/btw`):
        // replay still succeeds, conflict stays idempotency_conflict, and
        // fresh command reports pause reason.
        server
            .default_project
            .as_ref()
            .unwrap()
            .owned
            .lock()
            .unwrap()
            .conversation
            .decide("pause-for-side-q", None, &"pause-for-side-q", |state| {
                state.instances.insert(
                    "lead".into(),
                    prismlab_collaboration::AgentInstance {
                        instance_id: "lead".into(),
                        version: 1,
                        label: "Claude".into(),
                        runtime: prismlab_collaboration::AgentRuntime::Claude,
                        model: None,
                        role_description: None,
                        reasoning_effort: None,
                        service_tier: None,
                        fast_mode: None,
                        ultracode: None,
                        reasoning_native_reset: false,
                        profile: None,
                    },
                );
                state.coordinator = Some(prismlab_collaboration::Coordinator {
                    instance_id: "lead".into(),
                    session_id: None,
                });
                state.control = prismlab_collaboration::LabControl::Paused;
                Ok(())
            })
            .unwrap();

        let (status, replayed) = server
            .request(
                "POST",
                &format!("{PROJECT}/side-questions"),
                json!({"command_id":"side-q-recorded","question":question}),
                true,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{replayed}");

        let (status, conflict) = server
            .request(
                "POST",
                &format!("{PROJECT}/side-questions"),
                json!({"command_id":"side-q-recorded","question":"暂停时冲突"}),
                true,
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
        assert_eq!(conflict["error"]["code"], "idempotency_conflict");

        let (status, paused) = server
            .request(
                "POST",
                &format!("{PROJECT}/side-questions"),
                json!({"command_id":"side-q-fresh-paused","question":"暂停时新提问"}),
                true,
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{paused}");
        assert_eq!(paused["error"]["code"], "side_question_unavailable");
        assert!(
            paused["error"]["message"]
                .as_str()
                .unwrap()
                .contains("暂停")
        );

        // 3. Budget exhausted: replay still succeeds, conflict stays
        // idempotency_conflict, and fresh command reports budget reason.
        server
            .default_project
            .as_ref()
            .unwrap()
            .owned
            .lock()
            .unwrap()
            .conversation
            .decide("budget-for-side-q", None, &"budget-for-side-q", |state| {
                state.control = prismlab_collaboration::LabControl::Active;
                state.authorization.max_turns = 1;
                state.authorization.used_turns = 1;
                Ok(())
            })
            .unwrap();

        let (status, replayed) = server
            .request(
                "POST",
                &format!("{PROJECT}/side-questions"),
                json!({"command_id":"side-q-recorded","question":question}),
                true,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{replayed}");

        let (status, conflict) = server
            .request(
                "POST",
                &format!("{PROJECT}/side-questions"),
                json!({"command_id":"side-q-recorded","question":"预算耗尽时冲突"}),
                true,
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
        assert_eq!(conflict["error"]["code"], "idempotency_conflict");

        let (status, budget) = server
            .request(
                "POST",
                &format!("{PROJECT}/side-questions"),
                json!({"command_id":"side-q-fresh-budget","question":"预算耗尽时新提问"}),
                true,
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{budget}");
        assert_eq!(budget["error"]["code"], "side_question_unavailable");
        assert!(
            budget["error"]["message"]
                .as_str()
                .unwrap()
                .contains("预算")
        );

        server.shutdown().await;
    }

    #[tokio::test]
    async fn conversation_ids_use_short_pl_prefix_and_resolve_across_projects() {
        let server = TestServer::start().await;
        let (status, created) = server
            .request(
                "POST",
                &format!("{PROJECT}/conversations"),
                json!({"command_id":"cmd-short-id","name":"跨对话引用测试"}),
                true,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let conv_id = created["conversation_id"].as_str().unwrap().to_owned();
        assert!(
            conv_id.starts_with("pl-c-") && conv_id.len() == 17,
            "expected short pl-c-<12> conversation_id, got {conv_id}"
        );
        assert!(
            conv_id[5..]
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
            "expected lowercase alphanumeric suffix, got {conv_id}"
        );

        let (status, resolved) = server
            .request(
                "GET",
                &format!("/api/v1/conversations/resolve/{conv_id}?include_excerpt=true"),
                Value::Null,
                true,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{resolved}");
        assert_eq!(resolved["found"], true);
        assert_eq!(resolved["conversation_id"], conv_id);
        assert_eq!(resolved["name"], "跨对话引用测试");
        assert_eq!(resolved["excerpt"], json!([]));

        let (status, missing) = server
            .request(
                "GET",
                "/api/v1/conversations/resolve/pl-c-000000000000",
                Value::Null,
                true,
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{missing}");
        assert_eq!(missing["found"], false);

        server.shutdown().await;
    }
}
