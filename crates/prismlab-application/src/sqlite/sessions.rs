use rusqlite::{Connection, OptionalExtension, params};

use super::{Database, StoreTransaction, decode, encode, load_message};
use crate::{
    ApplicationError, DeliveryState, MessageKind, OutboxPage, OutboxRetirement, Principal,
    RetireReason, SessionAttemptState, SessionAuditRecord, SessionCommand, SessionCommandRequest,
    SessionPage, SessionRecord, SessionRunBinding, session,
};

impl Database {
    pub(crate) fn run_started(&self, task: &str, run: &str) -> Result<bool, ApplicationError> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_run_bindings WHERE task_id=?1 AND run_id=?2)",
            params![task, run],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn outbox_retirement(
        &self,
        id: u64,
    ) -> Result<Option<OutboxRetirement>, ApplicationError> {
        let row = self
            .connection
            .query_row(
                "SELECT retired,retired_at FROM outbox WHERE id=?1",
                [id],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<u64>>(1)?,
                    ))
                },
            )
            .optional()?
            .ok_or(ApplicationError::NotFound)?;
        match row {
            (None, None) => Ok(None),
            (Some(reason), Some(at_ms)) => Ok(Some(OutboxRetirement {
                reason: RetireReason::parse(&reason)?,
                at_ms,
            })),
            _ => Err(ApplicationError::CorruptStore),
        }
    }

    pub(crate) fn queued_page(
        &self,
        kind: MessageKind,
        task: Option<&str>,
        after: Option<u64>,
        limit: u16,
    ) -> Result<OutboxPage, ApplicationError> {
        let tx = self.connection.unchecked_transaction()?;
        let (sql, values) = if let Some(task) = task {
            (
                "SELECT id FROM outbox WHERE state='queued' AND retired IS NULL AND kind=?1 AND task_id=?2 AND id>?3 ORDER BY id LIMIT ?4",
                (
                    kind.as_str(),
                    task,
                    after.unwrap_or(0),
                    u32::from(limit) + 1,
                ),
            )
        } else {
            (
                "SELECT id FROM outbox WHERE state='queued' AND retired IS NULL AND kind=?1 AND id>?3 ORDER BY id LIMIT ?4",
                (kind.as_str(), "", after.unwrap_or(0), u32::from(limit) + 1),
            )
        };
        let mut query = tx.prepare(sql)?;
        let ids = query
            .query_map(params![values.0, values.1, values.2, values.3], |row| {
                row.get::<_, u64>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let more = ids.len() > usize::from(limit);
        let items = ids
            .into_iter()
            .take(usize::from(limit))
            .map(|id| load_message(&tx, id))
            .collect::<Result<Vec<_>, _>>()?;
        let next_after = more.then(|| items.last().map(|record| record.id)).flatten();
        drop(query);
        tx.commit()?;
        Ok(OutboxPage { items, next_after })
    }
    pub(crate) fn session(&self, id: &str) -> Result<SessionRecord, ApplicationError> {
        find_session(&self.connection, &self.project, id)?.ok_or(ApplicationError::NotFound)
    }

    pub(crate) fn session_close_record(
        &self,
        command: &str,
        session_id: &str,
        attempt_id: &str,
    ) -> Result<Option<SessionRecord>, ApplicationError> {
        let Some((request, result)) = self
            .connection
            .query_row(
                "SELECT request,result FROM session_commands WHERE id=?1 AND session_id=?2",
                params![command, session_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let request: serde_json::Value = decode(&request)?;
        if request.as_array().is_none_or(|parts| parts.len() != 4)
            || request[0].as_str() != Some(session_id)
            || !request[1].is_null()
            || request[2]["CloseAttempt"]["attempt"].as_str() != Some(attempt_id)
        {
            return Ok(None);
        }
        let record: SessionRecord = decode(&result)?;
        session::validate_record(&record, &self.project, session_id, record.version)?;
        Ok(record
            .attempts
            .iter()
            .any(|attempt| attempt.id == attempt_id && attempt.state == SessionAttemptState::Closed)
            .then_some(record))
    }

    pub(crate) fn session_page(
        &self,
        after: Option<&str>,
        limit: u16,
    ) -> Result<SessionPage, ApplicationError> {
        let transaction = self.connection.unchecked_transaction()?;
        let mut statement = transaction
            .prepare("SELECT id FROM session_records WHERE id>?1 ORDER BY id LIMIT ?2")?;
        let ids = statement
            .query_map(params![after.unwrap_or(""), u32::from(limit) + 1], |r| {
                r.get::<_, String>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let more = ids.len() > usize::from(limit);
        let mut items = vec![];
        for id in ids.into_iter().take(usize::from(limit)) {
            items.push(
                find_session(&transaction, &self.project, &id)?
                    .ok_or(ApplicationError::CorruptStore)?,
            );
        }
        let next_after = if more {
            items.last().map(|r| r.session_id.clone())
        } else {
            None
        };
        drop(statement);
        transaction.commit()?;
        Ok(SessionPage { items, next_after })
    }

    pub(crate) fn session_audit(
        &self,
        id: &str,
    ) -> Result<Vec<SessionAuditRecord>, ApplicationError> {
        let mut statement=self.connection.prepare("SELECT seq,command_id,operation,version FROM session_audit WHERE session_id=?1 ORDER BY seq")?;
        let records = statement.query_map([id], |r| {
            Ok(SessionAuditRecord {
                sequence: r.get(0)?,
                command_id: r.get(1)?,
                operation: r.get(2)?,
                version: r.get(3)?,
            })
        })?;
        records.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub(crate) fn outbox_page(
        &self,
        state: DeliveryState,
        after: Option<u64>,
        limit: u16,
    ) -> Result<OutboxPage, ApplicationError> {
        let transaction = self.connection.unchecked_transaction()?;
        let mut statement = transaction
            .prepare("SELECT id FROM outbox WHERE state=?1 AND id>?2 ORDER BY id LIMIT ?3")?;
        let ids = statement
            .query_map(
                params![state.as_str(), after.unwrap_or(0), u32::from(limit) + 1],
                |r| r.get::<_, u64>(0),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let more = ids.len() > usize::from(limit);
        let mut items = vec![];
        for id in ids.into_iter().take(usize::from(limit)) {
            items.push(load_message(&transaction, id)?);
        }
        let next_after = if more {
            items.last().map(|r| r.id)
        } else {
            None
        };
        drop(statement);
        transaction.commit()?;
        Ok(OutboxPage { items, next_after })
    }
}

impl StoreTransaction<'_> {
    pub(crate) fn outbox_retired(&self, id: u64) -> Result<bool, ApplicationError> {
        Ok(self.inner.query_row(
            "SELECT retired IS NOT NULL FROM outbox WHERE id=?1",
            [id],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn retire_outbox(
        &self,
        id: u64,
        reason: RetireReason,
        now: u64,
    ) -> Result<bool, ApplicationError> {
        Ok(self.inner.execute(
            "UPDATE outbox SET retired=?1,retired_at=?2 WHERE id=?3 AND state='queued' AND retired IS NULL",
            params![reason.as_str(), now, id],
        )? == 1)
    }
    pub(crate) fn started_run_owner(
        &self,
        binding: &SessionRunBinding,
    ) -> Result<Option<(String, String)>, ApplicationError> {
        Ok(self.inner.query_row("SELECT session_id,attempt_id FROM session_run_bindings WHERE task_id=?1 AND run_id=?2",
            params![binding.task,binding.run],|r|Ok((r.get(0)?,r.get(1)?))).optional()?)
    }
    pub(crate) fn find_session(&self, id: &str) -> Result<Option<SessionRecord>, ApplicationError> {
        find_session(&self.inner, self.project, id)
    }

    pub(crate) fn existing_session_command(
        &self,
        request: &SessionCommandRequest,
        principal: &Principal,
    ) -> Result<Option<SessionRecord>, ApplicationError> {
        let stored = self
            .inner
            .query_row(
                "SELECT request,result FROM session_commands WHERE id=?1",
                [&request.id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        if let Some((previous, result)) = stored {
            if previous != canonical(request, principal)? {
                return Err(ApplicationError::IdempotencyConflict);
            }
            let record: SessionRecord = decode(&result)?;
            session::validate_record(&record, self.project, &request.session_id, record.version)?;
            return Ok(Some(record));
        }
        Ok(None)
    }

    pub(crate) fn save_session(
        &self,
        request: &SessionCommandRequest,
        principal: &Principal,
        record: &SessionRecord,
        previous_version: u64,
    ) -> Result<(), ApplicationError> {
        session::validate_record(record, self.project, &request.session_id, record.version)?;
        let native_key = record
            .native_session_id
            .as_ref()
            .map(|native| {
                encode(&(
                    &record.intent.runtime,
                    &record.intent.private_state_dir,
                    native,
                ))
            })
            .transpose()?;
        if let Some(key) = &native_key {
            let owner: Option<String> = self
                .inner
                .query_row(
                    "SELECT id FROM session_records WHERE native_key=?1",
                    [key],
                    |r| r.get(0),
                )
                .optional()?;
            if owner.is_some_and(|id| id != record.session_id) {
                return Err(ApplicationError::BindingMismatch);
            }
        }
        if previous_version == 0 {
            self.inner.execute(
                "INSERT INTO session_records(id,version,record,native_key) VALUES(?1,?2,?3,?4)",
                params![
                    record.session_id,
                    record.version,
                    encode(record)?,
                    native_key
                ],
            )?;
        } else {
            let changed=self.inner.execute("UPDATE session_records SET version=?1,record=?2,native_key=?3 WHERE id=?4 AND version=?5",
                params![record.version,encode(record)?,native_key,record.session_id,previous_version])?;
            if changed != 1 {
                return Err(ApplicationError::VersionConflict);
            }
        }
        if matches!(
            request.command,
            SessionCommand::BeginCreation | SessionCommand::BeginResume { .. }
        ) {
            let attempt = record.current_attempt();
            if let Some(binding) = &attempt.run_binding {
                // Verified same-session reconnects keep the immutable first
                // startup binding. Every reconnect is retained in the session
                // record and command audit; no schema change or row replacement.
                if self.started_run_owner(binding)?.is_none() {
                    self.inner.execute("INSERT INTO session_run_bindings(task_id,run_id,session_id,attempt_id,revision) VALUES(?1,?2,?3,?4,?5)",
                        params![binding.task,binding.run,record.session_id,attempt.id,binding.revision])?;
                }
            }
        }
        self.inner.execute(
            "INSERT INTO session_commands(id,session_id,request,result) VALUES(?1,?2,?3,?4)",
            params![
                request.id,
                request.session_id,
                canonical(request, principal)?,
                encode(record)?
            ],
        )?;
        self.inner.execute("INSERT INTO session_audit(command_id,session_id,operation,subject,version) VALUES(?1,?2,?3,?4,?5)",
            params![request.id,request.session_id,request.command.name(),principal.subject,record.version])?;
        Ok(())
    }
}

fn canonical(
    request: &SessionCommandRequest,
    principal: &Principal,
) -> Result<String, ApplicationError> {
    encode(&(
        &request.session_id,
        request.expected_version,
        &request.command,
        principal,
    ))
}

pub(super) fn find_session(
    connection: &Connection,
    project: &prismlab_domain::ProjectId,
    id: &str,
) -> Result<Option<SessionRecord>, ApplicationError> {
    let stored = connection
        .query_row(
            "SELECT version,record,native_key FROM session_records WHERE id=?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, u64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()?;
    stored
        .map(|(version, text, native_key)| {
            let record: SessionRecord = decode(&text)?;
            session::validate_record(&record, project, id, version)?;
            let expected=record.native_session_id.as_ref().map(|native|encode(&(&record.intent.runtime,&record.intent.private_state_dir,native))).transpose()?;
            if expected!=native_key {return Err(ApplicationError::CorruptStore);}
            for attempt in &record.attempts {
                if let Some(binding)=&attempt.run_binding {
                    let stored:Option<(String,String,u32)>=connection.query_row("SELECT session_id,attempt_id,revision FROM session_run_bindings WHERE task_id=?1 AND run_id=?2",
                        params![binding.task,binding.run],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
                    if attempt.state!=SessionAttemptState::Planned {
                        let first = record.attempts.iter().find(|prior| prior.state != SessionAttemptState::Planned
                            && prior.run_binding.as_ref().is_some_and(|b| b.task == binding.task && b.run == binding.run))
                            .ok_or(ApplicationError::CorruptStore)?;
                        if first.run_binding.as_ref() != Some(binding)
                            || stored != Some((record.session_id.clone(),first.id.clone(),binding.revision))
                        { return Err(ApplicationError::CorruptStore); }
                    }
                }
            }
            Ok(record)
        })
        .transpose()
}
