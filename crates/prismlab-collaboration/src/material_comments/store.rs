use rusqlite::{OptionalExtension, TransactionBehavior, params};

use super::{
    COMMAND_KIND, CommentCommand, E, MaterialCommentEvent, MaterialCommentNotice,
    MaterialCommentThread, ROUTE_KIND, StoredRoute, THREAD_KIND,
};
use crate::{
    ChatMessage, ConversationStore, LabState, MessageAuthor, MessageKind,
    activity_store::{next_value, now_ms},
    message_references::{ResolvedMessageReferences, write_references},
    store::{decode, delivery_name, encode},
};

impl ConversationStore {
    pub(super) fn comment_prepared_evidence(
        &self,
        evidence: &str,
    ) -> Result<
        (
            crate::MaterialEvidenceFact,
            serde_json::Value,
            serde_json::Value,
        ),
        E,
    > {
        let (fact, request, result): (String, String, Option<String>) = self.connection.query_row(
            "SELECT e.record,t.request,t.result FROM material_evidence e JOIN tool_calls t ON t.id=e.call_id WHERE e.call_id=?1",
            [evidence], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        ).optional()?.ok_or(E::NotFound)?;
        Ok((
            decode(&fact)?,
            decode(&request)?,
            decode(&result.ok_or(E::CorruptStore)?)?,
        ))
    }

    pub(super) fn comment_command(
        &self,
        command: &str,
        canonical: &str,
    ) -> Result<Option<String>, E> {
        let record = self.control_record::<CommentCommand>(COMMAND_KIND, command)?;
        if record
            .as_ref()
            .is_some_and(|record| record.canonical != canonical)
        {
            return Err(E::IdempotencyConflict);
        }
        Ok(record.map(|record| record.thread_id))
    }

    pub(super) fn comment_thread(&self, thread: &str) -> Result<MaterialCommentThread, E> {
        self.control_record(THREAD_KIND, thread)?.ok_or(E::NotFound)
    }

    pub(super) fn comment_threads(
        &self,
        material: &str,
        version: &str,
    ) -> Result<Vec<MaterialCommentThread>, E> {
        let mut query = self.connection.prepare("SELECT record FROM execution_control_records WHERE kind=?1 AND json_extract(record,'$.source.material.material_id')=?2 AND json_extract(record,'$.source.material.version')=?3 ORDER BY id")?;
        query
            .query_map(params![THREAD_KIND, material, version], |row| {
                row.get::<_, String>(0)
            })?
            .map(|row| decode(&row?))
            .collect()
    }

    pub(super) fn comment_open_count(&self) -> Result<u64, E> {
        self.connection.query_row("SELECT count(*) FROM execution_control_records WHERE kind=?1 AND json_extract(record,'$.status')='open'", [THREAD_KIND], |row| row.get(0)).map_err(Into::into)
    }

    pub(super) fn comment_pending_threads(
        &self,
        after: Option<&str>,
        limit: usize,
    ) -> Result<Vec<MaterialCommentThread>, E> {
        let mut query = self.connection.prepare("SELECT record FROM execution_control_records WHERE kind=?1 AND json_extract(record,'$.status')='open' AND (?2 IS NULL OR id>?2) ORDER BY id LIMIT ?3")?;
        query
            .query_map(params![THREAD_KIND, after, limit as i64 + 1], |row| {
                row.get::<_, String>(0)
            })?
            .map(|row| decode(&row?))
            .collect()
    }

    pub(super) fn comment_routes(&self, thread: &str) -> Result<Vec<StoredRoute>, E> {
        let mut query = self.connection.prepare("SELECT record FROM execution_control_records WHERE kind=?1 AND json_extract(record,'$.thread_id')=?2 ORDER BY id")?;
        query
            .query_map(params![ROUTE_KIND, thread], |row| row.get::<_, String>(0))?
            .map(|row| decode(&row?))
            .collect()
    }

