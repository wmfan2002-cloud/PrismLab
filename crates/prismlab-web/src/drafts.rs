//! Private UI drafts. Saving a draft never sends an Agent input or changes a task.
use std::{
    fs,
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path as RoutePath, State},
    http::StatusCode,
    routing::get,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{error::ApiError, projects::Projects};

const MAX_DRAFT_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Composer,
    References,
    Questions,
    Approvals,
    Queue,
    Run,
    MaterialComments,
}

impl Kind {
    const fn name(self) -> &'static str {
        match self {
            Self::Composer => "composer",
            Self::References => "references",
            Self::Questions => "questions",
            Self::Approvals => "approvals",
            Self::Queue => "queue",
            Self::Run => "run",
            Self::MaterialComments => "material_comments",
        }
    }
    fn parse(value: &str) -> Result<Self, ApiError> {
        match value {
            "composer" => Ok(Self::Composer),
            "references" => Ok(Self::References),
            "questions" => Ok(Self::Questions),
            "approvals" => Ok(Self::Approvals),
            "queue" => Ok(Self::Queue),
            "run" => Ok(Self::Run),
            "material_comments" => Ok(Self::MaterialComments),
            _ => Err(storage()),
        }
    }
}

#[derive(Serialize)]
struct Draft {
    kind: Kind,
    key: String,
    version: String,
    write_id: String,
    value: Value,
    updated_at_ms: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Save {
    kind: Kind,
    key: String,
    expected_version: String,
    write_id: String,
    value: Value,
}

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route("/api/v1/projects/{project}/ui-drafts", get(list).put(save))
        .layer(DefaultBodyLimit::max(MAX_DRAFT_BYTES + 4096))
}

fn storage() -> ApiError {
    ApiError {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        code: "draft_storage_error",
        message: "本机草稿未能读取或保存。请保留当前内容并重试。",
    }
}

fn sql(error: rusqlite::Error) -> ApiError {
    match error {
        rusqlite::Error::SqliteFailure(error, _)
            if matches!(
                error.code,
                rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
            ) =>
        {
            ApiError::busy()
        }
        _ => storage(),
    }
}

fn ordinary_file(path: &Path) -> Result<(), ApiError> {
    match fs::symlink_metadata(path) {
        Ok(meta)
            if meta.is_file()
                && !meta.file_type().is_symlink()
                && crate::server::single_link(path) =>
        {
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(storage()),
    }
}

fn open(root: &Path, project: &str) -> Result<Connection, ApiError> {
    let path = root.join("ui-drafts.sqlite");
    for name in [
        "ui-drafts.sqlite",
        "ui-drafts.sqlite-wal",
        "ui-drafts.sqlite-shm",
        "ui-drafts.sqlite-journal",
    ] {
        ordinary_file(&root.join(name))?;
    }
    if !path.exists() {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                ordinary_file(&path)?
            }
            Err(_) => return Err(storage()),
        }
    }
    let mut db = Connection::open(&path).map_err(sql)?;
    db.busy_timeout(Duration::from_millis(750)).map_err(sql)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sql)?;
    let version: i64 = tx
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(sql)?;
    if version == 0 {
        let tables: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table'",
                [],
                |row| row.get(0),
            )
            .map_err(sql)?;
        if tables != 0 {
            return Err(storage());
        }
        tx.execute_batch("CREATE TABLE owner(project TEXT NOT NULL); CREATE TABLE drafts(conversation TEXT NOT NULL,kind TEXT NOT NULL,key TEXT NOT NULL,version INTEGER NOT NULL,write_id TEXT NOT NULL,value TEXT NOT NULL,updated_at_ms TEXT NOT NULL,PRIMARY KEY(conversation,kind,key)); PRAGMA user_version=1;").map_err(sql)?;
        tx.execute("INSERT INTO owner(project) VALUES(?1)", [project])
            .map_err(sql)?;
    } else if version != 1 {
        return Err(storage());
    }
    let stored: String = tx
        .query_row("SELECT project FROM owner", [], |row| row.get(0))
        .map_err(sql)?;
    if stored != project {
        return Err(storage());
    }
    tx.commit().map_err(sql)?;
    Ok(db)
}

pub(crate) fn delete_conversation_drafts(
    private_state: &Path,
    expected_project: &str,
    conversation: &str,
) -> Result<(), ApiError> {
    let path = private_state.join("ui-drafts.sqlite");
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(storage()),
        Ok(_) => ordinary_file(&path)?,
    }
    for name in [
        "ui-drafts.sqlite-wal",
        "ui-drafts.sqlite-shm",
        "ui-drafts.sqlite-journal",
    ] {
        ordinary_file(&private_state.join(name))?;
    }

    let mut db = Connection::open(&path).map_err(sql)?;
    db.busy_timeout(Duration::from_millis(750)).map_err(sql)?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sql)?;
    let version: i64 = tx
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(sql)?;
    if version != 1 {
        return Err(storage());
    }
    let stored_project: String = tx
        .query_row("SELECT project FROM owner", [], |row| row.get(0))
        .map_err(sql)?;
    let owners: i64 = tx
        .query_row("SELECT COUNT(*) FROM owner", [], |row| row.get(0))
        .map_err(sql)?;
    if owners != 1 || stored_project != expected_project {
        return Err(storage());
    }
    tx.execute("DELETE FROM drafts WHERE conversation=?1", [conversation])
        .map_err(sql)?;
    tx.commit().map_err(sql)
}

