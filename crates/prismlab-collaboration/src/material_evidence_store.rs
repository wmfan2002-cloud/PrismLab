//! Prepared evidence and the tool result are one SQLite transaction. These
//! records establish preparation, not transport delivery or model adoption.
use prismlab_application::{ContentDigest, MaterialEvidenceOwner, MaterialEvidenceRef};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    CollaborationError as E, ConversationStore, MessageAuthor,
    store::{decode, encode},
    valid_id,
};

pub(crate) const MIGRATE_V11: &str = "CREATE TABLE material_evidence(seq INTEGER PRIMARY KEY AUTOINCREMENT,call_id TEXT UNIQUE NOT NULL REFERENCES tool_calls(id),task TEXT,run TEXT,attempt TEXT NOT NULL,record TEXT NOT NULL); CREATE INDEX material_evidence_attempt ON material_evidence(attempt,seq); CREATE INDEX material_evidence_run ON material_evidence(task,run,seq); PRAGMA user_version=11;";
pub(crate) const V11_COLUMNS: &str =
    "SELECT seq,call_id,task,run,attempt,record FROM material_evidence LIMIT 0";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidencePreparationStatus {
    ResultPrepared,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceTransportStatus {
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialEvidenceFact {
    pub evidence_id: String,
    pub owner: MaterialEvidenceOwner,
    pub session_id: String,
    pub attempt_id: String,
    pub turn_id: String,
    pub instance_id: String,
    pub role: MessageAuthor,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub revision: Option<u32>,
    pub reference: MaterialEvidenceRef,
    pub request_digest: ContentDigest,
    pub result_digest: ContentDigest,
    pub prepared_at_ms: String,
    pub status: EvidencePreparationStatus,
    pub transport: EvidenceTransportStatus,
}

#[derive(Debug, Clone, Serialize)]
pub struct MaterialEvidenceEntry {
    pub sequence: String,
    #[serde(flatten)]
    pub fact: MaterialEvidenceFact,
}
#[derive(Debug, Clone, Serialize)]
pub struct MaterialEvidencePage {
    pub items: Vec<MaterialEvidenceEntry>,
    pub next_after: Option<String>,
}
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialEvidenceQuery {
    pub after: Option<String>,
    pub limit: Option<u16>,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub attempt_id: Option<String>,
    pub material_id: Option<String>,
    pub version: Option<String>,
}

impl ConversationStore {
    pub(crate) fn finish_evidence_tool(
        &mut self,
        id: &str,
        request: &Value,
        fact: &MaterialEvidenceFact,
        payload: &Value,
    ) -> Result<Value, E> {
        valid_id(id)?;
        if fact.evidence_id != id || fact.reference.owner != fact.owner {
            return Err(E::InvalidInput);
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (stored_request, result): (String, Option<String>) = tx
            .query_row(
                "SELECT request,result FROM tool_calls WHERE id=?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
            .ok_or(E::NotFound)?;
        if stored_request != encode(request)? {
            return Err(E::IdempotencyConflict);
        }
        if let Some(result) = result {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM material_evidence WHERE call_id=?1)",
                [id],
                |r| r.get(0),
            )?;
            if !exists {
                return Err(E::CorruptStore);
            }
            return decode(&result);
        }
        tx.execute(
            "INSERT INTO material_evidence(call_id,task,run,attempt,record) VALUES(?1,?2,?3,?4,?5)",
            params![
                id,
                fact.task_id,
                fact.run_id,
                fact.attempt_id,
                encode(fact)?
            ],
        )?;
        if tx.execute(
            "UPDATE tool_calls SET result=?2 WHERE id=?1 AND result IS NULL",
            params![id, encode(payload)?],
        )? != 1
        {
            return Err(E::CorruptStore);
        }
        crate::activity_store::next_value(&tx, "rev")?;
        tx.commit()?;
        Ok(payload.clone())
    }

    /// Exact conversation history, bounded independently from task pagination.
    pub fn material_evidence(
        &self,
        query: MaterialEvidenceQuery,
    ) -> Result<MaterialEvidencePage, E> {
        let limit = query.limit.unwrap_or(50);
        if !(1..=100).contains(&limit) {
            return Err(E::InvalidInput);
        }
        for id in [
            &query.task_id,
            &query.run_id,
            &query.attempt_id,
            &query.material_id,
        ]
        .into_iter()
        .flatten()
        {
            valid_id(id)?;
        }
        if let Some(version) = &query.version {
            let material_id = query.material_id.as_ref().ok_or(E::InvalidInput)?;
            prismlab_application::validate_material_refs(&[prismlab_application::MaterialRef {
                material_id: material_id.clone(),
                version: version.clone(),
            }])
            .map_err(crate::app_error)?;
        }
        let after = query
            .after
            .as_deref()
            .map(|value| {
                value
                    .parse::<i64>()
                    .ok()
                    .filter(|n| *n >= 0 && n.to_string() == value)
                    .ok_or(E::InvalidInput)
            })
            .transpose()?
            .unwrap_or(0);
        let mut statement = self.connection.prepare("SELECT seq,record FROM material_evidence WHERE seq>?1 AND (?2 IS NULL OR task=?2) AND (?3 IS NULL OR run=?3) AND (?4 IS NULL OR attempt=?4) AND (?5 IS NULL OR json_extract(record,'$.reference.material.material_id')=?5) AND (?6 IS NULL OR json_extract(record,'$.reference.material.version')=?6) ORDER BY seq LIMIT ?7")?;
        let records = statement
            .query_map(
                params![
                    after,
                    query.task_id,
                    query.run_id,
                    query.attempt_id,
                    query.material_id,
                    query.version,
                    i64::from(limit) + 1
                ],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let more = records.len() > usize::from(limit);
        let items = records
            .into_iter()
            .take(usize::from(limit))
            .map(|(sequence, record)| {
                Ok(MaterialEvidenceEntry {
                    sequence: sequence.to_string(),
                    fact: decode(&record)?,
                })
            })
            .collect::<Result<Vec<_>, E>>()?;
        let next_after = more.then(|| {
            items
                .last()
                .expect("nonempty bounded page")
                .sequence
                .clone()
        });
        Ok(MaterialEvidencePage { items, next_after })
    }
}

#[cfg(test)]
#[path = "tests/material_evidence_store.rs"]
mod tests;