    pub(super) fn commit_comment(
        &mut self,
        command: &str,
        canonical: &str,
        thread: &MaterialCommentThread,
        expected: Option<&str>,
        event: &MaterialCommentEvent,
        messages: &[(ChatMessage, ResolvedMessageReferences)],
    ) -> Result<(), E> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(record) = tx
            .query_row(
                "SELECT record FROM execution_control_records WHERE kind=?1 AND id=?2",
                params![COMMAND_KIND, command],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        {
            let saved: CommentCommand = decode(&record)?;
            if saved.canonical != canonical || saved.thread_id != thread.thread_id {
                return Err(E::IdempotencyConflict);
            }
            return Ok(());
        }
        let state: LabState = decode(&tx.query_row(
            "SELECT state FROM lab_state WHERE singleton=1",
            [],
            |row| row.get::<_, String>(0),
        )?)?;
        if state.pending_handoff.is_some() {
            return Err(E::CoordinatorLocked);
        }
        match expected {
            Some(expected) => {
                if tx.execute("UPDATE execution_control_records SET record=?3 WHERE kind=?1 AND id=?2 AND json_extract(record,'$.version')=?4", params![THREAD_KIND, &thread.thread_id, encode(thread)?, expected])? != 1 { return Err(E::VersionConflict); }
            }
            None => { tx.execute("INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3)", params![THREAD_KIND, &thread.thread_id, encode(thread)?])?; }
        }
        tx.execute(
            "INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3)",
            params![
                COMMAND_KIND,
                command,
                encode(&CommentCommand {
                    canonical: canonical.into(),
                    thread_id: thread.thread_id.clone()
                })?
            ],
        )?;
        for route in &event.routes {
            tx.execute(
                "INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3)",
                params![
                    ROUTE_KIND,
                    &route.message_id,
                    encode(&StoredRoute {
                        thread_id: thread.thread_id.clone(),
                        event_id: event.event_id.clone(),
                        route: route.clone()
                    })?
                ],
            )?;
        }
        for (message, references) in messages {
            insert_message(&tx, message, references)?;
        }
        if messages.is_empty() {
            next_value(&tx, "rev")?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// A narrow read projection of one original, journaled comment notice. An
/// ordinary status message is untouched; storage failures remain observable.
pub fn saved_material_comment_notice(
    store: &ConversationStore,
    message: &ChatMessage,
) -> Result<Option<MaterialCommentNotice>, E> {
    if message.author != MessageAuthor::Lab
        || message.kind != MessageKind::Status
        || message.source_outbox.is_some()
    {
        return Ok(None);
    }
    let notice = match serde_json::from_str::<MaterialCommentNotice>(&message.text) {
        Ok(notice) if notice.kind == "material_comment_notice" && notice.schema == 1 => notice,
        _ => return Ok(None),
    };
    let thread = match store.comment_thread(&notice.thread_id) {
        Ok(thread) => thread,
        Err(E::NotFound) => return Ok(None),
        Err(error) => return Err(error),
    };
    let Some((index, event)) = thread
        .events
        .iter()
        .enumerate()
        .find(|(_, event)| event.event_id == notice.event_id)
    else {
        return Ok(None);
    };
    let Some(saved_route) = store.control_record::<StoredRoute>(ROUTE_KIND, &message.id)? else {
        return Ok(None);
    };
    let origin = event
        .actor
        .origin
        .as_ref()
        .or(thread.source.origin.as_ref());
    if thread.thread_id != notice.thread_id
        || thread.version != thread.events.len().to_string()
        || notice.thread_version != (index + 1).to_string()
        || thread.anchor != notice.anchor
        || thread.source != notice.source
        || thread.source.material != *thread.anchor.material()
        || thread.excerpt != notice.excerpt
        || thread.location_label != notice.location_label
        || event.action != notice.action
        || event.text != notice.text
        || event.actor != notice.actor
        || event
            .routes
            .iter()
            .filter(|route| *route == &notice.route)
            .count()
            != 1
        || saved_route.thread_id != thread.thread_id
        || saved_route.event_id != event.event_id
        || saved_route.route != notice.route
        || message.id != notice.route.message_id
        || message.recipient != notice.route.recipient
        || message.target_run != notice.route.target_run
        || message.instance_id != event.actor.instance_id
        || message.task_id.as_deref() != origin.map(|origin| origin.task_id.as_str())
        || message.run_id.as_deref() != origin.and_then(|origin| origin.run_id.as_deref())
    {
        return Ok(None);
    }
    Ok(Some(notice))
}

fn insert_message(
    tx: &rusqlite::Transaction<'_>,
    message: &ChatMessage,
    references: &ResolvedMessageReferences,
) -> Result<(), E> {
    crate::valid_id(&message.id)?;
    references.validate()?;
    let order = next_value(tx, "order")?;
    let rev = next_value(tx, "rev")?;
    tx.execute("INSERT INTO messages(seq,id,task,recipient,delivery,record,rev,observed_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)", params![order, &message.id, &message.task_id, &message.recipient, delivery_name(message.delivery), encode(message)?, rev, now_ms()])?;
    write_references(tx, &message.id, references)
}
