//! WAL-inclusive, in-memory capture. Only sanitized pages reach the bundle.

use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

use prismlab_collaboration::read_private_database;
use prismlab_host::agent_config::ConfigBackupCapture;
use rusqlite::{
    Connection, OptionalExtension,
    backup::{Backup, StepResult},
    types::Value as SqlValue,
};
use serde_json::Value;

use super::{DatabaseKind, failure, storage};
use crate::error::ApiError;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DatabaseIdentity {
    pub schema: u32,
    pub application_id: u32,
    pub project_id: Option<String>,
    pub conversation_identity: Option<String>,
}

pub(super) fn identity(
    connection: &Connection,
    kind: DatabaseKind,
) -> Result<DatabaseIdentity, ApiError> {
    let schema = connection
        .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
        .map_err(|_| storage())?;
    let application_id = connection
        .pragma_query_value(None, "application_id", |row| row.get::<_, u32>(0))
        .map_err(|_| storage())?;
    let allowed = match kind {
        DatabaseKind::Registry => (1..=4).contains(&schema) && application_id == 1347572807,
        DatabaseKind::Templates => schema == 1 && application_id == 0x50525450,
        DatabaseKind::Application => (1..=12).contains(&schema) && application_id == 0x50524c42,
        DatabaseKind::Collaboration => (1..=15).contains(&schema) && application_id == 0,
        DatabaseKind::Drafts => schema == 1 && application_id == 0,
    };
    if !allowed {
        return Err(failure(
            "backup_unsupported_schema",
            "此数据库格式不受当前备份及恢复版本支持，原数据保留。",
        ));
    }
    let project_id = match kind {
        DatabaseKind::Application => Some(
            connection
                .query_row("SELECT id FROM project WHERE singleton=1", [], |row| {
                    row.get(0)
                })
                .map_err(|_| storage())?,
        ),
        DatabaseKind::Collaboration => Some(
            connection
                .query_row(
                    "SELECT project FROM lab_state WHERE singleton=1",
                    [],
                    |row| row.get(0),
                )
                .map_err(|_| storage())?,
        ),
        DatabaseKind::Drafts => Some(
            connection
                .query_row("SELECT project FROM owner", [], |row| row.get(0))
                .map_err(|_| storage())?,
        ),
        _ => None,
    };
    let conversation_identity = if kind == DatabaseKind::Collaboration && schema >= 10 {
        Some(
            connection
                .query_row(
                    "SELECT id FROM conversation_identity WHERE singleton=1",
                    [],
                    |row| row.get(0),
                )
                .map_err(|_| storage())?,
        )
    } else {
        None
    };
    Ok(DatabaseIdentity {
        schema,
        application_id,
        project_id,
        conversation_identity,
    })
}

pub(super) fn inspect(
    path: &Path,
    kind: DatabaseKind,
) -> Result<Option<DatabaseIdentity>, ApiError> {
    let root = path.parent().ok_or_else(storage)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(storage)?;
    let Some(reader) = read_private_database(root, name)? else {
        return Ok(None);
    };
    let identity = identity(&reader, kind)?;
    let count: u64 = reader
        .pragma_query_value(None, "page_count", |row| row.get(0))
        .map_err(|_| storage())?;
    let size: u64 = reader
        .pragma_query_value(None, "page_size", |row| row.get(0))
        .map_err(|_| storage())?;
    if count.saturating_mul(size) > super::MAX_FILE_BYTES as u64 {
        return Err(failure(
            "backup_capacity",
            "单个 Lab 数据库超过 256 MiB 备份上限，未发布部分数据库。",
        ));
    }
    reader.verify_paths()?;
    Ok(Some(identity))
}

pub(super) struct CapturedDatabase {
    pub connection: Connection,
    pub identity: DatabaseIdentity,
    pub sanitized_fields: usize,
}
impl std::fmt::Debug for CapturedDatabase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CapturedDatabase")
            .field("identity", &self.identity)
            .finish_non_exhaustive()
    }
}

