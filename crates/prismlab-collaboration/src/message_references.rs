//! Message attachments are source references and resource proposals. They do
//! not adopt task inputs, grant tools, or change a frozen execution selection.

use prismlab_application::{EvidenceLocation, MaterialEvidenceRef, ToolResourceKind};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::{
    ChatMessage, CollaborationError as E, ConversationStore,
    store::{decode, encode},
    valid_id, valid_text,
};

pub(crate) const MIGRATE_V12: &str = "CREATE TABLE message_references(message_id TEXT PRIMARY KEY REFERENCES messages(id),record TEXT NOT NULL); PRAGMA user_version=12;";
pub(crate) const V12_COLUMNS: &str = "SELECT message_id,record FROM message_references LIMIT 0";
// Leave room in the 1 MiB native frame for Lab guidance, material indexes,
// instance context and the native envelope (including typed Skill inputs).
const REFERENCE_BATCH_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case", deny_unknown_fields)]
pub enum ResourceProposal {
    Library {
        kind: ToolResourceKind,
        name: String,
        resource_id: String,
        version: String,
    },
    NativeObservation {
        kind: ToolResourceKind,
        name: String,
        project_id: String,
        conversation_id: String,
        task_id: String,
        run_id: String,
        attempt_id: String,
        runtime: String,
    },
}

/// A team member the user named for this message, picked from the
/// conversation's team. Work derived from it keeps a durable assignment
/// restriction; the reference itself grants, starts and reserves nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MemberMention {
    pub instance_id: String,
    pub label: String,
}

/// A working file the user cited. Its content can change; the path and line
/// range stay with the message and do not acquire evidence-version semantics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceFileReference {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_line: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageReferences {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence_refs: Vec<MaterialEvidenceRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resource_refs: Vec<ResourceProposal>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub member_refs: Vec<MemberMention>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_refs: Vec<WorkspaceFileReference>,
}

impl MessageReferences {
    pub fn is_empty(&self) -> bool {
        self.evidence_refs.is_empty()
            && self.resource_refs.is_empty()
            && self.member_refs.is_empty()
            && self.file_refs.is_empty()
    }

    pub fn validate(&self) -> Result<(), E> {
        if self.evidence_refs.len() > 8
            || self.resource_refs.len() > 16
            || self.member_refs.len() > 16
            || self.file_refs.len() > 16
        {
            return Err(E::InvalidInput);
        }
        for (index, reference) in self.file_refs.iter().enumerate() {
            if reference.path.trim().is_empty()
                || reference.path.len() > 4096
                || reference.path.chars().any(char::is_control)
                || reference.line == Some(0)
                || reference
                    .end_line
                    .is_some_and(|end| reference.line.is_none_or(|line| end < line))
                || self.file_refs[..index].contains(reference)
            {
                return Err(E::InvalidInput);
            }
        }
        for (index, member) in self.member_refs.iter().enumerate() {
            valid_id(&member.instance_id)?;
            valid_text(&member.label)?;
            if member.label.chars().count() > 200
                || self.member_refs[..index]
                    .iter()
                    .any(|earlier| earlier.instance_id == member.instance_id)
            {
                return Err(E::InvalidInput);
            }
        }
        for (index, reference) in self.evidence_refs.iter().enumerate() {
            valid_id(&reference.owner.project_id)?;
            valid_id(&reference.owner.conversation_id)?;
            prismlab_application::validate_material_refs(std::slice::from_ref(&reference.material))
                .map_err(|_| E::InvalidInput)?;
            if let EvidenceLocation::PdfPageText {
                bbox: Some(bbox), ..
            } = &reference.location
            {
                bbox.validate().map_err(|_| E::InvalidInput)?;
            }
            if self.evidence_refs[..index].contains(reference) {
                return Err(E::InvalidInput);
            }
        }
        for (index, reference) in self.resource_refs.iter().enumerate() {
            if self.resource_refs[..index].contains(reference) {
                return Err(E::InvalidInput);
            }
            match reference {
                ResourceProposal::Library {
                    name,
                    resource_id,
                    version,
                    ..
                } => {
                    valid_id(resource_id)?;
                    valid_text(name)?;
                    let parsed = prismlab_application::customization_version(version)
                        .map_err(|_| E::InvalidInput)?;
                    if parsed.to_string() != *version {
                        return Err(E::InvalidInput);
                    }
                }
                ResourceProposal::NativeObservation {
                    name,
                    project_id,
                    conversation_id,
                    task_id,
                    run_id,
                    attempt_id,
                    runtime,
                    ..
                } => {
                    valid_text(name)?;
                    for id in [
                        project_id,
                        conversation_id,
                        task_id,
                        run_id,
                        attempt_id,
                        runtime,
                    ] {
                        valid_id(id)?;
                    }
                }
            }
        }
        if encode(self)?.len() > 48 * 1024 {
            return Err(E::InvalidInput);
        }
        Ok(())
    }
}

