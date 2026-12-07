//! Authenticated APIs for Lab-curated Skills and delivered-context manifests.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    extract::{
        Path as AxumPath, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::StatusCode,
    routing::{get, post},
};
use prismlab_collaboration::{
    CollaborationError as AuditError, ContextManifest, CuratedSkillRecord, ManifestError,
    ManifestMaterial, ManifestMcpServer, ManifestMember, ManifestSkill, SkillCuratorError,
    SkillCuratorStore, SkillDeliveryMode, SkillRevisionInput,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::{error::ApiError, projects::Projects, server::AppState};

const SKILL_CURATOR_DIRECTORY: &str = "skill-curator";
const CONTEXT_AUDIT_DATABASE: &str = "context-audit.sqlite";
const MAX_AUDIT_RECORD_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DeliveryStatus {
    Prepared,
    Written,
    Accepted,
    Failed,
    Uncertain,
}

impl DeliveryStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::Written => "written",
            Self::Accepted => "accepted",
            Self::Failed => "failed",
            Self::Uncertain => "uncertain",
        }
    }
}

/// All timestamps are Lab observations. Recovery cannot reconstruct the
/// original acceptance clock from a turn's terminal state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReceiptSource {
    NativeInputAccepted,
    NativeSteeringAccepted,
    RecoveredPersistedReceipt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DeliveryInputKind {
    Turn,
    Steering,
}

