//! Per-attempt channel and model observations (CONFIG DESIGN §6.2).
//!
//! A display projection stored beside the conversation, like turn usage: the
//! application session record stays the only authority on identity, attempts
//! and resume. One row per native attempt; the launch facts are written once
//! before the process starts and the native confirmation is added once.
//! Nothing here is rewritten when a channel changes later.

use rusqlite::{OptionalExtension, TransactionBehavior, params};

use crate::{
    AttemptObservation, CollaborationError as E, bounded_text,
    store::{ConversationStore, decode, encode},
    valid_id,
};

/// v7 adds this table; the store refuses a v7 database without it.
pub(crate) const MIGRATE_V7: &str = "CREATE TABLE attempt_observations(seq INTEGER PRIMARY KEY AUTOINCREMENT,attempt TEXT UNIQUE NOT NULL,session TEXT NOT NULL,record TEXT NOT NULL); CREATE INDEX attempt_observation_session ON attempt_observations(session,seq);";
pub(crate) const V7_COLUMNS: &str = "SELECT seq,attempt,session,record FROM attempt_observations INDEXED BY attempt_observation_session LIMIT 0";

/// Upper bound of one session's listed attempts.
const SESSION_LIMIT: u32 = 256;

impl ConversationStore {
    pub(crate) fn record_header_capture(
        &mut self,
        attempt: &str,
        capture: prismlab_host::NativeHeaderObservation,
    ) -> Result<(), E> {
        valid_id(attempt)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(record) = tx
            .query_row(
                "SELECT record FROM attempt_observations WHERE attempt=?1",
                [attempt],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        else {
            return Ok(());
        };
        let mut observation: AttemptObservation = decode(&record)?;
        if observation.attempt_id != attempt {
            return Err(E::CorruptStore);
        }
        if let Some(previous) = &observation.header_capture {
            if previous == &capture {
                return Ok(());
            }
            if previous.initial_gaps != capture.initial_gaps
                || previous.project_layers != capture.project_layers
            {
                return Err(E::IdempotencyConflict);
            }
        }
        observation.header_capture = Some(capture);
        tx.execute(
            "UPDATE attempt_observations SET record=?2 WHERE attempt=?1",
            params![attempt, encode(&observation)?],
        )?;
        crate::activity_store::next_value(&tx, "rev")?;
        tx.commit()?;
        Ok(())
    }
    /// Records the launch facts of a new attempt before its process starts.
    /// Replaying the same launch is a no-op; other facts for an attempt that
    /// already has a record are refused instead of overwriting history.
    pub fn record_attempt(&mut self, observation: &AttemptObservation) -> Result<(), E> {
        valid_id(&observation.attempt_id)?;
        valid_id(&observation.session_id)?;
        valid_id(&observation.instance_id)?;
        let mut observation = observation.clone();
        observation.launch = observation.launch.bounded();
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = transaction
            .query_row(
                "SELECT record FROM attempt_observations WHERE attempt=?1",
                [&observation.attempt_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        {
            let existing: AttemptObservation = decode(&existing)?;
            return if existing.session_id == observation.session_id
                && existing.instance_id == observation.instance_id
                && existing.resumed == observation.resumed
                && existing.launch == observation.launch
            {
                Ok(())
            } else {
                Err(E::IdempotencyConflict)
            };
        }
        transaction.execute(
            "INSERT INTO attempt_observations(attempt,session,record) VALUES(?1,?2,?3)",
            params![
                observation.attempt_id,
                observation.session_id,
                encode(&observation)?
            ],
        )?;
        crate::activity_store::next_value(&transaction, "rev")?;
        transaction.commit()?;
        Ok(())
    }

    /// Adds what the native handshake reported, once: a later confirmation
    /// of the same attempt keeps the first. An attempt without a launch
    /// record (written before v7) stays without one.
    pub fn confirm_attempt(
        &mut self,
        attempt: &str,
        model: Option<&str>,
        provider: Option<&str>,
        at_ms: Option<u64>,
    ) -> Result<(), E> {
        self.confirm_attempt_with_effort(attempt, model, provider, None, at_ms)
    }

    pub fn confirm_attempt_with_effort(
        &mut self,
        attempt: &str,
        model: Option<&str>,
        provider: Option<&str>,
        effort: Option<&str>,
        at_ms: Option<u64>,
    ) -> Result<(), E> {
        valid_id(attempt)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(record) = transaction
            .query_row(
                "SELECT record FROM attempt_observations WHERE attempt=?1",
                [attempt],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        else {
            return Ok(());
        };
        let mut observation: AttemptObservation = decode(&record)?;
        if observation.confirmed || observation.attempt_id != attempt {
            return Ok(());
        }
        observation.confirmed = true;
        observation.observed_model = bounded_text(model);
        observation.observed_provider = bounded_text(provider);
        observation.observed_effort = bounded_text(effort);
        observation.confirmed_at_ms = at_ms;
        transaction.execute(
            "UPDATE attempt_observations SET record=?2 WHERE attempt=?1",
            params![attempt, encode(&observation)?],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// The observation of one attempt; `None` for attempts launched before
    /// observations were recorded (they read as unknown, never guessed).
    pub fn attempt_observation(&self, attempt: &str) -> Result<Option<AttemptObservation>, E> {
        valid_id(attempt)?;
        self.connection
            .query_row(
                "SELECT record FROM attempt_observations WHERE attempt=?1",
                [attempt],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .map(|record| decode(&record))
            .transpose()
    }

    /// A session's observed attempts in launch order, at most 256.
    pub fn attempt_observations(&self, session: &str) -> Result<Vec<AttemptObservation>, E> {
        valid_id(session)?;
        let mut statement = self.connection.prepare(
            "SELECT record FROM attempt_observations WHERE session=?1 ORDER BY seq LIMIT ?2",
        )?;
        let records = statement
            .query_map(params![session, SESSION_LIMIT], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        records.iter().map(|record| decode(record)).collect()
    }
}

#[cfg(test)]
#[path = "tests/observation_store.rs"]
mod tests;