fn decode_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<(String, String, i64, String, String, String)> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
    ))
}

fn decode(row: (String, String, i64, String, String, String)) -> Result<Draft, ApiError> {
    if row.2 < 1 {
        return Err(storage());
    }
    Ok(Draft {
        kind: Kind::parse(&row.0)?,
        key: row.1,
        version: row.2.to_string(),
        write_id: row.3,
        value: serde_json::from_str(&row.4).map_err(|_| storage())?,
        updated_at_ms: row.5,
    })
}

async fn list(
    State(projects): State<Arc<Projects>>,
    RoutePath(project): RoutePath<String>,
) -> Result<Json<Value>, ApiError> {
    projects.project(&project)?.inspect(move |owner| {
        let conversation = &owner.conversation_registration.conversation_id;
        let db = open(&owner.registration.private_state, &project)?;
        let mut query = db.prepare("SELECT kind,key,version,write_id,value,updated_at_ms FROM drafts WHERE conversation=?1 ORDER BY kind,key").map_err(sql)?;
        let items = query.query_map([conversation], decode_row).map_err(sql)?.map(|row| decode(row.map_err(sql)?)).collect::<Result<Vec<_>, _>>()?;
        Ok(Json(serde_json::json!({"project_id":project,"conversation_id":conversation,"items":items})))
    }).await
}

async fn save(
    State(projects): State<Arc<Projects>>,
    RoutePath(project): RoutePath<String>,
    Json(body): Json<Save>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&body.write_id)?;
    if body.key.len() > 2048 || body.key.chars().any(char::is_control) {
        return Err(ApiError::invalid());
    }
    let expected = body
        .expected_version
        .parse::<i64>()
        .map_err(|_| ApiError::invalid())?;
    if expected < 0 {
        return Err(ApiError::invalid());
    }
    let encoded = serde_json::to_string(&body.value).map_err(|_| ApiError::invalid())?;
    if encoded.len() > MAX_DRAFT_BYTES {
        return Err(ApiError {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            code: "draft_too_large",
            message: "这份草稿超过本机保存上限，请先复制内容并减少所附代码片段。",
        });
    }
    projects.project(&project)?.inspect(move |owner| {
        let conversation = &owner.conversation_registration.conversation_id;
        let mut db = open(&owner.registration.private_state, &project)?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate).map_err(sql)?;
        let previous = tx.query_row("SELECT kind,key,version,write_id,value,updated_at_ms FROM drafts WHERE conversation=?1 AND kind=?2 AND key=?3", params![conversation, body.kind.name(), body.key], decode_row).optional().map_err(sql)?.map(decode).transpose()?;
        if let Some(previous) = &previous {
            if previous.write_id == body.write_id {
                if previous.value != body.value { return Err(ApiError { status: StatusCode::CONFLICT, code: "draft_write_conflict", message: "草稿保存标识对应其他内容，请重新读取后核对。" }); }
                return Ok(Json(serde_json::json!({"project_id":project,"conversation_id":conversation,"draft":previous})));
            }
        }
        let current = previous.as_ref().map_or(Ok(0), |draft| draft.version.parse::<i64>().map_err(|_| storage()))?;
        if current != expected { return Err(ApiError { status: StatusCode::CONFLICT, code: "draft_version_conflict", message: "另一窗口已更新这份草稿。当前输入已保留，请核对两份内容。" }); }
        let version = current.checked_add(1).ok_or_else(storage)?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| storage())?.as_millis().to_string();
        tx.execute("INSERT INTO drafts(conversation,kind,key,version,write_id,value,updated_at_ms) VALUES(?1,?2,?3,?4,?5,?6,?7) ON CONFLICT(conversation,kind,key) DO UPDATE SET version=excluded.version,write_id=excluded.write_id,value=excluded.value,updated_at_ms=excluded.updated_at_ms", params![conversation, body.kind.name(), body.key, version, body.write_id, encoded, now]).map_err(sql)?;
        tx.commit().map_err(sql)?;
        let draft = Draft { kind: body.kind, key: body.key, version: version.to_string(), write_id: body.write_id, value: body.value, updated_at_ms: now };
        Ok(Json(serde_json::json!({"project_id":project,"conversation_id":conversation,"draft":draft})))
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_rejects_a_drafts_database_owned_by_another_project() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "prismlab-draft-owner-{}-{unique}",
            std::process::id()
        ));
        fs::create_dir(&root).unwrap();

        let db = open(&root, "project-owner").unwrap();
        db.execute(
            "INSERT INTO drafts(conversation,kind,key,version,write_id,value,updated_at_ms) VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params!["conversation-1", "composer", "input", 1, "write-1", "\"draft text\"", "1"],
        )
        .unwrap();
        drop(db);

        let error =
            delete_conversation_drafts(&root, "different-project", "conversation-1").unwrap_err();
        assert_eq!(error.code, "draft_storage_error");

        let db = open(&root, "project-owner").unwrap();
        let rows: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM drafts WHERE conversation=?1",
                ["conversation-1"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 1);
        drop(db);
        fs::remove_dir_all(root).unwrap();
    }
}
