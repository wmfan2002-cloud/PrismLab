//! Persistent explicit controls share one versioned private journal.
use crate::{
    CollaborationError as E, ConversationStore, fresh_id,
    store::{decode, encode},
    valid_id,
};
use rusqlite::{OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

pub(crate) const MIGRATE_V15: &str = "CREATE TABLE execution_control_records(kind TEXT NOT NULL,id TEXT NOT NULL,record TEXT NOT NULL,PRIMARY KEY(kind,id)); PRAGMA user_version=15;";
pub(crate) const V15_COLUMNS: [&str; 1] =
    ["SELECT kind,id,record FROM execution_control_records LIMIT 0"];

impl ConversationStore {
    /// Reserve the mirror's identity before native input can be attempted.
    /// Legacy short IDs keep their history; IDs whose suffix would exceed the
    /// message bound use one separately allocated, durable identity instead.
    pub(crate) fn worker_mirror_id(
        &mut self,
        original_message: &str,
        preserve_legacy: bool,
    ) -> Result<String, E> {
        valid_id(original_message)?;
        if let Some(saved) = self.control_record::<String>("worker_mirror", original_message)? {
            valid_id(&saved).map_err(|_| E::CorruptStore)?;
            return Ok(saved);
        }
        let legacy = format!("{original_message}-coordinator");
        let mirror = if preserve_legacy && valid_id(&legacy).is_ok() {
            legacy
        } else {
            fresh_id("worker-mirror-")?
        };
        self.save_control_record("worker_mirror", original_message, &mirror)?;
        Ok(mirror)
    }

    pub(crate) fn control_record<T: DeserializeOwned>(
        &self,
        kind: &str,
        id: &str,
    ) -> Result<Option<T>, E> {
        self.connection
            .query_row(
                "SELECT record FROM execution_control_records WHERE kind=?1 AND id=?2",
                params![kind, id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .map(|record| decode(&record))
            .transpose()
    }
    pub(crate) fn save_control_record(
        &mut self,
        kind: &str,
        id: &str,
        record: &impl Serialize,
    ) -> Result<(), E> {
        self.connection.execute("INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3) ON CONFLICT(kind,id) DO UPDATE SET record=excluded.record",params![kind,id,encode(record)?])?;
        Ok(())
    }
}