impl DeliveryInputKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Turn => "turn",
            Self::Steering => "steering",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ResourceKind {
    Material,
    Skill,
    Mcp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ReferenceDelivery {
    Index,
    OnDemand,
    Selected,
    ObservedText,
    Excerpt,
}

/// Observable references are separate from the manifest's complete-source claims.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResourceReference {
    pub kind: ResourceKind,
    pub resource_id: String,
    pub version: Option<String>,
    pub delivery: ReferenceDelivery,
    pub observed_bytes: u64,
    pub content_sha256: Option<String>,
    #[serde(default)]
    pub evidence: Option<prismlab_application::MaterialEvidenceRef>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SourceGapCode {
    SkillCoreDigestMissing,
    SkillCoreDigestMismatch,
    MaterialDigestMissing,
    MaterialContentNotDelivered,
    NativeMcpInventoryUnobserved,
    NativeSkillDeliveryUnobserved,
    McpToolsNotDelivered,
    ResourceSnapshotMissing,
    ResourceInputNotDelivered,
    HistoricalInputUnavailable,
    MetadataRedacted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SourceGap {
    pub code: SourceGapCode,
    pub resource_id: Option<String>,
}

/// Frozen before the native write; status is advanced only from transport facts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ManifestDelivery {
    pub input_id: String,
    pub input_kind: DeliveryInputKind,
    pub session_id: String,
    pub attempt_id: String,
    pub turn_id: String,
    pub manifest: ContextManifest,
    pub input_bytes: u64,
    pub source_gaps: Vec<SourceGap>,
    pub references: Vec<ResourceReference>,
    #[serde(default)]
    pub compaction_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CompactionStatus {
    Prepared,
    OutputSpilled,
    Requested,
    Succeeded,
    Failed,
    Unsupported,
}

impl CompactionStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::OutputSpilled => "output_spilled",
            Self::Requested => "requested",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Unsupported => "unsupported",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(clippy::enum_variant_names)]
pub(crate) enum CompactionCoverage {
    LabObservedProjection,
    LabObservedProjectionSinceResume,
    LabObservedProjectionPartial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CompactionTrigger {
    LabRequested,
    NativeReported,
    OutputThreshold,
}

/// Only locator integrity metadata crosses the audit HTTP boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct AuditSpill {
    pub spill_id: String,
    pub byte_len: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CompactionAudit {
    pub compaction_id: String,
    pub session_id: String,
    pub attempt_id: String,
    pub run_id: Option<String>,
    pub turn_id: Option<String>,
    #[serde(default)]
    pub item_id: Option<String>,
    pub captured_at_ms: u64,
    pub trigger: CompactionTrigger,
    pub coverage: CompactionCoverage,
    pub before_bytes: u64,
    pub after_bytes: u64,
    pub pruned_entries: u64,
    pub spills: Vec<AuditSpill>,
}

/// One writer per native adapter, all serialized by SQLite in the conversation root.
pub(crate) struct ContextAuditStore {
    connection: Connection,
}

impl ContextAuditStore {
    pub(crate) fn open_writer(root: &Path, workspace: &Path) -> Result<Self, AuditError> {
        let root = checked_audit_root(root, workspace)?.ok_or(AuditError::Storage)?;
        for suffix in ["", "-wal", "-shm", "-journal"] {
            check_audit_file(&root.join(format!("{CONTEXT_AUDIT_DATABASE}{suffix}")))?;
        }
        let path = root.join(CONTEXT_AUDIT_DATABASE);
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
                    check_audit_file(&path)?;
                }
                Err(_) => return Err(AuditError::Storage),
            }
        }
        let mut connection = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        connection.busy_timeout(std::time::Duration::from_millis(750))?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: u32 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        match version {
            0 => {
                let tables: u64 = transaction.query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='table'",
                    [],
                    |row| row.get(0),
                )?;
                if tables != 0 {
                    return Err(AuditError::CorruptStore);
                }
                transaction.execute_batch(
                    "CREATE TABLE context_manifest_deliveries(
                        seq INTEGER PRIMARY KEY AUTOINCREMENT,
                        run_id TEXT NOT NULL, task_id TEXT NOT NULL, revision INTEGER NOT NULL,
                        session_id TEXT NOT NULL, attempt_id TEXT NOT NULL, turn_id TEXT NOT NULL,
                        input_id TEXT NOT NULL UNIQUE, input_kind TEXT NOT NULL CHECK(input_kind IN ('turn','steering')),
                        delivery TEXT NOT NULL CHECK(delivery IN ('prepared','written','accepted','failed','uncertain')),
                        captured_at_ms INTEGER NOT NULL, accepted_at_ms INTEGER,
                        receipt_source TEXT CHECK(receipt_source IN ('native_input_accepted','native_steering_accepted','recovered_persisted_receipt')),
                        input_bytes INTEGER NOT NULL, manifest_json TEXT NOT NULL,
                        source_gaps_json TEXT NOT NULL, references_json TEXT NOT NULL,
                        compaction_ids_json TEXT NOT NULL);
                     CREATE INDEX context_manifest_run ON context_manifest_deliveries(run_id,seq);
                     CREATE TABLE context_compactions(
                        seq INTEGER PRIMARY KEY AUTOINCREMENT,
                        compaction_id TEXT NOT NULL UNIQUE, session_id TEXT NOT NULL,
                        attempt_id TEXT NOT NULL, run_id TEXT, turn_id TEXT,
                        captured_at_ms INTEGER NOT NULL,
                        native_status TEXT NOT NULL CHECK(native_status IN ('prepared','output_spilled','requested','succeeded','failed','unsupported')),
                        summary_delivered_turn TEXT, record_json TEXT NOT NULL);
                     CREATE INDEX context_compaction_run ON context_compactions(run_id,seq);
                     CREATE INDEX context_compaction_session ON context_compactions(session_id,seq);
                     PRAGMA user_version=1;",
                )?;
            }
            1 => {}
            _ => return Err(AuditError::CorruptStore),
        }
        transaction.commit()?;
        let store = Self { connection };
        store.reconcile_receipts(&root)?;
        Ok(store)
    }

    /// Recover only delivery facts already committed by the collaboration
    /// engine. This runs on the writer path; HTTP reads never mutate receipts.
    fn reconcile_receipts(&self, root: &Path) -> Result<(), AuditError> {
        let Some(reader) =
            prismlab_collaboration::read_private_database(root, "collaboration.sqlite")?
        else {
            return Ok(());
        };
        let mut pending = self.connection.prepare(
            "SELECT turn_id,session_id,attempt_id,task_id,run_id,revision,
                json_extract(manifest_json,'$.executor_instance'),input_id,input_kind
             FROM context_manifest_deliveries WHERE delivery IN ('prepared','written','uncertain') ORDER BY seq",
        )?;
        let mut rows = pending.query([])?;
        let mut recovered = Vec::new();
        while let Some(row) = rows.next()? {
            let turn_id: String = row.get(0)?;
            let input_id: String = row.get(7)?;
            let input_kind: String = row.get(8)?;
            let saved: Option<String> = reader
                .query_row("SELECT record FROM turns WHERE id=?1", [&turn_id], |row| {
                    row.get(0)
                })
                .optional()?;
            let Some(saved) = saved else {
                continue;
            };
            let turn: prismlab_collaboration::ChatTurn = decode_audit(&saved)?;
            if turn.id != turn_id
                || turn.session_id != row.get::<_, String>(1)?
                || turn.attempt_id != row.get::<_, String>(2)?
                || turn.task_id.as_deref() != Some(row.get::<_, String>(3)?.as_str())
                || turn.run_id.as_deref() != Some(row.get::<_, String>(4)?.as_str())
                || turn.revision != Some(row.get::<_, u32>(5)?)
                || turn.instance_id != row.get::<_, String>(6)?
            {
                return Err(AuditError::CorruptStore);
            }
            if input_kind == "steering" {
                #[derive(Deserialize)]
                struct SteeringRecord {
                    message_id: String,
                    view: prismlab_collaboration::CurrentInputView,
                }
                let saved: Option<String> = reader.query_row(
                    "SELECT record FROM execution_control_records WHERE kind='current_input' AND id=?1",
                    [&input_id], |row| row.get(0),
                ).optional()?;
                if let Some(saved) = saved {
                    let steering: SteeringRecord = decode_audit(&saved)?;
                    let target = &steering.view.target;
                    if steering.message_id != input_id
                        || target.turn_id != turn_id
                        || target.session_id != turn.session_id
                        || target.attempt_id != turn.attempt_id
                        || target.instance_id != turn.instance_id
                        || target.task_id != turn.task_id
                        || target.run_id != turn.run_id
                    {
                        return Err(AuditError::CorruptStore);
                    }
                    if steering.view.native_receipt
                        == Some(prismlab_collaboration::CurrentInputNativeReceipt::Accepted)
                    {
                        recovered.push((input_id, true));
                    } else if matches!(
                        turn.state,
                        prismlab_collaboration::TurnState::Completed
                            | prismlab_collaboration::TurnState::Interrupted
                            | prismlab_collaboration::TurnState::Failed
                            | prismlab_collaboration::TurnState::Abandoned
                    ) {
                        recovered.push((input_id, false));
                    }
                }
                continue;
            }
            if input_kind != "turn" || input_id != turn_id {
                return Err(AuditError::CorruptStore);
            }
            let mut accepted = matches!(
                turn.state,
                prismlab_collaboration::TurnState::Accepted
                    | prismlab_collaboration::TurnState::Running
                    | prismlab_collaboration::TurnState::Completed
            );
            if !accepted {
                for id in &turn.messages {
                    if turn.redelivered.contains(id) {
                        continue;
                    }
                    let delivered: Option<bool> = reader
                        .query_row(
                            "SELECT delivery IN ('accepted','processed')
                            AND json_extract(record,'$.turn_id')=?2
                            AND json_extract(record,'$.delivery') IN ('accepted','processed')
                         FROM messages WHERE id=?1",
                            params![id, turn_id],
                            |row| row.get::<_, Option<bool>>(0),
                        )
                        .optional()?
                        .flatten();
                    if delivered == Some(true) {
                        accepted = true;
                        break;
                    }
                }
            }
            if accepted {
                recovered.push((input_id, true));
            } else if matches!(
                turn.state,
                prismlab_collaboration::TurnState::Interrupted
                    | prismlab_collaboration::TurnState::Failed
                    | prismlab_collaboration::TurnState::Abandoned
            ) {
                recovered.push((input_id, false));
            }
        }
        reader.verify_paths()?;
        drop(rows);
        drop(pending);
        let observed_at = audit_now_ms()?;
        let transaction = self.connection.unchecked_transaction()?;
        for (input_id, accepted) in recovered {
            transaction.execute(
                "UPDATE context_manifest_deliveries SET
                    delivery=CASE WHEN ?2 THEN 'accepted' ELSE 'uncertain' END,
                    accepted_at_ms=CASE WHEN ?2 THEN ?3 ELSE NULL END,
                    receipt_source=CASE WHEN ?2 THEN 'recovered_persisted_receipt' ELSE NULL END
                 WHERE input_id=?1 AND delivery IN ('prepared','written','uncertain')",
                params![input_id, accepted, observed_at],
            )?;
        }
        // The input receipt may have committed immediately before a crash
        // prevented its separate spill-summary receipt. Repair the latter in
        // the same transaction as recovered acceptance, without replaying input.
        transaction.execute(
            "UPDATE context_compactions SET summary_delivered_turn=(
                SELECT delivery.turn_id FROM context_manifest_deliveries AS delivery,
                    json_each(delivery.compaction_ids_json) AS reference
                WHERE delivery.delivery='accepted'
                    AND delivery.session_id=context_compactions.session_id
                    AND reference.value=context_compactions.compaction_id
                ORDER BY delivery.seq LIMIT 1)
             WHERE summary_delivered_turn IS NULL AND EXISTS(
                SELECT 1 FROM context_manifest_deliveries AS delivery,
                    json_each(delivery.compaction_ids_json) AS reference
                WHERE delivery.delivery='accepted'
                    AND delivery.session_id=context_compactions.session_id
                    AND reference.value=context_compactions.compaction_id)",
            [],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// Retrying the same frozen input is idempotent; another input cannot replace it.
    pub(crate) fn stage(&self, record: &ManifestDelivery) -> Result<(), AuditError> {
        validate_delivery(record)?;
        let manifest = audit_json(&record.manifest)?;
        let gaps = audit_json(&record.source_gaps)?;
        let references = audit_json(&record.references)?;
        let compactions = audit_json(&record.compaction_ids)?;
        self.connection.execute(
            "INSERT INTO context_manifest_deliveries(run_id,task_id,revision,session_id,attempt_id,turn_id,delivery,captured_at_ms,input_bytes,manifest_json,source_gaps_json,references_json,compaction_ids_json,input_id,input_kind)
             VALUES(?1,?2,?3,?4,?5,?6,'prepared',?7,?8,?9,?10,?11,?12,?13,?14) ON CONFLICT(input_id) DO NOTHING",
            params![record.manifest.run_id, record.manifest.task_id, record.manifest.revision,
                record.session_id, record.attempt_id, record.turn_id, record.manifest.captured_at_ms,
                record.input_bytes, manifest, gaps, references, compactions, record.input_id, record.input_kind.as_str()],
        )?;
        let matches: bool = self.connection.query_row(
            "SELECT session_id=?2 AND attempt_id=?3 AND input_bytes=?4 AND manifest_json=?5
                AND source_gaps_json=?6 AND references_json=?7 AND compaction_ids_json=?8 AND turn_id=?9 AND input_kind=?10
             FROM context_manifest_deliveries WHERE input_id=?1",
            params![record.input_id, record.session_id, record.attempt_id, record.input_bytes,
                manifest, gaps, references, compactions, record.turn_id, record.input_kind.as_str()], |row| row.get(0),
        )?;
        if !matches {
            return Err(AuditError::InvalidTransition);
        }
        Ok(())
    }

    /// Accepted is terminal; a proven failed write only advances on acceptance.
    pub(crate) fn mark_delivery(
        &self,
        input_id: &str,
        status: DeliveryStatus,
    ) -> Result<(), AuditError> {
        check_audit_metadata(input_id)?;
        let at = audit_now_ms()?;
        let updated = self.connection.execute(
            "UPDATE context_manifest_deliveries SET delivery=?2,
                accepted_at_ms=CASE WHEN ?2='accepted' THEN coalesce(accepted_at_ms,?3) ELSE accepted_at_ms END,
                receipt_source=CASE WHEN ?2='accepted' THEN
                    CASE WHEN input_kind='steering' THEN 'native_steering_accepted' ELSE 'native_input_accepted' END
                    ELSE receipt_source END
             WHERE input_id=?1 AND delivery<>'accepted'
                AND ?2<>'prepared'
                AND (delivery<>'failed' OR ?2 IN ('accepted','failed'))
                AND (delivery<>'uncertain' OR ?2 IN ('accepted','failed','uncertain'))",
            params![input_id, status.as_str(), at],
        )?;
        if updated == 0
            && !self.connection.query_row(
                "SELECT EXISTS(SELECT 1 FROM context_manifest_deliveries WHERE input_id=?1)",
                [input_id],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Err(AuditError::NotFound);
        }
        Ok(())
    }

    pub(crate) fn save_compaction(&self, record: &CompactionAudit) -> Result<(), AuditError> {
        validate_compaction(record)?;
        let encoded = audit_json(record)?;
        self.connection.execute(
            "INSERT INTO context_compactions(compaction_id,session_id,attempt_id,run_id,turn_id,captured_at_ms,native_status,record_json)
             VALUES(?1,?2,?3,?4,?5,?6,'prepared',?7) ON CONFLICT(compaction_id) DO NOTHING",
            params![record.compaction_id, record.session_id, record.attempt_id, record.run_id,
                record.turn_id, record.captured_at_ms, encoded],
        )?;
        let matches: bool = self.connection.query_row(
            "SELECT record_json=?2 FROM context_compactions WHERE compaction_id=?1",
            params![record.compaction_id, encoded],
            |row| row.get(0),
        )?;
        if !matches {
            return Err(AuditError::InvalidTransition);
        }
        Ok(())
    }

    pub(crate) fn mark_compaction(
        &self,
        id: &str,
        status: CompactionStatus,
    ) -> Result<(), AuditError> {
        check_audit_metadata(id)?;
        self.connection.execute(
            "UPDATE context_compactions SET native_status=?2 WHERE compaction_id=?1
             AND native_status IN ('prepared','requested') AND ?2<>'prepared'",
            params![id, status.as_str()],
        )?;
        self.ensure_compaction(id)?;
        Ok(())
    }

    /// A resumed adapter can reattach undelivered spill summaries to ordinary input.
    pub(crate) fn pending_compactions(
        &self,
        session_id: &str,
    ) -> Result<Vec<CompactionAudit>, AuditError> {
        check_audit_metadata(session_id)?;
        let mut statement = self.connection.prepare(
            "SELECT record_json FROM context_compactions
             WHERE session_id=?1 AND summary_delivered_turn IS NULL
                AND json_array_length(record_json,'$.spills')>0 ORDER BY seq LIMIT 256",
        )?;
        let mut records = Vec::new();
        for row in statement.query_map([session_id], |row| row.get::<_, String>(0))? {
            let record: CompactionAudit = decode_audit(&row?)?;
            validate_compaction(&record)?;
            if !record.spills.is_empty() {
                records.push(record);
            }
        }
        Ok(records)
    }

    pub(crate) fn mark_compaction_summary(
        &self,
        id: &str,
        turn_id: &str,
    ) -> Result<(), AuditError> {
        check_audit_metadata(id)?;
        check_audit_metadata(turn_id)?;
        self.connection.execute(
            "UPDATE context_compactions SET summary_delivered_turn=?2
             WHERE compaction_id=?1 AND summary_delivered_turn IS NULL",
            params![id, turn_id],
        )?;
        self.ensure_compaction(id)?;
        Ok(())
    }

    fn ensure_compaction(&self, id: &str) -> Result<(), AuditError> {
        let exists = self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM context_compactions WHERE compaction_id=?1)",
            [id],
            |row| row.get::<_, bool>(0),
        )?;
        if !exists {
            return Err(AuditError::NotFound);
        }
        Ok(())
    }
}
pub(crate) const MAX_SKILL_REQUEST_BYTES: usize =
    prismlab_collaboration::MAX_SKILL_MD_BYTES * 6 + 32 * 1024;