pub(super) fn capture(
    path: &Path,
    kind: DatabaseKind,
    filter: Option<&ConfigBackupCapture>,
) -> Result<Option<CapturedDatabase>, ApiError> {
    let Some(reader) = read_private_database(
        path.parent().ok_or_else(storage)?,
        path.file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(storage)?,
    )?
    else {
        return Ok(None);
    };
    let identity = identity(&reader, kind)?;
    let count: u64 = reader
        .pragma_query_value(None, "page_count", |row| row.get(0))
        .map_err(|_| storage())?;
    let size: u64 = reader
        .pragma_query_value(None, "page_size", |row| row.get(0))
        .map_err(|_| storage())?;
    if count.saturating_mul(size) > super::MAX_FILE_BYTES as u64 {
        return Err(failure(
            "backup_capacity",
            "单个 Lab 数据库超过 256 MiB 备份上限，未发布部分数据库。",
        ));
    }
    if kind == DatabaseKind::Registry && identity.schema >= 4 {
        let pending: bool = reader.query_row("SELECT EXISTS(SELECT 1 FROM project_relocations WHERE phase IN ('prepared','rolling_back'))", [], |row| row.get(0)).map_err(|_| storage())?;
        if pending {
            return Err(failure(
                "backup_relocation_pending",
                "项目迁移仍待处理，请先完成原迁移或恢复，再建立配套备份。",
            ));
        }
    }
    let mut memory = Connection::open_in_memory().map_err(|_| storage())?;
    copy(&reader, &mut memory)?;
    reader.verify_paths()?;
    let mut replacements = BTreeMap::new();
    match kind {
        DatabaseKind::Application => {
            let mut query = memory
                .prepare("SELECT token FROM delivery_attempts")
                .map_err(|_| storage())?;
            let tokens = query
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|_| storage())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| storage())?;
            for token in tokens {
                replacements.insert(token, prismlab_collaboration::fresh_id("retired-claim-")?);
            }
        }
        DatabaseKind::Registry if identity.schema >= 4 => {
            let mut query = memory
                .prepare("SELECT token FROM project_relocation_previews")
                .map_err(|_| storage())?;
            let tokens = query
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|_| storage())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| storage())?;
            for token in tokens {
                replacements.insert(token, prismlab_collaboration::fresh_id("retired-preview-")?);
            }
        }
        _ => {}
    }
    let sanitized_fields = sanitize(&memory, filter, &replacements)?;
    // Rebuild pages after redaction: old claim tokens and deleted credential
    // fragments must not survive in a freelist or a rollback page.
    memory.execute_batch("VACUUM").map_err(|_| storage())?;
    if self::identity(&memory, kind)? != identity {
        return Err(storage());
    }
    Ok(Some(CapturedDatabase {
        connection: memory,
        identity,
        sanitized_fields,
    }))
}

fn copy(source: &Connection, destination: &mut Connection) -> Result<(), ApiError> {
    let backup = Backup::new(source, destination).map_err(|_| storage())?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match backup.step(256).map_err(|_| storage())? {
            StepResult::Done => return Ok(()),
            StepResult::More => {}
            StepResult::Busy | StepResult::Locked if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10))
            }
            _ => {
                return Err(failure(
                    "backup_database_busy",
                    "数据库快照未能取得一致读取，请稍后重新备份。",
                ));
            }
        }
        if Instant::now() >= deadline {
            return Err(failure(
                "backup_database_busy",
                "数据库快照未能在读取窗口内完成，未发布备份。",
            ));
        }
    }
}