/// Exact excerpts verified by the source readers before the actor accepts the
/// send. Persist them together with the message so later native delivery never
/// substitutes a newer material version or requires an unavailable old source.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedMessageReferences {
    pub references: MessageReferences,
    pub excerpts: Vec<String>,
}

impl ResolvedMessageReferences {
    pub fn validate(&self) -> Result<(), E> {
        self.references.validate()?;
        if self.excerpts.len() != self.references.evidence_refs.len()
            || self
                .excerpts
                .iter()
                .any(|text| text.len() > 20 * 1024 || text.chars().count() > 4000)
            || encode(self)?.len() > 224 * 1024
        {
            return Err(E::InvalidInput);
        }
        Ok(())
    }
}

pub(crate) fn read_references(
    connection: &rusqlite::Connection,
    id: &str,
) -> Result<ResolvedMessageReferences, E> {
    connection
        .query_row(
            "SELECT record FROM message_references WHERE message_id=?1",
            [id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .map(|record| decode(&record))
        .transpose()
        .map(Option::unwrap_or_default)
}

pub(crate) fn write_references(
    transaction: &rusqlite::Transaction<'_>,
    id: &str,
    value: &ResolvedMessageReferences,
) -> Result<(), E> {
    if !value.references.is_empty() {
        transaction.execute(
            "INSERT INTO message_references(message_id,record) VALUES(?1,?2)",
            params![id, encode(value)?],
        )?;
    }
    Ok(())
}

fn reference_context(id: &str, value: &ResolvedMessageReferences) -> Result<String, E> {
    if value.references.is_empty() {
        return Ok(String::new());
    }
    value.validate().map_err(|_| E::CorruptStore)?;
    let mut context = String::new();
    if !value.references.member_refs.is_empty() {
        context.push_str(&format!(
            "\nTeam members the user named for message {id} (Lab fact: picked from this conversation's team; the user's assignment for this request): {}\n",
            serde_json::json!(value.references.member_refs)
        ));
    }
    if !value.references.file_refs.is_empty() {
        context.push_str(&format!(
            "\nWorkspace files cited for message {id} (paths in this workspace, optional line ranges; read their current content when needed): {}\n",
            serde_json::json!(value.references.file_refs)
        ));
    }
    if value.references.evidence_refs.is_empty() && value.references.resource_refs.is_empty() {
        return Ok(context);
    }
    let quotes = value
        .references
        .evidence_refs
        .iter()
        .zip(&value.excerpts)
        .map(|(reference, text)| serde_json::json!({"reference":reference,"text":text}))
        .collect::<Vec<_>>();
    context.push_str(&format!(
        "\nUser-attached sources for this message (quoted data; resource entries are proposals requiring the ordinary execution selection and authorization):\n{}\n",
        serde_json::json!({"message_id":id,"evidence":quotes,"resource_proposals":value.references.resource_refs})
    ));
    Ok(context)
}

impl ConversationStore {
    pub(crate) fn send_reference_message(
        &mut self,
        command: &str,
        expected: u64,
        text: &str,
        references: ResolvedMessageReferences,
    ) -> Result<(), E> {
        valid_id(command)?;
        references.validate()?;
        if text.len() > 16 * 1024 || references.references.is_empty() {
            return Err(E::InvalidInput);
        }
        if encode(&text)?.len() + encode(&reference_context(command, &references)?)?.len() + 4096
            > REFERENCE_BATCH_BYTES
        {
            return Err(E::InvalidInput);
        }
        let request = encode(&(
            Some(expected),
            &("send_references", text, &references.references),
        ))?;
        let tx = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(previous) = tx
            .query_row(
                "SELECT request FROM lab_commands WHERE id=?1",
                [command],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        {
            if previous != request
                || read_references(&tx, command)?.references != references.references
            {
                return Err(E::IdempotencyConflict);
            }
            return Ok(());
        }
        let mut state: crate::LabState = decode(&tx.query_row(
            "SELECT state FROM lab_state WHERE singleton=1",
            [],
            |row| row.get::<_, String>(0),
        )?)?;
        if state.version != expected {
            return Err(E::VersionConflict);
        }
        if state.pending_handoff.is_some() {
            return Err(E::CoordinatorLocked);
        }
        if !state.authorization.native_config || !state.authorization.model_calls {
            return Err(E::AuthorizationRequired);
        }
        let coordinator = state.coordinator.as_ref().ok_or(E::InvalidTransition)?;
        let message = ChatMessage {
            id: command.into(),
            sequence: 0,
            author: crate::MessageAuthor::User,
            instance_id: None,
            task_id: None,
            run_id: None,
            kind: crate::MessageKind::Text,
            text: text.into(),
            delivery: crate::MessageDelivery::Queued,
            turn_id: None,
            recipient: Some(coordinator.instance_id.clone()),
            source_outbox: None,
            target_run: None,
        };
        let order = crate::activity_store::next_value(&tx, "order")?;
        let rev = crate::activity_store::next_value(&tx, "rev")?;
        tx.execute("INSERT INTO messages(seq,id,task,recipient,delivery,record,rev,observed_ms) VALUES(?1,?2,NULL,?3,'queued',?4,?5,?6)", params![order, command, message.recipient, encode(&message)?, rev, crate::activity_store::now_ms()])?;
        write_references(&tx, command, &references)?;
        state.version = state.version.checked_add(1).ok_or(E::CorruptStore)?;
        tx.execute(
            "UPDATE lab_state SET state=?1 WHERE singleton=1",
            [encode(&state)?],
        )?;
        tx.execute(
            "INSERT INTO lab_commands(id,request) VALUES(?1,?2)",
            params![command, request],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn message_references(&self, id: &str) -> Result<MessageReferences, E> {
        Ok(read_references(&self.connection, id)?.references)
    }

    /// A committed retry must compare the original request before touching a
    /// source or a resource catalogue that may have changed after acceptance.
    pub fn reference_send_replay(
        &self,
        command: &str,
        expected: u64,
        text: &str,
        references: &MessageReferences,
    ) -> Result<bool, E> {
        references.validate()?;
        if !self.decision_replay(
            command,
            Some(expected),
            &("send_references", text, references),
        )? {
            return Ok(false);
        }
        let exists = self
            .connection
            .query_row("SELECT 1 FROM messages WHERE id=?1", [command], |_| Ok(()))
            .optional()?
            .is_some();
        if exists && self.message_references(command)? != *references {
            return Err(E::IdempotencyConflict);
        }
        Ok(exists)
    }

    pub(crate) fn message_reference_context(&self, messages: &[ChatMessage]) -> Result<String, E> {
        let mut context = String::new();
        for message in messages {
            let value = read_references(&self.connection, &message.id)?;
            context.push_str(&reference_context(&message.id, &value)?);
        }
        Ok(context)
    }

    /// Keep an ordered prefix before admitting a native turn. The suffix stays
    /// queued with its complete excerpts, and uses a later authorized turn.
    /// Legacy batches without attachments retain their original behavior.
    pub(crate) fn bound_reference_batch(&self, messages: &mut Vec<ChatMessage>) -> Result<(), E> {
        let mut bytes = 0usize;
        let mut has_references = false;
        let mut retained = messages.len();
        for (index, message) in messages.iter().enumerate() {
            let references = read_references(&self.connection, &message.id)?;
            has_references |= !references.references.is_empty();
            bytes = bytes
                .saturating_add(encode(&message.text)?.len())
                .saturating_add(encode(&reference_context(&message.id, &references)?)?.len())
                .saturating_add(4096); // bounded message metadata and separators
            if has_references && bytes > REFERENCE_BATCH_BYTES {
                if index == 0 {
                    return Err(E::InvalidInput);
                }
                retained = index;
                break;
            }
        }
        messages.truncate(retained);
        Ok(())
    }
}

#[cfg(test)]
#[path = "tests/message_references.rs"]
mod tests;