pub(crate) fn routes() -> Router<std::sync::Arc<Projects>> {
    Router::new()
        .route(
            "/api/v1/projects/{project}/conversations/{conversation}/runs/{run}/context-manifest",
            get(read_run_manifest),
        )
        .route(
            "/api/v1/projects/{project}/conversations/{conversation}/context-manifests",
            get(list_manifests),
        )
        .route(
            "/api/v1/projects/{project}/conversations/{conversation}/context-compactions",
            get(list_compactions),
        )
        .route(
            "/api/v1/projects/{project}/skills/curated",
            get(list_curated)
                .post(register_or_revise)
                .layer(axum::extract::DefaultBodyLimit::max(
                    MAX_SKILL_REQUEST_BYTES,
                )),
        )
        .route(
            "/api/v1/projects/{project}/skills/curated/{skill_id}/archive",
            post(archive_skill),
        )
        .route(
            "/api/v1/projects/{project}/skills/curated/{skill_id}/restore",
            post(restore_skill),
        )
        .route(
            "/api/v1/projects/{project}/skills/curated/{skill_id}/revisions/{revision}",
            get(read_revision),
        )
        .route(
            "/api/v1/projects/{project}/context-manifest/validate",
            post(validate_manifest),
        )
}

fn audit_now_ms() -> Result<u64, AuditError> {
    let value = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| AuditError::Storage)?
        .as_millis();
    u64::try_from(value).map_err(|_| AuditError::Storage)
}

fn check_audit_metadata(value: &str) -> Result<(), AuditError> {
    // Reuse the manifest's credential rejection rules for all added metadata.
    let mut probe = ContextManifest::new(
        "audit",
        "audit",
        1,
        1,
        None,
        "audit",
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        false,
    )
    .map_err(|_| AuditError::CorruptStore)?;
    probe.executor_instance = value.to_owned();
    probe.validate().map_err(|_| AuditError::CorruptStore)?;
    let lower = value.to_ascii_lowercase();
    if value.chars().any(char::is_control)
        || value.contains("://")
        || prismlab_host::agent_config::ConfigBackupCapture::redact_credential_context(value)
            != value
        || [
            "sk-",
            "github_pat_",
            "ghp_",
            "gho_",
            "xoxb-",
            "xoxp-",
            "-----begin",
            "akia",
            "asia",
        ]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        return Err(AuditError::CorruptStore);
    }
    Ok(())
}

fn check_digest(value: &str) -> Result<(), AuditError> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(AuditError::CorruptStore);
    }
    Ok(())
}

fn audit_json(value: &impl Serialize) -> Result<String, AuditError> {
    let encoded = serde_json::to_string(value).map_err(|_| AuditError::CorruptStore)?;
    if encoded.len() > MAX_AUDIT_RECORD_BYTES {
        return Err(AuditError::InvalidInput);
    }
    Ok(encoded)
}

fn decode_audit<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, AuditError> {
    if text.len() > MAX_AUDIT_RECORD_BYTES {
        return Err(AuditError::CorruptStore);
    }
    serde_json::from_str(text).map_err(|_| AuditError::CorruptStore)
}

fn validate_delivery(record: &ManifestDelivery) -> Result<(), AuditError> {
    record
        .manifest
        .validate()
        .map_err(|_| AuditError::CorruptStore)?;
    validate_evidence_metadata(
        &serde_json::to_value(&record.manifest).map_err(|_| AuditError::CorruptStore)?,
    )?;
    for id in [
        &record.session_id,
        &record.attempt_id,
        &record.turn_id,
        &record.input_id,
    ] {
        check_audit_metadata(id)?;
    }
    if record.input_kind == DeliveryInputKind::Turn && record.input_id != record.turn_id {
        return Err(AuditError::CorruptStore);
    }
    if record.source_gaps.len() > 4096
        || record.references.len() > 4096
        || record.compaction_ids.len() > 256
        || record.input_bytes > (1 << 40)
        || record.manifest.captured_at_ms > i64::MAX as u64
    {
        return Err(AuditError::CorruptStore);
    }
    for gap in &record.source_gaps {
        if let Some(id) = &gap.resource_id {
            check_audit_metadata(id)?;
        }
    }
    for reference in &record.references {
        check_audit_metadata(&reference.resource_id)?;
        if let Some(version) = &reference.version {
            check_audit_metadata(version)?;
        }
        if let Some(digest) = &reference.content_sha256 {
            check_digest(digest)?;
        }
        if reference.observed_bytes > (1 << 40) {
            return Err(AuditError::CorruptStore);
        }
        if let Some(evidence) = &reference.evidence {
            if reference.kind != ResourceKind::Material
                || reference.delivery != ReferenceDelivery::Excerpt
            {
                return Err(AuditError::CorruptStore);
            }
            if evidence.material.material_id != reference.resource_id
                || reference.version.as_deref() != Some(evidence.material.version.as_str())
                || reference.content_sha256.as_deref() != Some(evidence.content_digest.as_str())
            {
                return Err(AuditError::CorruptStore);
            }
            validate_evidence_metadata(
                &serde_json::to_value(evidence).map_err(|_| AuditError::CorruptStore)?,
            )?;
        }
    }
    for id in &record.compaction_ids {
        check_audit_metadata(id)?;
    }
    audit_json(record)?;
    Ok(())
}