pub(super) fn publish(connection: &Connection, path: &Path) -> Result<(), ApiError> {
    super::files::write_new(path, &[])?;
    let mut destination = Connection::open(path).map_err(|_| storage())?;
    copy(connection, &mut destination)?;
    destination
        .pragma_update(None, "journal_mode", "DELETE")
        .map_err(|_| storage())?;
    destination.close().map_err(|_| storage())?;
    Ok(())
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn scrub_text(
    text: &str,
    filter: Option<&ConfigBackupCapture>,
    replacements: &BTreeMap<String, String>,
) -> String {
    let mut text = filter.map_or_else(
        || ConfigBackupCapture::redact_credential_context(text),
        |filter| filter.redact_text(text),
    );
    for (before, after) in replacements {
        text = text.replace(before, after);
    }
    text
}

fn scrub_value(
    value: &mut Value,
    filter: Option<&ConfigBackupCapture>,
    replacements: &BTreeMap<String, String>,
) {
    match value {
        Value::String(text) => *text = scrub_text(text, filter, replacements),
        Value::Array(values) => values
            .iter_mut()
            .for_each(|value| scrub_value(value, filter, replacements)),
        Value::Object(values) => {
            for (name, value) in values {
                let sensitive = matches!(
                    name.to_ascii_lowercase().as_str(),
                    "api_key"
                        | "apikey"
                        | "access_token"
                        | "refresh_token"
                        | "bridge_token"
                        | "password"
                        | "client_secret"
                );
                if sensitive && value.is_string() {
                    *value = Value::String("[凭据已排除]".into());
                } else {
                    scrub_value(value, filter, replacements);
                }
            }
        }
        _ => {}
    }
}

fn sanitize(
    connection: &Connection,
    filter: Option<&ConfigBackupCapture>,
    replacements: &BTreeMap<String, String>,
) -> Result<usize, ApiError> {
    let tables = {
        let mut query = connection.prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name").map_err(|_| storage())?;
        query
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|_| storage())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| storage())?
    };
    let mut changed = 0;
    connection
        .execute_batch("PRAGMA foreign_keys=OFF; BEGIN IMMEDIATE")
        .map_err(|_| storage())?;
    for table in tables {
        let columns = {
            let mut query = connection
                .prepare(&format!("PRAGMA table_xinfo({})", quote(&table)))
                .map_err(|_| storage())?;
            query
                .query_map([], |row| {
                    Ok((row.get::<_, String>(1)?, row.get::<_, i64>(6)?))
                })
                .map_err(|_| storage())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| storage())?
                .into_iter()
                .filter(|(_, hidden)| *hidden == 0)
                .map(|(name, _)| name)
                .collect::<Vec<_>>()
        };
        // All current Lab stores use rowid tables; generated projections are
        // excluded so their expression continues to derive the sanitized row.
        let rows = {
            let mut query = connection
                .prepare(&format!(
                    "SELECT rowid,{} FROM {}",
                    columns
                        .iter()
                        .map(|name| quote(name))
                        .collect::<Vec<_>>()
                        .join(","),
                    quote(&table)
                ))
                .map_err(|_| storage())?;
            query
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        (0..columns.len())
                            .map(|index| row.get::<_, SqlValue>(index + 1))
                            .collect::<Result<Vec<_>, _>>()?,
                    ))
                })
                .map_err(|_| storage())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| storage())?
        };
        for (rowid, values) in rows {
            for (column, value) in columns.iter().zip(values) {
                let SqlValue::Text(text) = value else {
                    continue;
                };
                let after = if let Ok(mut value) = serde_json::from_str::<Value>(&text) {
                    scrub_value(&mut value, filter, replacements);
                    let after = serde_json::to_string(&value).map_err(|_| storage())?;
                    // Formatting is not itself a change in persisted meaning.
                    if serde_json::from_str::<Value>(&text).ok().as_ref() == Some(&value) {
                        text.clone()
                    } else {
                        after
                    }
                } else {
                    scrub_text(&text, filter, replacements)
                };
                if after != text {
                    connection
                        .execute(
                            &format!(
                                "UPDATE {} SET {}=?1 WHERE rowid=?2",
                                quote(&table),
                                quote(column)
                            ),
                            rusqlite::params![after, rowid],
                        )
                        .map_err(|_| storage())?;
                    changed += 1;
                }
            }
        }
    }
    connection.execute_batch("COMMIT").map_err(|_| storage())?;
    let violation: Option<String> = connection
        .query_row("PRAGMA foreign_key_check", [], |row| row.get(0))
        .optional()
        .map_err(|_| storage())?;
    if violation.is_some() {
        return Err(storage());
    }
    Ok(changed)
}

pub(super) fn pause_restored(path: &Path) -> Result<(), ApiError> {
    let connection = Connection::open(path).map_err(|_| storage())?;
    // Preserve the input journals and their unknown/accepted states. Only
    // automatic wake-up is disabled until the user resumes restored work.
    connection.execute("UPDATE lab_state SET state=json_set(state,'$.control','paused','$.paused_for_shutdown',json('false')) WHERE singleton=1", []).map_err(|_| storage())?;
    connection.execute_batch("VACUUM").map_err(|_| storage())?;
    Ok(())
}