fn validate_evidence_metadata(value: &serde_json::Value) -> Result<(), AuditError> {
    match value {
        serde_json::Value::String(value) => check_audit_metadata(value),
        serde_json::Value::Array(items) => {
            for item in items {
                validate_evidence_metadata(item)?;
            }
            Ok(())
        }
        serde_json::Value::Object(items) => {
            for item in items.values() {
                validate_evidence_metadata(item)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn validate_compaction(record: &CompactionAudit) -> Result<(), AuditError> {
    for id in [
        &record.compaction_id,
        &record.session_id,
        &record.attempt_id,
    ] {
        check_audit_metadata(id)?;
    }
    for id in [&record.run_id, &record.turn_id, &record.item_id]
        .into_iter()
        .flatten()
    {
        check_audit_metadata(id)?;
    }
    if record.captured_at_ms == 0
        || record.captured_at_ms > i64::MAX as u64
        || record.before_bytes > (1 << 40)
        || record.after_bytes > (1 << 40)
        || record.after_bytes > record.before_bytes
        || record.spills.len() > 4096
    {
        return Err(AuditError::CorruptStore);
    }
    for spill in &record.spills {
        let id = spill.spill_id.as_bytes();
        if id.len() != 53
            || id[20] != b'-'
            || !id[..20].iter().all(u8::is_ascii_digit)
            || !id[21..].iter().all(u8::is_ascii_hexdigit)
            || spill.byte_len > (1 << 40)
        {
            return Err(AuditError::CorruptStore);
        }
        check_digest(&spill.sha256)?;
    }
    audit_json(record)?;
    Ok(())
}

fn checked_audit_root(root: &Path, workspace: &Path) -> Result<Option<PathBuf>, AuditError> {
    let metadata = match fs::symlink_metadata(root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(AuditError::Storage),
    };
    if linked(&metadata) || !metadata.is_dir() {
        return Err(AuditError::Storage);
    }
    let root = fs::canonicalize(root).map_err(|_| AuditError::Storage)?;
    let workspace = fs::canonicalize(workspace).map_err(|_| AuditError::Storage)?;
    if root.starts_with(&workspace) || workspace.starts_with(&root) {
        return Err(AuditError::Storage);
    }
    Ok(Some(root))
}

fn check_audit_file(path: &Path) -> Result<(), AuditError> {
    match fs::symlink_metadata(path) {
        Ok(metadata)
            if metadata.is_file() && !linked(&metadata) && crate::server::single_link(path) =>
        {
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(AuditError::Storage),
    }
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct AuditQuery {
    after: u64,
    limit: u32,
}

impl Default for AuditQuery {
    fn default() -> Self {
        Self {
            after: 0,
            limit: 50,
        }
    }
}

impl AuditQuery {
    fn validate(&self) -> Result<(), ApiError> {
        if !(1..=100).contains(&self.limit) || self.after > i64::MAX as u64 {
            return Err(ApiError::invalid());
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
struct ManifestDeliveryView {
    sequence: u64,
    input_id: String,
    input_kind: DeliveryInputKind,
    session_id: String,
    attempt_id: String,
    turn_id: String,
    run_id: String,
    task_id: String,
    revision: u32,
    captured_at_ms: u64,
    delivery: DeliveryStatus,
    /// Clock when Lab recorded the receipt, including recovery observations.
    accepted_at_ms: Option<u64>,
    receipt_source: Option<ReceiptSource>,
    input_bytes: u64,
    /// Only an accepted native input exposes a delivered ContextManifest.
    manifest: Option<ContextManifest>,
    source_gaps: Vec<SourceGap>,
    references: Vec<ResourceReference>,
    compaction_ids: Vec<String>,
}

#[derive(Debug, Serialize)]
struct ManifestPage {
    verification_scope: &'static str,
    deliveries: Vec<ManifestDeliveryView>,
    next_after: Option<u64>,
}

#[derive(Debug, Serialize)]
struct CompactionView {
    sequence: u64,
    native_status: CompactionStatus,
    summary_delivered_turn: Option<String>,
    /// Spill digests address the stored redacted output, not raw native output.
    representation: &'static str,
    #[serde(flatten)]
    record: CompactionAudit,
}

#[derive(Debug, Serialize)]
struct CompactionPage {
    compactions: Vec<CompactionView>,
    next_after: Option<u64>,
}

/// Registry lookup is read-only; closed conversations stay closed.
fn audit_paths(
    manager: &Projects,
    project: &str,
    conversation: &str,
) -> Result<(PathBuf, PathBuf), ApiError> {
    crate::dto::identity(project)?;
    crate::dto::identity(conversation)?;
    let registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
    let registration = registry.project(project)?;
    let identity = registry.conversation(project, conversation)?;
    if conversation == prismlab_collaboration::DEFAULT_CONVERSATION
        && crate::conversations::Flags::read(&registration)?.deleted_default
    {
        return Err(ApiError::not_found());
    }
    let root = if identity.conversation_id == prismlab_collaboration::DEFAULT_CONVERSATION {
        registration.private_state
    } else {
        // The registry created this identity; still reject path separators before joining.
        if identity.conversation_id.contains(['/', '\\']) || identity.conversation_id == ".." {
            return Err(ApiError::storage());
        }
        registration
            .private_state
            .join("conversations")
            .join(identity.conversation_id)
    };
    Ok((root, registration.workspace))
}

async fn read_run_manifest(
    State(manager): State<std::sync::Arc<Projects>>,
    path: Result<AxumPath<(String, String, String)>, PathRejection>,
    query: Result<Query<AuditQuery>, QueryRejection>,
) -> Result<Json<ManifestPage>, ApiError> {
    let AxumPath((project, conversation, run)) = path.map_err(|_| ApiError::invalid())?;
    crate::dto::identity(&run)?;
    let Query(query) = query.map_err(|_| ApiError::invalid())?;
    query.validate()?;
    let (root, workspace) = audit_paths(&manager, &project, &conversation)?;
    tokio::task::spawn_blocking(move || read_manifest_page(&root, &workspace, Some(&run), query))
        .await
        .map_err(|_| ApiError::storage())?
        .map(Json)
}

async fn list_manifests(
    State(manager): State<std::sync::Arc<Projects>>,
    path: Result<AxumPath<(String, String)>, PathRejection>,
    query: Result<Query<AuditQuery>, QueryRejection>,
) -> Result<Json<ManifestPage>, ApiError> {
    let AxumPath((project, conversation)) = path.map_err(|_| ApiError::invalid())?;
    let Query(query) = query.map_err(|_| ApiError::invalid())?;
    query.validate()?;
    let (root, workspace) = audit_paths(&manager, &project, &conversation)?;
    tokio::task::spawn_blocking(move || read_manifest_page(&root, &workspace, None, query))
        .await
        .map_err(|_| ApiError::storage())?
        .map(Json)
}

async fn list_compactions(
    State(manager): State<std::sync::Arc<Projects>>,
    path: Result<AxumPath<(String, String)>, PathRejection>,
    query: Result<Query<AuditQuery>, QueryRejection>,
) -> Result<Json<CompactionPage>, ApiError> {
    let AxumPath((project, conversation)) = path.map_err(|_| ApiError::invalid())?;
    let Query(query) = query.map_err(|_| ApiError::invalid())?;
    query.validate()?;
    let (root, workspace) = audit_paths(&manager, &project, &conversation)?;
    tokio::task::spawn_blocking(move || read_compaction_page(&root, &workspace, query))
        .await
        .map_err(|_| ApiError::storage())?
        .map(Json)
}

fn audit_reader(
    root: &Path,
    workspace: &Path,
) -> Result<Option<prismlab_collaboration::ReadOnlyPrivateDatabase>, AuditError> {
    let Some(root) = checked_audit_root(root, workspace)? else {
        return Ok(None);
    };
    let reader = prismlab_collaboration::read_private_database(&root, CONTEXT_AUDIT_DATABASE)?;
    if let Some(reader) = &reader {
        let version: u32 = reader.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != 1 {
            return Err(AuditError::CorruptStore);
        }
    }
    Ok(reader)
}

fn read_manifest_page(
    root: &Path,
    workspace: &Path,
    run: Option<&str>,
    query: AuditQuery,
) -> Result<ManifestPage, ApiError> {
    let mut page = ManifestPage {
        verification_scope: "persisted_native_delivery",
        deliveries: Vec::new(),
        next_after: None,
    };
    let mut response_bytes = 0_usize;
    let Some(reader) = audit_reader(root, workspace)? else {
        return Ok(page);
    };
    let mut statement = reader.prepare(
        "SELECT seq,session_id,attempt_id,turn_id,delivery,accepted_at_ms,input_bytes,
            manifest_json,source_gaps_json,references_json,compaction_ids_json,run_id,task_id,revision,captured_at_ms,
            receipt_source,input_id,input_kind
         FROM context_manifest_deliveries WHERE seq>?1 AND (?2 IS NULL OR run_id=?2) ORDER BY seq LIMIT ?3"
    ).map_err(|_| ApiError::storage())?;
    let mut rows = statement
        .query(params![query.after, run, query.limit + 1])
        .map_err(|_| ApiError::storage())?;
    while let Some(row) = rows.next().map_err(|_| ApiError::storage())? {
        let parsed = (|| -> Result<ManifestDeliveryView, AuditError> {
            let record = ManifestDelivery {
                input_id: row.get(16)?,
                input_kind: match row.get::<_, String>(17)?.as_str() {
                    "turn" => DeliveryInputKind::Turn,
                    "steering" => DeliveryInputKind::Steering,
                    _ => return Err(AuditError::CorruptStore),
                },
                session_id: row.get(1)?,
                attempt_id: row.get(2)?,
                turn_id: row.get(3)?,
                manifest: decode_audit(&row.get::<_, String>(7)?)?,
                input_bytes: row.get(6)?,
                source_gaps: decode_audit(&row.get::<_, String>(8)?)?,
                references: decode_audit(&row.get::<_, String>(9)?)?,
                compaction_ids: decode_audit(&row.get::<_, String>(10)?)?,
            };
            validate_delivery(&record)?;
            if record.manifest.run_id != row.get::<_, String>(11)?
                || record.manifest.task_id != row.get::<_, String>(12)?
                || record.manifest.revision != row.get::<_, u32>(13)?
                || record.manifest.captured_at_ms != row.get::<_, u64>(14)?
            {
                return Err(AuditError::CorruptStore);
            }
            let delivery = match row.get::<_, String>(4)?.as_str() {
                "prepared" => DeliveryStatus::Prepared,
                "written" => DeliveryStatus::Written,
                "accepted" => DeliveryStatus::Accepted,
                "failed" => DeliveryStatus::Failed,
                "uncertain" => DeliveryStatus::Uncertain,
                _ => return Err(AuditError::CorruptStore),
            };
            let accepted_at_ms: Option<u64> = row.get(5)?;
            let receipt_source = match row.get::<_, Option<String>>(15)?.as_deref() {
                None => None,
                Some("native_input_accepted") => Some(ReceiptSource::NativeInputAccepted),
                Some("native_steering_accepted") => Some(ReceiptSource::NativeSteeringAccepted),
                Some("recovered_persisted_receipt") => {
                    Some(ReceiptSource::RecoveredPersistedReceipt)
                }
                Some(_) => return Err(AuditError::CorruptStore),
            };
            if (delivery == DeliveryStatus::Accepted) != accepted_at_ms.is_some_and(|at| at > 0) {
                return Err(AuditError::CorruptStore);
            }
            if (delivery == DeliveryStatus::Accepted) != receipt_source.is_some() {
                return Err(AuditError::CorruptStore);
            }
            Ok(ManifestDeliveryView {
                input_id: record.input_id,
                input_kind: record.input_kind,
                sequence: row.get(0)?,
                session_id: record.session_id,
                attempt_id: record.attempt_id,
                turn_id: record.turn_id,
                run_id: record.manifest.run_id.clone(),
                task_id: record.manifest.task_id.clone(),
                revision: record.manifest.revision,
                captured_at_ms: record.manifest.captured_at_ms,
                delivery,
                accepted_at_ms,
                receipt_source,
                input_bytes: record.input_bytes,
                manifest: (delivery == DeliveryStatus::Accepted).then_some(record.manifest),
                source_gaps: record.source_gaps,
                references: record.references,
                compaction_ids: record.compaction_ids,
            })
        })()?;
        let item_bytes = serde_json::to_vec(&parsed)
            .map_err(|_| ApiError::storage())?
            .len();
        if page.deliveries.len() == query.limit as usize
            || (!page.deliveries.is_empty()
                && response_bytes.saturating_add(item_bytes) > MAX_AUDIT_RECORD_BYTES)
        {
            page.next_after = page.deliveries.last().map(|item| item.sequence);
            break;
        }
        response_bytes = response_bytes.saturating_add(item_bytes);
        page.deliveries.push(parsed);
    }
    reader.verify_paths()?;
    Ok(page)
}

fn read_compaction_page(
    root: &Path,
    workspace: &Path,
    query: AuditQuery,
) -> Result<CompactionPage, ApiError> {
    let mut page = CompactionPage {
        compactions: Vec::new(),
        next_after: None,
    };
    let mut response_bytes = 0_usize;
    let Some(reader) = audit_reader(root, workspace)? else {
        return Ok(page);
    };
    let mut statement = reader.prepare(
        "SELECT seq,native_status,summary_delivered_turn,record_json FROM context_compactions WHERE seq>?1 ORDER BY seq LIMIT ?2",
    ).map_err(|_| ApiError::storage())?;
    let mut rows = statement
        .query(params![query.after, query.limit + 1])
        .map_err(|_| ApiError::storage())?;
    while let Some(row) = rows.next().map_err(|_| ApiError::storage())? {
        let parsed = (|| -> Result<CompactionView, AuditError> {
            let record: CompactionAudit = decode_audit(&row.get::<_, String>(3)?)?;
            validate_compaction(&record)?;
            let status = match row.get::<_, String>(1)?.as_str() {
                "prepared" => CompactionStatus::Prepared,
                "output_spilled" => CompactionStatus::OutputSpilled,
                "requested" => CompactionStatus::Requested,
                "succeeded" => CompactionStatus::Succeeded,
                "failed" => CompactionStatus::Failed,
                "unsupported" => CompactionStatus::Unsupported,
                _ => return Err(AuditError::CorruptStore),
            };
            let turn: Option<String> = row.get(2)?;
            if let Some(turn) = &turn {
                check_audit_metadata(turn)?;
            }
            Ok(CompactionView {
                sequence: row.get(0)?,
                native_status: status,
                summary_delivered_turn: turn,
                representation: "redacted_tool_output",
                record,
            })
        })()?;
        let item_bytes = serde_json::to_vec(&parsed)
            .map_err(|_| ApiError::storage())?
            .len();
        if page.compactions.len() == query.limit as usize
            || (!page.compactions.is_empty()
                && response_bytes.saturating_add(item_bytes) > MAX_AUDIT_RECORD_BYTES)
        {
            page.next_after = page.compactions.last().map(|item| item.sequence);
            break;
        }
        response_bytes = response_bytes.saturating_add(item_bytes);
        page.compactions.push(parsed);
    }
    reader.verify_paths()?;
    Ok(page)
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CuratedListQuery {
    include_archived: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CuratedSkillWrite {
    skill_id: String,
    content: String,
    #[serde(default)]
    expected_revision: Option<u32>,
    actor: String,
    summary: String,
    #[serde(default)]
    spdx_license: Option<String>,
    #[serde(default)]
    origin_run_id: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ArchiveRequest {
    actor: String,
    reason: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RestoreRequest {
    actor: String,
}

#[derive(Debug, Serialize)]
struct RevisionContent {
    skill_id: String,
    revision: u32,
    sha256: String,
    content: String,
}

#[derive(Debug, Serialize)]
struct SkillDeliveryBytes {
    skill_id: String,
    delivery_mode: SkillDeliveryMode,
    injected_bytes: u64,
}

#[derive(Debug, Serialize)]
struct ManifestComponentBytes {
    materials_injected_bytes: u64,
    skills_injected_bytes: u64,
    mcp_injected_bytes: u64,
    total_injected_bytes: u64,
}

#[derive(Debug, Serialize)]
struct ManifestValidation {
    /// Only validates request structure and self-consistent byte accounting, including zero-byte on-demand Skills.
    /// It does not attest that a persisted Run actually received these inputs.
    verification_scope: &'static str,
    manifest: ContextManifest,
    digest_sha256: String,
    component_bytes: ManifestComponentBytes,
    skill_deliveries: Vec<SkillDeliveryBytes>,
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ContextManifestRequest {
    manifest_version: u32,
    run_id: String,
    task_id: String,
    revision: u32,
    captured_at_ms: u64,
    coordinator_instance: Option<String>,
    executor_instance: String,
    team_members: Vec<ManifestMemberRequest>,
    materials: Vec<ManifestMaterialRequest>,
    skills: Vec<ManifestSkillRequest>,
    mcp_servers: Vec<ManifestMcpRequest>,
    total_injected_bytes: u64,
    truncated: bool,
}

impl Default for ContextManifestRequest {
    fn default() -> Self {
        Self {
            manifest_version: prismlab_collaboration::CONTEXT_MANIFEST_VERSION,
            run_id: String::new(),
            task_id: String::new(),
            revision: 0,
            captured_at_ms: 0,
            coordinator_instance: None,
            executor_instance: String::new(),
            team_members: Vec::new(),
            materials: Vec::new(),
            skills: Vec::new(),
            mcp_servers: Vec::new(),
            total_injected_bytes: 0,
            truncated: false,
        }
    }
}

impl ContextManifestRequest {
    fn into_manifest(self) -> ContextManifest {
        ContextManifest {
            manifest_version: self.manifest_version,
            run_id: self.run_id,
            task_id: self.task_id,
            revision: self.revision,
            captured_at_ms: self.captured_at_ms,
            coordinator_instance: self.coordinator_instance,
            executor_instance: self.executor_instance,
            team_members: self
                .team_members
                .into_iter()
                .map(ManifestMemberRequest::into_member)
                .collect(),
            materials: self
                .materials
                .into_iter()
                .map(ManifestMaterialRequest::into_material)
                .collect(),
            skills: self
                .skills
                .into_iter()
                .map(ManifestSkillRequest::into_skill)
                .collect(),
            mcp_servers: self
                .mcp_servers
                .into_iter()
                .map(ManifestMcpRequest::into_server)
                .collect(),
            total_injected_bytes: self.total_injected_bytes,
            truncated: self.truncated,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ManifestMemberRequest {
    instance_id: String,
    role: String,
    display_name: Option<String>,
    model: Option<String>,
    thinking: Option<String>,
}

impl ManifestMemberRequest {
    fn into_member(self) -> ManifestMember {
        ManifestMember {
            instance_id: self.instance_id,
            role: self.role,
            display_name: self.display_name,
            model: self.model,
            thinking: self.thinking,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ManifestMaterialRequest {
    material_id: String,
    version: u64,
    display_name: String,
    content_sha256: String,
    injected_bytes: u64,
}

impl ManifestMaterialRequest {
    fn into_material(self) -> ManifestMaterial {
        ManifestMaterial {
            material_id: self.material_id,
            version: self.version,
            display_name: self.display_name,
            content_sha256: self.content_sha256,
            injected_bytes: self.injected_bytes,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ManifestSkillRequest {
    skill_id: String,
    version: Option<String>,
    delivery_mode: SkillDeliveryMode,
    reference_path: String,
    core_sha256: Option<String>,
    injected_bytes: u64,
}

impl ManifestSkillRequest {
    fn into_skill(self) -> ManifestSkill {
        ManifestSkill {
            skill_id: self.skill_id,
            version: self.version,
            delivery_mode: self.delivery_mode,
            reference_path: self.reference_path,
            core_sha256: self.core_sha256,
            injected_bytes: self.injected_bytes,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ManifestMcpRequest {
    server_id: String,
    display_name: String,
    tools: Vec<String>,
    injected_bytes: u64,
}

impl ManifestMcpRequest {
    fn into_server(self) -> ManifestMcpServer {
        ManifestMcpServer {
            server_id: self.server_id,
            display_name: self.display_name,
            tools: self.tools,
            injected_bytes: self.injected_bytes,
        }
    }
}

async fn list_curated(
    State(manager): State<std::sync::Arc<Projects>>,
    path: Result<AxumPath<String>, PathRejection>,
    query: Result<Query<CuratedListQuery>, QueryRejection>,
) -> Result<Json<Vec<CuratedSkillRecord>>, ApiError> {
    let AxumPath(project) = path.map_err(|_| ApiError::invalid())?;
    let Query(query) = query.map_err(|_| ApiError::invalid())?;
    let (state, private_state, workspace) = project_paths(&manager, &project).await?;
    state
        .prepare_evidence(move || {
            let store = private_curator_store(&private_state, &workspace)?;
            store
                .list(query.include_archived)
                .map(Json)
                .map_err(skill_curator_error)
        })
        .await
}

async fn register_or_revise(
    State(manager): State<std::sync::Arc<Projects>>,
    path: Result<AxumPath<String>, PathRejection>,
    body: Result<Json<CuratedSkillWrite>, JsonRejection>,
) -> Result<Json<CuratedSkillRecord>, ApiError> {
    let AxumPath(project) = path.map_err(|_| ApiError::invalid())?;
    let Json(body) = body.map_err(|_| ApiError::invalid())?;
    let created_at_ms = now_ms()?;
    let input = SkillRevisionInput {
        skill_id: body.skill_id,
        content: body.content,
        expected_revision: body.expected_revision,
        created_at_ms,
        actor: body.actor,
        summary: body.summary,
        spdx_license: body.spdx_license,
        origin_run_id: body.origin_run_id,
    };
    let (state, private_state, workspace) = project_paths(&manager, &project).await?;
    state
        .prepare_evidence(move || {
            private_curator_store(&private_state, &workspace)?
                .register_or_revise(input)
                .map(Json)
                .map_err(skill_curator_error)
        })
        .await
}

async fn archive_skill(
    State(manager): State<std::sync::Arc<Projects>>,
    path: Result<AxumPath<(String, String)>, PathRejection>,
    body: Result<Json<ArchiveRequest>, JsonRejection>,
) -> Result<Json<CuratedSkillRecord>, ApiError> {
    let AxumPath((project, skill_id)) = path.map_err(|_| ApiError::invalid())?;
    let Json(body) = body.map_err(|_| ApiError::invalid())?;
    let archived_at_ms = now_ms()?;
    let (state, private_state, workspace) = project_paths(&manager, &project).await?;
    state
        .prepare_evidence(move || {
            private_curator_store(&private_state, &workspace)?
                .archive(&skill_id, &body.actor, &body.reason, archived_at_ms)
                .map(Json)
                .map_err(skill_curator_error)
        })
        .await
}

async fn restore_skill(
    State(manager): State<std::sync::Arc<Projects>>,
    path: Result<AxumPath<(String, String)>, PathRejection>,
    body: Result<Json<RestoreRequest>, JsonRejection>,
) -> Result<Json<CuratedSkillRecord>, ApiError> {
    let AxumPath((project, skill_id)) = path.map_err(|_| ApiError::invalid())?;
    let Json(body) = body.map_err(|_| ApiError::invalid())?;
    let restored_at_ms = now_ms()?;
    let (state, private_state, workspace) = project_paths(&manager, &project).await?;
    state
        .prepare_evidence(move || {
            private_curator_store(&private_state, &workspace)?
                .restore(&skill_id, &body.actor, restored_at_ms)
                .map(Json)
                .map_err(skill_curator_error)
        })
        .await
}

async fn read_revision(
    State(manager): State<std::sync::Arc<Projects>>,
    path: Result<AxumPath<(String, String, u32)>, PathRejection>,
) -> Result<Json<RevisionContent>, ApiError> {
    let AxumPath((project, skill_id, revision)) = path.map_err(|_| ApiError::invalid())?;
    let (state, private_state, workspace) = project_paths(&manager, &project).await?;
    state
        .prepare_evidence(move || {
            let store = private_curator_store(&private_state, &workspace)?;
            let record = store.get(&skill_id).map_err(skill_curator_error)?;
            let metadata = record
                .revisions
                .iter()
                .find(|entry| entry.revision == revision)
                .ok_or_else(|| skill_curator_error(SkillCuratorError::RevisionNotFound))?;
            let content = store
                .read_revision_content(&skill_id, revision)
                .map_err(skill_curator_error)?;
            Ok(Json(RevisionContent {
                skill_id,
                revision,
                sha256: metadata.sha256.clone(),
                content,
            }))
        })
        .await
}

async fn validate_manifest(
    State(manager): State<std::sync::Arc<Projects>>,
    path: Result<AxumPath<String>, PathRejection>,
    body: Result<Json<ContextManifestRequest>, JsonRejection>,
) -> Result<Json<ManifestValidation>, ApiError> {
    let AxumPath(project) = path.map_err(|_| ApiError::invalid())?;
    manager.any_opened_context(&project)?;
    let Json(body) = body.map_err(|_| ApiError::invalid())?;
    let manifest = body.into_manifest();
    manifest.validate().map_err(manifest_error)?;
    let digest_sha256 = manifest.digest_sha256().map_err(manifest_error)?;

    let materials_injected_bytes = sum_bytes(
        manifest
            .materials
            .iter()
            .map(|material| material.injected_bytes),
    )
    .map_err(manifest_error)?;
    let skills_injected_bytes =
        sum_bytes(
            manifest
                .skills
                .iter()
                .map(|skill| match skill.delivery_mode {
                    SkillDeliveryMode::FullInjected => skill.injected_bytes,
                    SkillDeliveryMode::OnDemandReference => 0,
                }),
        )
        .map_err(manifest_error)?;
    let mcp_injected_bytes = sum_bytes(
        manifest
            .mcp_servers
            .iter()
            .map(|server| server.injected_bytes),
    )
    .map_err(manifest_error)?;
    let skill_deliveries = manifest
        .skills
        .iter()
        .map(|skill| SkillDeliveryBytes {
            skill_id: skill.skill_id.clone(),
            delivery_mode: skill.delivery_mode,
            injected_bytes: match skill.delivery_mode {
                SkillDeliveryMode::FullInjected => skill.injected_bytes,
                SkillDeliveryMode::OnDemandReference => 0,
            },
        })
        .collect();
    Ok(Json(ManifestValidation {
        verification_scope: "structural_request_validation_only",
        component_bytes: ManifestComponentBytes {
            materials_injected_bytes,
            skills_injected_bytes,
            mcp_injected_bytes,
            total_injected_bytes: manifest.total_injected_bytes,
        },
        manifest,
        digest_sha256,
        skill_deliveries,
    }))
}

async fn project_paths(
    manager: &Projects,
    project: &str,
) -> Result<(AppState, PathBuf, PathBuf), ApiError> {
    let state = manager.any_opened_context(project)?;
    let (private_state, workspace) = state
        .inspect(|owner| {
            Ok((
                owner.registration.private_state.clone(),
                owner.registration.workspace.clone(),
            ))
        })
        .await?;
    Ok((state, private_state, workspace))
}

fn private_curator_store(
    private_state: &Path,
    workspace: &Path,
) -> Result<SkillCuratorStore, ApiError> {
    let private_metadata = fs::symlink_metadata(private_state).map_err(|_| ApiError::storage())?;
    let workspace_metadata = fs::symlink_metadata(workspace).map_err(|_| ApiError::storage())?;
    if linked(&private_metadata)
        || !private_metadata.is_dir()
        || linked(&workspace_metadata)
        || !workspace_metadata.is_dir()
    {
        return Err(ApiError::storage());
    }
    let private_root = fs::canonicalize(private_state).map_err(|_| ApiError::storage())?;
    let workspace_root = fs::canonicalize(workspace).map_err(|_| ApiError::storage())?;
    if private_root.starts_with(&workspace_root) || workspace_root.starts_with(&private_root) {
        return Err(ApiError::storage());
    }
    let requested_root = private_root.join(SKILL_CURATOR_DIRECTORY);
    let store =
        SkillCuratorStore::new(&requested_root, &workspace_root).map_err(skill_curator_error)?;
    if !store.root().starts_with(&private_root) || store.root().starts_with(&workspace_root) {
        return Err(ApiError::storage());
    }
    Ok(store)
}

fn skill_curator_error(error: SkillCuratorError) -> ApiError {
    use SkillCuratorError as E;
    let (status, message) = match &error {
        E::InvalidSkillId | E::InvalidMetadata | E::InvalidContent | E::ContentTooLarge => (
            StatusCode::BAD_REQUEST,
            "技能标识、元数据或正文不符合要求。",
        ),
        E::QuotaExceeded { .. } => (
            StatusCode::PAYLOAD_TOO_LARGE,
            "项目托管技能已达到存储上限，请归档整理或减少保留内容后重试。",
        ),
        E::SensitiveContent => (
            StatusCode::BAD_REQUEST,
            "技能正文或元数据包含凭据或受保护路径。",
        ),
        E::RevisionConflict { .. } | E::ConcurrentUpdate => (
            StatusCode::CONFLICT,
            "技能修订已变化，请刷新后基于当前版本重试。",
        ),
        E::ArchivedSkill | E::AlreadyArchived => {
            (StatusCode::CONFLICT, "技能已归档，请先恢复后再修改。")
        }
        E::RevisionLimit | E::HistoryLimit => {
            (StatusCode::CONFLICT, "技能修订历史已达到保存上限。")
        }
        E::NotFound | E::RevisionNotFound => (StatusCode::NOT_FOUND, "未找到指定的技能或修订。"),
        E::IntegrityMismatch | E::CorruptRecord => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "技能修订完整性校验失败，保存内容或审计记录已损坏。",
        ),
        E::InvalidRoot
        | E::InvalidWorkspace
        | E::WorkspaceOverlap
        | E::NativeRuntimeOverlap
        | E::SensitivePath
        | E::PathBoundaryViolation
        | E::Serialization
        | E::AlreadyExists
        | E::LockPoisoned
        | E::Io(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "无法安全读取或保存技能审计记录，请检查 Lab 私有状态。",
        ),
    };
    ApiError {
        status,
        code: error.code(),
        message,
    }
}

fn manifest_error(error: ManifestError) -> ApiError {
    use ManifestError as E;
    let message = match error {
        E::UnsupportedVersion => "上下文清单版本不受支持。",
        E::MissingRunIdentity => "上下文清单缺少有效的 Run 标识或修订信息。",
        E::InvalidMetadata => "上下文清单中的标识、路径或元数据不符合要求。",
        E::SensitiveValue => "上下文清单包含凭据或敏感内容。",
        E::CollectionTooLarge => "上下文清单条目数量超出限制。",
        E::InvalidSha256 => "上下文清单中的 SHA-256 格式无效。",
        E::InvalidInjectedByteCount => "上下文清单注入字节数无效。",
        E::InjectedByteTotalOverflow => "上下文清单注入字节数溢出。",
        E::InjectedBytesTooLarge => "上下文清单注入内容超出限制。",
        E::InjectedByteTotalMismatch => "上下文清单总注入字节数与分项统计不一致。",
        E::MissingSkillDigest => "完整注入的技能缺少正文 SHA-256。",
        E::InvalidSkillDelivery => "技能交付方式与注入字节记录不一致。",
        E::InvalidRoutingDecision => "上下文清单包含无效的路由决策。",
        E::Serialization => "无法规范化上下文清单。",
    };
    ApiError {
        status: StatusCode::BAD_REQUEST,
        code: error.code(),
        message,
    }
}

fn sum_bytes(mut bytes: impl Iterator<Item = u64>) -> Result<u64, ManifestError> {
    bytes
        .try_fold(0_u64, |total, bytes| total.checked_add(bytes))
        .ok_or(ManifestError::InjectedByteTotalOverflow)
}

fn now_ms() -> Result<u64, ApiError> {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ApiError::storage())?
        .as_millis();
    u64::try_from(millis).map_err(|_| ApiError::storage())
}

fn linked(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x0000_0400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    use axum::http::StatusCode;
    use http_body_util::{BodyExt, Full};
    use hyper::{Request, body::Bytes, client::conn::http1};
    use hyper_util::rt::TokioIo;
    use prismlab_collaboration::{
        ContextManifest, ManifestMaterial, ManifestMcpServer, ManifestMember, ManifestSkill,
        SkillCuratorError, SkillCuratorQuota, SkillDeliveryMode,
    };
    use prismlab_domain::ProjectId;
    use serde_json::{Value, json};
    use tokio::{net::TcpStream, sync::oneshot, task::JoinHandle};

    use crate::{Config, server::LocalServer};

    const PROJECT: &str = "context-audit-project";
    static NEXT_FIXTURE: AtomicU64 = AtomicU64::new(1);

    struct HttpFixture {
        root: PathBuf,
        address: std::net::SocketAddr,
        token: String,
        shutdown: Option<oneshot::Sender<()>>,
        task: Option<JoinHandle<Result<(), crate::StartupError>>>,
    }

    impl HttpFixture {
        async fn new() -> Self {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock is available")
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "prismlab-context-audit-{}-{now}-{}",
                std::process::id(),
                NEXT_FIXTURE.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&root).expect("create test fixture root");
            for directory in ["workspace", "private", "web"] {
                fs::create_dir(root.join(directory)).expect("create fixture directory");
            }
            fs::write(root.join("web/index.html"), "<!doctype html><html></html>")
                .expect("write web entry point");
            let server = LocalServer::bind(Config {
                workspace: root.join("workspace"),
                private_state: root.join("private"),
                project: ProjectId::new(PROJECT).expect("project identifier"),
                web_dir: root.join("web"),
                port: 0,
                ready_file: None,
                parent_stdin: false,
                agent_config_root: None,
            })
            .await
            .expect("start authenticated local server");
            let address = server.address();
            let token = server
                .launch_url()
                .split_once("#token=")
                .expect("launch URL token fragment")
                .1
                .to_owned();
            let (shutdown, stopped) = oneshot::channel();
            let task = tokio::spawn(async move {
                server
                    .run_until(async move {
                        let _ = stopped.await;
                    })
                    .await
            });
            Self {
                root,
                address,
                token,
                shutdown: Some(shutdown),
                task: Some(task),
            }
        }

        fn private_state(&self) -> PathBuf {
            self.root.join("private")
        }

        async fn request(
            &self,
            method: &str,
            path: &str,
            body: Option<Value>,
        ) -> (StatusCode, Value) {
            let body = body.map(|value| value.to_string()).unwrap_or_default();
            self.send_request(method, path, body, true).await
        }

        async fn send_request(
            &self,
            method: &str,
            path: &str,
            body: String,
            authorized: bool,
        ) -> (StatusCode, Value) {
            let stream = TcpStream::connect(self.address)
                .await
                .expect("connect to local HTTP server");
            let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
                .await
                .expect("HTTP handshake");
            tokio::spawn(async move {
                let _ = connection.await;
            });
            let mut builder = Request::builder()
                .method(method)
                .uri(format!("http://{}{path}", self.address))
                .header("host", self.address.to_string());
            if authorized {
                builder = builder.header("authorization", format!("Bearer {}", self.token));
            }
            if !body.is_empty() {
                builder = builder.header("content-type", "application/json");
            }
            let response = sender
                .send_request(
                    builder
                        .body(Full::new(Bytes::from(body)))
                        .expect("build HTTP request"),
                )
                .await
                .expect("HTTP response");
            let status = response.status();
            let body = response
                .into_body()
                .collect()
                .await
                .expect("read HTTP response body")
                .to_bytes();
            (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
        }

        async fn unauthenticated_get(&self, path: &str) -> StatusCode {
            self.send_request("GET", path, String::new(), false).await.0
        }

        async fn close(mut self) {
            if let Some(shutdown) = self.shutdown.take() {
                let _ = shutdown.send(());
            }
            if let Some(task) = self.task.take() {
                task.await
                    .expect("local server task")
                    .expect("server shutdown");
            }
            fs::remove_dir_all(&self.root).expect("remove stopped server fixture");
        }
    }

    impl Drop for HttpFixture {
        fn drop(&mut self) {
            if let Some(shutdown) = self.shutdown.take() {
                let _ = shutdown.send(());
            }
        }
    }

    fn skill_write(skill_id: &str, content: &str, expected_revision: Value) -> Value {
        json!({
            "skill_id": skill_id,
            "content": content,
            "expected_revision": expected_revision,
            "actor": "researcher",
            "summary": "更新研究技能",
            "spdx_license": null,
            "origin_run_id": null
        })
    }

    #[tokio::test]
    async fn curated_skill_routes_register_revise_archive_read_and_restore() {
        let fixture = HttpFixture::new().await;
        let root = format!("/api/v1/projects/{PROJECT}/skills/curated");
        let create = skill_write("literature-review", "# Review\nFirst body.\n", Value::Null);
        let (status, created) = fixture.request("POST", &root, Some(create)).await;
        assert_eq!(status, StatusCode::OK, "{created}");
        assert_eq!(created["current_revision"], 1);
        assert_eq!(created["revisions"][0]["revision"], 1);

        let revise = skill_write("literature-review", "# Review\nRevised body.\n", json!(1));
        let (status, revised) = fixture.request("POST", &root, Some(revise)).await;
        assert_eq!(status, StatusCode::OK, "{revised}");
        assert_eq!(revised["current_revision"], 2);

        let conflict = skill_write("literature-review", "# Review\nStale body.\n", json!(1));
        let (status, conflict) = fixture.request("POST", &root, Some(conflict)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
        assert_eq!(conflict["error"]["code"], "skill_curator_revision_conflict");

        let skill_path = format!("{root}/literature-review");
        let (status, archived) = fixture
            .request(
                "POST",
                &format!("{skill_path}/archive"),
                Some(json!({"actor":"researcher","reason":"当前方法已替换"})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{archived}");
        assert_eq!(archived["status"]["status"], "archived");

        let (status, visible) = fixture.request("GET", &root, None).await;
        assert_eq!(status, StatusCode::OK, "{visible}");
        assert_eq!(visible, json!([]));
        let (status, with_archived) = fixture
            .request("GET", &format!("{root}?include_archived=true"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{with_archived}");
        assert_eq!(with_archived.as_array().map(Vec::len), Some(1));
        assert_eq!(with_archived[0]["status"]["status"], "archived");

        let first_revision_sha = archived["revisions"][0]["sha256"]
            .as_str()
            .expect("revision digest")
            .to_owned();
        let (status, revision) = fixture
            .request("GET", &format!("{skill_path}/revisions/1"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{revision}");
        assert_eq!(revision["content"], "# Review\nFirst body.\n");
        assert_eq!(revision["sha256"], first_revision_sha);

        let (status, restored) = fixture
            .request(
                "POST",
                &format!("{skill_path}/restore"),
                Some(json!({"actor":"researcher"})),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{restored}");
        assert_eq!(restored["status"]["status"], "active");
        assert_eq!(restored["revisions"].as_array().map(Vec::len), Some(2));
        assert_eq!(restored["status_history"].as_array().map(Vec::len), Some(4));

        let curator_root = fixture.private_state().join(super::SKILL_CURATOR_DIRECTORY);
        assert!(curator_root.is_dir());
        assert!(!curator_root.starts_with(fixture.root.join("workspace")));
        assert!(curator_root.starts_with(fixture.private_state()));
        fixture.close().await;
    }

    #[tokio::test]
    async fn curated_skill_routes_require_project_authentication() {
        let fixture = HttpFixture::new().await;
        let root = format!("/api/v1/projects/{PROJECT}/skills/curated");
        assert_eq!(
            fixture.unauthenticated_get(&root).await,
            StatusCode::UNAUTHORIZED
        );
        fixture.close().await;
    }

    #[tokio::test]
    async fn curated_skill_routes_reject_traversal_invalid_ids_and_unknown_fields() {
        let fixture = HttpFixture::new().await;
        let root = format!("/api/v1/projects/{PROJECT}/skills/curated");

        let (status, invalid_id) = fixture
            .request(
                "POST",
                &root,
                Some(skill_write("../outside", "# Invalid\n", Value::Null)),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid_id}");
        assert_eq!(
            invalid_id["error"]["code"],
            "skill_curator_skill_id_invalid"
        );

        let (status, traversal) = fixture
            .request("GET", &format!("{root}/%2E%2E/revisions/1"), None)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{traversal}");

        let mut unknown = skill_write("valid-skill", "# Valid\n", Value::Null);
        unknown["unexpected"] = json!(true);
        let (status, unknown) = fixture.request("POST", &root, Some(unknown)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{unknown}");

        let (status, invalid_query) = fixture
            .request("GET", &format!("{root}?unexpected=true"), None)
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid_query}");

        let oversized = skill_write(
            "oversized-skill",
            &"x".repeat(prismlab_collaboration::MAX_SKILL_MD_BYTES + 1),
            Value::Null,
        );
        let (status, oversized) = fixture.request("POST", &root, Some(oversized)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{oversized}");
        assert_eq!(
            oversized["error"]["code"], "skill_curator_content_too_large",
            "{oversized}"
        );
        fixture.close().await;
    }

    fn sample_manifest() -> ContextManifest {
        let full_skill = ManifestSkill::full_injected(
            "full-skill",
            Some("1".to_owned()),
            "skills/full-skill/SKILL.md",
            "# Complete skill text\n",
        )
        .expect("full skill record");
        ContextManifest::new(
            "run-context-audit",
            "task-context-audit",
            2,
            1_795_478_400_000,
            Some("coordinator".to_owned()),
            "executor",
            vec![ManifestMember {
                instance_id: "executor".to_owned(),
                role: "researcher".to_owned(),
                display_name: Some("Researcher".to_owned()),
                model: None,
                thinking: None,
            }],
            vec![ManifestMaterial {
                material_id: "paper".to_owned(),
                version: 1,
                display_name: "paper.pdf".to_owned(),
                content_sha256: "a".repeat(64),
                injected_bytes: 100,
            }],
            vec![
                full_skill,
                ManifestSkill::on_demand_reference(
                    "reference-skill",
                    Some("1".to_owned()),
                    "skills/reference-skill/SKILL.md",
                ),
            ],
            vec![ManifestMcpServer {
                server_id: "local-tools".to_owned(),
                display_name: "Local tools".to_owned(),
                tools: vec!["search".to_owned()],
                injected_bytes: 32,
            }],
            false,
        )
        .expect("valid manifest")
    }

    #[test]
    fn byte_accounting_checks_overflow_and_manifest_digest_is_stable() {
        assert_eq!(
            super::sum_bytes([u64::MAX, 1].into_iter()),
            Err(prismlab_collaboration::ManifestError::InjectedByteTotalOverflow)
        );

        let manifest = sample_manifest();
        assert_eq!(
            manifest.digest_sha256().expect("first digest"),
            manifest.digest_sha256().expect("second digest")
        );
    }

    #[test]
    fn curator_quota_errors_map_to_payload_too_large() {
        let error = super::skill_curator_error(SkillCuratorError::QuotaExceeded {
            quota: SkillCuratorQuota::TotalBytes,
            limit: 100,
            attempted: 101,
        });
        assert_eq!(error.status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(error.code, "skill_curator_quota_exceeded");
        assert!(error.message.contains("存储上限"));
    }

    #[tokio::test]
    async fn manifest_validation_reports_deterministic_digest_and_mode_aware_bytes() {
        let fixture = HttpFixture::new().await;
        let manifest = sample_manifest();
        let expected_digest = manifest.digest_sha256().expect("stable digest");
        let expected_full_bytes = manifest.skills[0].injected_bytes;
        assert_eq!(
            manifest.skills[1].delivery_mode,
            SkillDeliveryMode::OnDemandReference
        );
        assert_eq!(manifest.skills[1].injected_bytes, 0);

        let body = serde_json::to_value(&manifest).expect("serialize request manifest");
        let path = format!("/api/v1/projects/{PROJECT}/context-manifest/validate");
        let (status, validated) = fixture.request("POST", &path, Some(body.clone())).await;
        assert_eq!(status, StatusCode::OK, "{validated}");
        assert_eq!(
            validated["verification_scope"],
            "structural_request_validation_only"
        );
        assert_eq!(validated["digest_sha256"], expected_digest);
        assert_eq!(
            validated["component_bytes"]["materials_injected_bytes"],
            100
        );
        assert_eq!(
            validated["component_bytes"]["skills_injected_bytes"],
            expected_full_bytes
        );
        assert_eq!(validated["component_bytes"]["mcp_injected_bytes"], 32);
        assert_eq!(
            validated["component_bytes"]["total_injected_bytes"],
            100 + expected_full_bytes + 32
        );
        assert_eq!(
            validated["skill_deliveries"][0]["delivery_mode"],
            "full_injected"
        );
        assert_eq!(
            validated["skill_deliveries"][0]["injected_bytes"],
            expected_full_bytes
        );
        assert_eq!(
            validated["skill_deliveries"][1]["delivery_mode"],
            "on_demand_reference"
        );
        assert_eq!(validated["skill_deliveries"][1]["injected_bytes"], 0);

        let (status, repeated) = fixture.request("POST", &path, Some(body.clone())).await;
        assert_eq!(status, StatusCode::OK, "{repeated}");
        assert_eq!(repeated["digest_sha256"], expected_digest);

        let mut unknown = body.clone();
        unknown["unexpected"] = json!("field");
        let (status, unknown) = fixture.request("POST", &path, Some(unknown)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{unknown}");

        let mut nested_unknown = body.clone();
        nested_unknown["skills"][0]["unexpected"] = json!("field");
        let (status, nested_unknown) = fixture.request("POST", &path, Some(nested_unknown)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{nested_unknown}");

        let mut invalid_total = body;
        invalid_total["total_injected_bytes"] = json!(0);
        let (status, invalid) = fixture.request("POST", &path, Some(invalid_total)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
        assert_eq!(
            invalid["error"]["code"],
            "context_manifest_byte_total_mismatch"
        );
        fixture.close().await;
    }
}
