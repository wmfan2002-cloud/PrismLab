//! Message-owned assignment restrictions. Native callers inherit their admitted
//! input source; a tool argument cannot remove it. Task/revision and plan sources
//! survive returned messages, retries and a cold reopen independently of prompts.

use std::collections::BTreeSet;

use prismlab_domain::{RunExit, TaskControl, TaskId};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    ChatMessage, ChatTurn, CollaborationError as E, ConversationStore, LabState, MemberMention,
    MessageAuthor, MessageDelivery, MessageKind, ProjectController, Question,
    activity_store::{next_value, now_ms},
    store::{decode, encode},
};

#[path = "mention_source_intents.rs"]
mod source_intents;
#[path = "mention_worker_gate.rs"]
mod worker_gate;

pub(crate) const MIGRATE_V14: &str = "CREATE TABLE member_assignment_sources(kind TEXT NOT NULL,id TEXT NOT NULL,record TEXT NOT NULL,PRIMARY KEY(kind,id)); CREATE TABLE member_assignment_decisions(id TEXT PRIMARY KEY,request TEXT NOT NULL); CREATE TABLE member_assignment_questions(source_message TEXT PRIMARY KEY,question_id TEXT NOT NULL); PRAGMA user_version=14;";
pub(crate) const V14_COLUMNS: [&str; 3] = [
    "SELECT kind,id,record FROM member_assignment_sources LIMIT 0",
    "SELECT id,request FROM member_assignment_decisions LIMIT 0",
    "SELECT source_message,question_id FROM member_assignment_questions LIMIT 0",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum AssignmentSource {
    Unrestricted,
    Named {
        messages: Vec<String>,
        members: Vec<MemberMention>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confirmed_by: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        original: Option<Box<AssignmentSource>>,
    },
    /// Historical mixed inputs did not identify which request produced the
    /// work. They cannot become an unrestricted automatic dispatch.
    Ambiguous {
        messages: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        original: Option<Box<AssignmentSource>>,
    },
}

impl AssignmentSource {
    fn named(message: &str, mut members: Vec<MemberMention>) -> Self {
        members.sort_by(|a, b| a.instance_id.cmp(&b.instance_id));
        Self::Named {
            messages: vec![message.into()],
            members,
            confirmed_by: None,
            original: None,
        }
    }

    /// A member exception belongs to its Task/Run. New work keeps the request
    /// range that required that exception, including an ambiguous legacy range.
    fn request_source(&self) -> Self {
        match self {
            Self::Named {
                original: Some(source),
                ..
            }
            | Self::Ambiguous {
                original: Some(source),
                ..
            } => source.request_source(),
            _ => self.clone(),
        }
    }

    fn has_exception(&self) -> bool {
        matches!(
            self,
            Self::Named {
                original: Some(_),
                ..
            } | Self::Ambiguous {
                original: Some(_),
                ..
            }
        )
    }

    fn same_policy(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Unrestricted, Self::Unrestricted) => true,
            (Self::Named { members: a, .. }, Self::Named { members: b, .. }) => a
                .iter()
                .map(|m| &m.instance_id)
                .eq(b.iter().map(|m| &m.instance_id)),
            _ => false,
        }
    }

    fn merge(self, other: Self) -> Self {
        if self == Self::Unrestricted && other == Self::Unrestricted {
            return Self::Unrestricted;
        }
        let original = (self.has_exception() || other.has_exception())
            .then(|| Box::new(self.request_source().merge(other.request_source())));
        let same = self.same_policy(&other);
        let mut messages = self.messages().to_vec();
        for id in other.messages() {
            if !messages.contains(id) {
                messages.push(id.clone());
            }
        }
        if same
            && let Self::Named {
                members,
                confirmed_by,
                ..
            } = self
        {
            let other_confirmation = match &other {
                Self::Named { confirmed_by, .. } => confirmed_by.as_ref(),
                _ => None,
            };
            let confirmed_by = if other_confirmation == confirmed_by.as_ref() {
                confirmed_by
            } else {
                None
            };
            Self::Named {
                messages,
                members,
                confirmed_by,
                original,
            }
        } else {
            Self::Ambiguous { messages, original }
        }
    }

    fn messages(&self) -> &[String] {
        match self {
            Self::Unrestricted => &[],
            Self::Named { messages, .. } | Self::Ambiguous { messages, .. } => messages,
        }
    }

    fn permits(&self, instance: &str) -> bool {
        match self {
            Self::Unrestricted => true,
            Self::Named { members, .. } => members.iter().any(|m| m.instance_id == instance),
            Self::Ambiguous { .. } => false,
        }
    }

    fn labels(&self) -> String {
        match self {
            Self::Named { members, .. } => members
                .iter()
                .map(|m| m.label.as_str())
                .collect::<Vec<_>>()
                .join("、"),
            Self::Ambiguous { messages, .. } => format!("历史混合输入 {}", messages.join("、")),
            Self::Unrestricted => String::new(),
        }
    }
}

fn binding(connection: &Connection, kind: &str, id: &str) -> Result<Option<AssignmentSource>, E> {
    connection
        .query_row(
            "SELECT record FROM member_assignment_sources WHERE kind=?1 AND id=?2",
            params![kind, id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .map(|record| decode(&record))
        .transpose()
}

fn parent_call(call: &str) -> Option<&str> {
    let (parent, suffix) = call.rsplit_once('-')?;
    let digits = suffix.strip_prefix('i').unwrap_or(suffix);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    Some(parent)
}

impl ConversationStore {
    /// Omitted names retain this admitted turn's range. An explicit new range
    /// needs its own next-turn admission, rather than broadening an old turn.
    pub(crate) fn current_member_source(
        &self,
        turn: &str,
        message: &str,
        members: &[MemberMention],
    ) -> Result<AssignmentSource, E> {
        let current = self.assignment_for_turn_inner(turn, &mut BTreeSet::new())?;
        if !members.is_empty() {
            let named = AssignmentSource::named(message, members.to_vec());
            if !current.same_policy(&named) {
                return Err(E::CurrentMemberRangeChanged);
            }
            return Ok(current.merge(named));
        }
        let mut inherited = current;
        if let AssignmentSource::Named { messages, .. } = &mut inherited
            && !messages.iter().any(|id| id == message)
        {
            messages.push(message.into());
        }
        if matches!(inherited, AssignmentSource::Ambiguous { .. }) {
            return Err(E::CurrentMemberRangeChanged);
        }
        Ok(inherited)
    }

    fn freeze_assignment_source(
        &mut self,
        kind: &str,
        id: &str,
        source: &AssignmentSource,
    ) -> Result<(), E> {
        if let Some(previous) = binding(&self.connection, kind, id)? {
            return if previous == *source {
                Ok(())
            } else {
                Err(E::IdempotencyConflict)
            };
        }
        self.connection.execute(
            "INSERT INTO member_assignment_sources(kind,id,record) VALUES(?1,?2,?3)",
            params![kind, id, encode(source)?],
        )?;
        Ok(())
    }

    /// An explicit user decision is immutable under its command ID. It changes
    /// this task's effective assignment, retaining the original request source.
    fn confirm_assignment(
        &mut self,
        command: &str,
        task: &str,
        revision: u32,
        instance: &str,
        source: &AssignmentSource,
    ) -> Result<(), E> {
        let request = encode(&(task, revision, instance, source))?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(previous) = tx
            .query_row(
                "SELECT request FROM member_assignment_decisions WHERE id=?1",
                [command],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        {
            let (previous_task, previous_revision, previous_instance, _): (
                String,
                u32,
                String,
                AssignmentSource,
            ) = decode(&previous)?;
            return if previous_task == task
                && previous_revision == revision
                && previous_instance == instance
            {
                Ok(())
            } else {
                Err(E::IdempotencyConflict)
            };
        }
        let label = match source {
            AssignmentSource::Named { members, .. } => members
                .iter()
                .find(|m| m.instance_id == instance)
                .map(|m| m.label.clone()),
            _ => None,
        }
        .unwrap_or_else(|| instance.into());
        let selected = AssignmentSource::Named {
            messages: source.messages().to_vec(),
            members: vec![MemberMention {
                instance_id: instance.into(),
                label,
            }],
            confirmed_by: Some(command.into()),
            original: Some(Box::new(source.request_source())),
        };
        tx.execute(
            "INSERT INTO member_assignment_sources(kind,id,record) VALUES('revision',?1,?2) ON CONFLICT(kind,id) DO UPDATE SET record=excluded.record",
            params![revision_key(task, revision)?, encode(&selected)?],
        )?;
        tx.execute(
            "INSERT INTO member_assignment_decisions(id,request) VALUES(?1,?2)",
            params![command, request],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn inherit_member_message_source(
        &mut self,
        message: &str,
        turn: &str,
    ) -> Result<(), E> {
        let source = self.assignment_for_turn_inner(turn, &mut BTreeSet::new())?;
        self.freeze_assignment_source("message", message, &source)
    }

    pub(crate) fn inherit_member_recovery_source(
        &mut self,
        message: &str,
        turns: &[String],
    ) -> Result<(), E> {
        let mut source = None;
        for turn in turns {
            let current = self.assignment_for_turn_inner(turn, &mut BTreeSet::new())?;
            source = Some(match source {
                None => current,
                Some(previous) => AssignmentSource::merge(previous, current),
            });
        }
        self.freeze_assignment_source(
            "message",
            message,
            &source.unwrap_or(AssignmentSource::Unrestricted),
        )
    }

    pub(crate) fn inherit_member_answer_source(
        &mut self,
        message: &str,
        question: &str,
    ) -> Result<(), E> {
        if let Some(source) = self.assignment_for_question(question)? {
            self.freeze_assignment_source("message", question, &source)?;
            self.freeze_assignment_source("message", message, &source)?;
        }
        Ok(())
    }

    fn assignment_for_question(&self, id: &str) -> Result<Option<AssignmentSource>, E> {
        if let Some(source) = binding(&self.connection, "message", id)? {
            return Ok(Some(source));
        }
        if let Some(question) = self.state()?.questions.get(id) {
            if let Some(native) = &question.native
                && let Some(turn) = &native.binding.turn_id
            {
                return self
                    .assignment_for_turn_inner(turn, &mut BTreeSet::new())
                    .map(Some);
            }
            if let (Some(task), Some(revision)) = (&question.task_id, question.revision) {
                return match &question.run_id {
                    Some(run) => self.assignment_for_run(task, run, revision),
                    None => self.assignment_for_revision(task, revision),
                }
                .map(Some);
            }
        }
        self.legacy_call_source(id, &mut BTreeSet::new())
    }

    fn assignment_for_message(
        &self,
        message: &ChatMessage,
        visited: &mut BTreeSet<String>,
    ) -> Result<Option<AssignmentSource>, E> {
        if let Some(source) = binding(&self.connection, "message", &message.id)? {
            return Ok(Some(source));
        }
        if message.author == MessageAuthor::User && message.task_id.is_none() {
            let mentions = self.message_references(&message.id)?.member_refs;
            return Ok(Some(if mentions.is_empty() {
                AssignmentSource::Unrestricted
            } else {
                AssignmentSource::named(&message.id, mentions)
            }));
        }
        if let Some(task) = &message.task_id {
            return self.assignment_for_task_inner(task, visited).map(Some);
        }
        Ok(None)
    }

    fn assignment_for_task_inner(
        &self,
        task: &str,
        visited: &mut BTreeSet<String>,
    ) -> Result<AssignmentSource, E> {
        self.ensure_member_task_source_ready(task)?;
        if let Some(source) = binding(&self.connection, "task", task)? {
            return Ok(source);
        }
        // The native create IDs are server-owned; they recover positive source
        // evidence for pre-v14 tasks without guessing from requirements text.
        if let Some(call) = task.strip_prefix("task-call-") {
            let call = format!("call-{call}");
            if let Some(source) = self.legacy_call_source(&call, visited)? {
                return Ok(source);
            }
        }
        Ok(AssignmentSource::Unrestricted)
    }

    fn assignment_for_revision(&self, task: &str, revision: u32) -> Result<AssignmentSource, E> {
        self.ensure_member_revision_source_ready(task, revision)?;
        let mut statement = self
            .connection
            .prepare("SELECT id,record FROM member_assignment_sources WHERE kind='revision'")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut latest: Option<(u32, String)> = None;
        for row in rows {
            let (key, record) = row?;
            let (owner, version): (String, u32) = decode(&key)?;
            if owner == task
                && version <= revision
                && latest
                    .as_ref()
                    .is_none_or(|(previous, _)| version > *previous)
            {
                latest = Some((version, record));
            }
        }
        match latest {
            Some((_, source)) => decode(&source),
            None => self.assignment_for_task_inner(task, &mut BTreeSet::new()),
        }
    }

    pub(crate) fn assignment_for_run(
        &self,
        task: &str,
        run: &str,
        revision: u32,
    ) -> Result<AssignmentSource, E> {
        self.ensure_member_revision_source_ready(task, revision)?;
        let key = run_key(task, run, revision)?;
        if let Some(source) = binding(&self.connection, "run_exception", &key)? {
            return Ok(source);
        }
        match binding(&self.connection, "run", &key)? {
            Some(source) => Ok(source),
            None => self.assignment_for_revision(task, revision),
        }
    }

    fn freeze_run_assignment(&mut self, task: &str, run: &str, revision: u32) -> Result<(), E> {
        let key = run_key(task, run, revision)?;
        if binding(&self.connection, "run", &key)?.is_some() {
            return Ok(());
        }
        let source = self.assignment_for_revision(task, revision)?;
        self.freeze_assignment_source("run", &key, &source)
    }

    fn assignment_for_plan(
        &self,
        plan: &str,
        version: &str,
    ) -> Result<Option<AssignmentSource>, E> {
        let version =
            prismlab_application::customization_version(version).map_err(crate::app_error)?;
        self.ensure_member_plan_source_ready(plan, version)?;
        let mut statement = self
            .connection
            .prepare("SELECT id,record FROM member_assignment_sources WHERE kind='plan'")?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut latest: Option<(u64, String)> = None;
        for row in rows {
            let (key, record) = row?;
            let (owner, stored_version): (String, u64) = decode(&key)?;
            if owner == plan
                && stored_version <= version
                && latest
                    .as_ref()
                    .is_none_or(|(previous, _)| stored_version > *previous)
            {
                latest = Some((stored_version, record));
            }
        }
        latest.map(|(_, record)| decode(&record)).transpose()
    }

    fn record_member_question(
        &mut self,
        source: &AssignmentSource,
        question: &Question,
    ) -> Result<(), E> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut state: LabState = decode(&tx.query_row(
            "SELECT state FROM lab_state WHERE singleton=1",
            [],
            |row| row.get::<_, String>(0),
        )?)?;
        if state.questions.contains_key(&question.id) {
            return Ok(());
        }
        for message in source.messages() {
            if let Some(id) = tx
                .query_row(
                    "SELECT question_id FROM member_assignment_questions WHERE source_message=?1",
                    [message],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
            {
                let previous = state.questions.get(&id).ok_or(E::CorruptStore)?;
                if previous.answer.is_none() && previous.closed_reason.is_none() {
                    return Ok(());
                }
            }
        }
        state
            .questions
            .insert(question.id.clone(), question.clone());
        state.version = state.version.checked_add(1).ok_or(E::CorruptStore)?;
        let message = ChatMessage {
            id: question.id.clone(), sequence: 0, author: MessageAuthor::Lab,
            instance_id: Some(question.instance_id.clone()), task_id: question.task_id.clone(), run_id: None,
            kind: MessageKind::Question,
            text: json!({"question_id":question.id,"question":question.question,"options":[],"allow_custom":true,"dependent_work":question.dependent_work}).to_string(),
            delivery: MessageDelivery::Processed, turn_id: None, recipient: None, source_outbox: None, target_run: None,
        };
        let order = next_value(&tx, "order")?;
        let rev = next_value(&tx, "rev")?;
        tx.execute("INSERT INTO messages(seq,id,task,recipient,delivery,record,rev,observed_ms) VALUES(?1,?2,?3,NULL,'processed',?4,?5,?6)", params![order, message.id, message.task_id, encode(&message)?, rev, now_ms()])?;
        tx.execute(
            "UPDATE lab_state SET state=?1 WHERE singleton=1",
            [encode(&state)?],
        )?;
        tx.execute(
            "INSERT INTO member_assignment_sources(kind,id,record) VALUES('message',?1,?2)",
            params![question.id, encode(source)?],
        )?;
        for message in source.messages() {
            tx.execute("INSERT INTO member_assignment_questions(source_message,question_id) VALUES(?1,?2) ON CONFLICT(source_message) DO UPDATE SET question_id=excluded.question_id", params![message, question.id])?;
        }
        tx.commit()?;
        Ok(())
    }

    fn legacy_call_source(
        &self,
        call: &str,
        visited: &mut BTreeSet<String>,
    ) -> Result<Option<AssignmentSource>, E> {
        let mut key = call.to_owned();
        loop {
            if let Some(source) = binding(&self.connection, "call", &key)? {
                return Ok(Some(source));
            }
            let request = self
                .connection
                .query_row(
                    "SELECT request FROM tool_calls WHERE id=?1",
                    [&key],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            if let Some(request) = request
                && let Ok((_, turn, _, _)) =
                    serde_json::from_str::<(String, String, String, Value)>(&request)
            {
                return self.assignment_for_turn_inner(&turn, visited).map(Some);
            }
            // A batch item and plan-generated task carry a numeric suffix.
            // Probe only exact, indexed keys, never a prefix scan of history.
            let Some(parent) = parent_call(&key) else {
                return Ok(None);
            };
            key = parent.to_owned();
        }
    }

    pub(crate) fn native_member_source_call(
        &self,
        call: &str,
        name: &str,
    ) -> Result<Option<(ChatTurn, Value)>, E> {
        let Some(request) = self
            .connection
            .query_row(
                "SELECT request FROM tool_calls WHERE id=?1",
                [call],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let Ok((session, turn, actual_name, args)) =
            serde_json::from_str::<(String, String, String, Value)>(&request)
        else {
            return Ok(None);
        };
        if actual_name != name {
            return Ok(None);
        }
        let source = self.turn(&turn)?;
        if source.session_id != session {
            return Err(E::CorruptStore);
        }
        if source.role != MessageAuthor::Coordinator {
            return Ok(None);
        }
        Ok(Some((source, args)))
    }

    fn explicit_member_call_source(&self, call: &str) -> Result<Option<AssignmentSource>, E> {
        let mut key = call.to_owned();
        loop {
            let request = self
                .connection
                .query_row(
                    "SELECT request FROM tool_calls WHERE id=?1",
                    [&key],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            if let Some(request) = request
                && let Ok((_, turn, _, _)) =
                    serde_json::from_str::<(String, String, String, Value)>(&request)
            {
                let mut source = None;
                for message in self.turn(&turn)?.messages {
                    let message = self.message(&message)?;
                    if message.author != MessageAuthor::User
                        || message.task_id.is_some()
                        || binding(&self.connection, "message", &message.id)?.is_some()
                    {
                        continue;
                    }
                    let members = self.message_references(&message.id)?.member_refs;
                    let current = if members.is_empty() {
                        AssignmentSource::Unrestricted
                    } else {
                        AssignmentSource::named(&message.id, members)
                    };
                    source = Some(match source {
                        None => current,
                        Some(previous) => AssignmentSource::merge(previous, current),
                    });
                }
                return Ok(source);
            }
            let Some(parent) = parent_call(&key) else {
                return Ok(None);
            };
            key = parent.to_owned();
        }
    }

    fn assignment_for_turn_inner(
        &self,
        id: &str,
        visited: &mut BTreeSet<String>,
    ) -> Result<AssignmentSource, E> {
        if let Some(source) = binding(&self.connection, "turn", id)? {
            return Ok(source);
        }
        if !visited.insert(id.into()) {
            return Err(E::CorruptStore);
        }
        let turn = self.turn(id)?;
        if let (Some(task), Some(revision)) = (&turn.task_id, turn.revision) {
            let source = match &turn.run_id {
                Some(run) => self.assignment_for_run(task, run, revision)?,
                None => self.assignment_for_revision(task, revision)?,
            };
            visited.remove(id);
            return Ok(source);
        }
        let mut source = None;
        for id in &turn.messages {
            if let Some(current) = self.assignment_for_message(&self.message(id)?, visited)? {
                source = Some(match source {
                    None => current,
                    Some(previous) => AssignmentSource::merge(previous, current),
                });
            }
        }
        if source.is_none()
            && let Some(previous) = &turn.continuation_of
        {
            source = Some(self.assignment_for_turn_inner(previous, visited)?);
        }
        visited.remove(id);
        Ok(source.unwrap_or(AssignmentSource::Unrestricted))
    }

    /// Freeze the admitted native source before sending any input. Messages
    /// have not been consumed when this fails.
    pub(crate) fn freeze_member_turn_source(
        &mut self,
        turn: &ChatTurn,
        messages: &[ChatMessage],
    ) -> Result<(), E> {
        if turn.summary_only {
            return Ok(());
        }
        if let (Some(task), Some(revision)) = (&turn.task_id, turn.revision) {
            let source = match &turn.run_id {
                Some(run) => self.assignment_for_run(task, run, revision)?,
                None => self.assignment_for_revision(task, revision)?,
            };
            if !source.permits(&turn.instance_id) {
                return Err(E::MemberAssignmentRequired);
            }
            return self.freeze_assignment_source("turn", &turn.id, &source);
        }
        let mut source = None;
        for message in messages {
            if let Some(current) = self.assignment_for_message(message, &mut BTreeSet::new())? {
                source = Some(match source {
                    None => current,
                    Some(previous) => AssignmentSource::merge(previous, current),
                });
            }
        }
        if source.is_none()
            && let Some(previous) = &turn.continuation_of
        {
            source = Some(self.assignment_for_turn_inner(previous, &mut BTreeSet::new())?);
        }
        if source.is_none() {
            // A generic recovery/status wake continues its last native source;
            // task-tagged returns above keep their own older request instead.
            let latest = self.connection.query_row("SELECT id FROM turns WHERE role='coordinator' AND COALESCE(json_extract(record,'$.summary_only'),0)=0 ORDER BY ord DESC LIMIT 1", [], |row| row.get::<_, String>(0)).optional()?;
            if let Some(latest) = latest {
                source = Some(self.assignment_for_turn_inner(&latest, &mut BTreeSet::new())?);
            }
        }
        self.freeze_assignment_source(
            "turn",
            &turn.id,
            &source.unwrap_or(AssignmentSource::Unrestricted),
        )
    }

    /// Different user assignment policies remain different native turns. The
    /// suffix stays queued with its own exact references and receipts.
    pub(crate) fn bound_member_batch(&self, messages: &mut Vec<ChatMessage>) -> Result<(), E> {
        let mut selected: Option<AssignmentSource> = None;
        for (index, message) in messages.iter().enumerate() {
            let Some(source) = self.assignment_for_message(message, &mut BTreeSet::new())? else {
                continue;
            };
            if let Some(previous) = &selected
                && !previous.same_policy(&source)
            {
                messages.truncate(index);
                break;
            }
            selected = Some(source);
        }
        Ok(())
    }

    pub(crate) fn freeze_member_call_source(&mut self, call: &str, turn: &str) -> Result<(), E> {
        let source = self.assignment_for_turn_inner(turn, &mut BTreeSet::new())?;
        self.freeze_assignment_source("call", call, &source)
    }

    pub(crate) fn inherit_member_call_source(&mut self, call: &str, parent: &str) -> Result<(), E> {
        let source = self
            .legacy_call_source(parent, &mut BTreeSet::new())?
            .unwrap_or(AssignmentSource::Unrestricted);
        self.freeze_assignment_source("call", call, &source)
    }
}

fn revision_key(task: &str, revision: u32) -> Result<String, E> {
    encode(&(task, revision))
}
fn run_key(task: &str, run: &str, revision: u32) -> Result<String, E> {
    encode(&(task, run, revision))
}
fn plan_key(plan: &str, version: &str) -> Result<String, E> {
    let version = prismlab_application::customization_version(version).map_err(crate::app_error)?;
    encode(&(plan, version))
}

impl ProjectController {
    pub(crate) fn bind_member_call_message_source(
        &mut self,
        message: &str,
        call: &str,
    ) -> Result<(), E> {
        let source = self
            .conversation
            .legacy_call_source(call, &mut BTreeSet::new())?
            .unwrap_or(AssignmentSource::Unrestricted);
        self.conversation
            .freeze_assignment_source("message", message, &source)
    }
    fn member_questions(&self, source: &AssignmentSource) -> Result<Vec<Question>, E> {
        let state = self.state()?;
        let mut questions = Vec::new();
        for message in source.messages() {
            let id = self
                .conversation
                .connection
                .query_row(
                    "SELECT question_id FROM member_assignment_questions WHERE source_message=?1",
                    [message],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            if let Some(id) = id {
                let question = state.questions.get(&id).ok_or(E::CorruptStore)?;
                if !questions
                    .iter()
                    .any(|previous: &Question| previous.id == question.id)
                {
                    questions.push(question.clone());
                }
            }
        }
        Ok(questions)
    }

    fn require_member_reply(&self, source: &AssignmentSource, task: Option<&str>) -> Result<(), E> {
        for question in self.member_questions(source)? {
            if question.answer.is_some() || question.closed_reason.is_some() {
                continue;
            }
            if let Some(failed) = &question.task_id
                && self
                    .application
                    .task(&TaskId::new(failed).map_err(|_| E::CorruptStore)?)
                    .map_err(crate::app_error)?
                    .task
                    .control()
                    == TaskControl::Cancelled
            {
                continue;
            }
            if let Some(task) = task
                && question
                    .task_id
                    .as_deref()
                    .is_some_and(|failed| failed != task)
                && self
                    .application
                    .task(&TaskId::new(task).map_err(|_| E::CorruptStore)?)
                    .map_err(crate::app_error)?
                    .task
                    .runs()
                    .iter()
                    .any(|run| run.started)
            {
                // Already working independent tasks keep going; the failed
                // work cannot be recreated as a new unstarted task to escape.
                continue;
            }
            return Err(E::MemberAssignmentRequired);
        }
        Ok(())
    }

    fn ask_member_failure(
        &mut self,
        call: &str,
        source: &AssignmentSource,
        task: Option<&str>,
        text: &str,
    ) -> Result<(), E> {
        if source == &AssignmentSource::Unrestricted
            || self
                .member_questions(source)?
                .iter()
                .any(|question| question.answer.is_none() && question.closed_reason.is_none())
        {
            return Ok(());
        }
        let Some(coordinator) = self.state()?.coordinator else {
            return Ok(());
        };
        let id = self.conversation.member_failure_question_id(call, source)?;
        let question = Question {
            id: id.clone(),
            task_id: task.map(str::to_owned),
            // A Lab assignment decision is for the user, not an executor
            // question that the coordinator may answer for itself.
            run_id: None,
            instance_id: coordinator.instance_id.clone(),
            question: format!(
                "{text} 原消息指定成员：{}。希望等待并处理原成员的配置，还是调整这项工作的点名成员？",
                source.labels()
            ),
            allow_custom: true,
            dependent_work: Some("原消息中尚未派发或需要改派的点名工作".into()),
            ..Default::default()
        };
        self.conversation.record_member_question(source, &question)
    }

    pub(crate) fn named_run_failed(
        &mut self,
        call: &str,
        worker: &crate::WorkerAssignment,
    ) -> Result<(), E> {
        if self
            .application
            .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
            .map_err(crate::app_error)?
            .task
            .control()
            == TaskControl::Cancelled
        {
            return Ok(());
        }
        let source = self.conversation.assignment_for_run(
            &worker.task_id,
            &worker.run_id,
            worker.revision,
        )?;
        self.ask_member_failure(
            call,
            &source,
            Some(&worker.task_id),
            "点名执行者的这次运行已失败，Lab 保留原任务与产物，不自动换人。",
        )
    }

    pub(crate) fn named_startup_unconfirmed(
        &mut self,
        call: &str,
        worker: &crate::WorkerAssignment,
    ) -> Result<(), E> {
        let source = self.conversation.assignment_for_run(
            &worker.task_id,
            &worker.run_id,
            worker.revision,
        )?;
        self.ask_member_failure(call, &source, Some(&worker.task_id), "点名执行者的原生启动未完成，受管理进程关闭仍待确认。请先通过原恢复入口核对进程与副作用，再决定这项工作的成员；Lab 不自动换人。")
    }

    pub(crate) fn bind_member_question_source(
        &mut self,
        id: &str,
        worker: Option<&crate::WorkerAssignment>,
    ) -> Result<(), E> {
        let source = match worker {
            Some(worker) => self.conversation.assignment_for_run(
                &worker.task_id,
                &worker.run_id,
                worker.revision,
            )?,
            None => self
                .conversation
                .legacy_call_source(id, &mut BTreeSet::new())?
                .unwrap_or(AssignmentSource::Unrestricted),
        };
        self.conversation
            .freeze_assignment_source("message", id, &source)
    }

    pub(crate) fn bind_member_run_message_source(
        &mut self,
        id: &str,
        worker: &crate::WorkerAssignment,
    ) -> Result<(), E> {
        let source = self.conversation.assignment_for_run(
            &worker.task_id,
            &worker.run_id,
            worker.revision,
        )?;
        self.conversation
            .freeze_assignment_source("message", id, &source)
    }

    pub(crate) fn bind_member_dispatch_message_source(
        &mut self,
        message: &str,
        payload: &Value,
    ) -> Result<(), E> {
        let source = self.member_payload_source(payload)?;
        self.conversation
            .freeze_assignment_source("message", message, &source)
    }

    pub(crate) fn finish_member_user_decision(
        &mut self,
        payload: &Value,
        command: Option<&str>,
    ) -> Result<(), E> {
        let command = if payload["coordinator"].is_null() {
            payload["call"].as_str()
        } else {
            command
        };
        let Some(command) = command else {
            return Ok(());
        };
        let source = self.member_payload_source(payload)?;
        let questions = self.member_questions(&source)?;
        if questions
            .iter()
            .all(|question| question.answer.is_some() || question.closed_reason.is_some())
        {
            return Ok(());
        }
        self.conversation.decide(
            &format!("{command}-member-choice-resolved"),
            None,
            &payload["call"],
            |state| {
                for question in &questions {
                    if let Some(stored) = state.questions.get_mut(&question.id)
                        && stored.answer.is_none()
                        && stored.closed_reason.is_none()
                    {
                        stored.closed_reason = Some(format!(
                            "用户已明确确认派发 {}",
                            payload["call"].as_str().unwrap_or(command)
                        ));
                    }
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    pub(crate) fn prepare_member_input_sources(
        &mut self,
        messages: &[ChatMessage],
    ) -> Result<(), E> {
        for message in messages {
            let Some(task) = &message.task_id else {
                continue;
            };
            if binding(&self.conversation.connection, "message", &message.id)?.is_some() {
                continue;
            }
            if message.kind == MessageKind::Question
                && let Some(source) = self.conversation.assignment_for_question(&message.id)?
            {
                self.conversation
                    .freeze_assignment_source("message", &message.id, &source)?;
                continue;
            }
            let view = self
                .application
                .task(&TaskId::new(task).map_err(|_| E::CorruptStore)?)
                .map_err(crate::app_error)?;
            let revision = if let Some(outbox) = message.source_outbox {
                self.application
                    .outbox(outbox)
                    .map_err(crate::app_error)?
                    .message
                    .revision
            } else if let Some(run) = &message.run_id {
                view.task
                    .runs()
                    .iter()
                    .find(|record| record.id.as_str() == run)
                    .ok_or(E::CorruptStore)?
                    .revision_for_progress()
                    .get()
            } else {
                view.task.current_revision().number.get()
            };
            let source = match &message.run_id {
                Some(run) => self.conversation.assignment_for_run(task, run, revision)?,
                None => self.conversation.assignment_for_revision(task, revision)?,
            };
            self.conversation
                .freeze_assignment_source("message", &message.id, &source)?;
        }
        Ok(())
    }

    pub(crate) fn bind_member_task_source(
        &mut self,
        call: &str,
        task: &str,
        plan: Option<(&str, &str)>,
    ) -> Result<(), E> {
        let mut source = self
            .conversation
            .legacy_call_source(call, &mut BTreeSet::new())?
            .unwrap_or(AssignmentSource::Unrestricted)
            .request_source();
        if let Some((plan, version)) = plan
            && let Some(planned) = self.conversation.assignment_for_plan(plan, version)?
        {
            source = match self.conversation.explicit_member_call_source(call)? {
                Some(current) if current != AssignmentSource::Unrestricted => {
                    if planned == AssignmentSource::Unrestricted {
                        current
                    } else {
                        current.merge(planned)
                    }
                }
                _ => planned,
            };
        }
        let source = source.request_source();
        self.conversation
            .freeze_assignment_source("task", task, &source)
    }

    fn member_payload_source(&self, payload: &Value) -> Result<AssignmentSource, E> {
        let task = payload["task"]
            .as_str()
            .or_else(|| payload["request"]["task_id"].as_str())
            .ok_or(E::CorruptStore)?;
        let revision = payload["revision"]
            .as_u64()
            .or_else(|| payload["request"]["revision"].as_u64())
            .unwrap_or(1);
        let revision = u32::try_from(revision).map_err(|_| E::CorruptStore)?;
        self.conversation
            .ensure_member_revision_source_ready(task, revision)?;
        if let Some(frozen) = payload.get("member_assignment") {
            return serde_json::from_value(frozen.clone()).map_err(|_| E::CorruptStore);
        }
        self.conversation.assignment_for_revision(task, revision)
    }

    pub(crate) fn freeze_member_dispatch_source(&self, payload: &mut Value) -> Result<(), E> {
        if payload.get("member_assignment").is_none() {
            payload["member_assignment"] = json!(self.member_payload_source(payload)?);
        }
        Ok(())
    }

    pub(crate) fn member_dispatch_confirmation(
        &self,
        payload: &Value,
    ) -> Result<Option<String>, E> {
        let source = self.member_payload_source(payload)?;
        if source == AssignmentSource::Unrestricted {
            return Ok(None);
        }
        let instance = payload["instance"].as_str().ok_or(E::CorruptStore)?;
        let task = payload["task"].as_str().ok_or(E::CorruptStore)?;
        let run = payload["run"].as_str().ok_or(E::CorruptStore)?;
        let view = self
            .application
            .task(&TaskId::new(task).map_err(|_| E::CorruptStore)?)
            .map_err(crate::app_error)?;
        let previous = view
            .task
            .runs()
            .iter()
            .take_while(|old| old.id.as_str() != run)
            .last();
        let explicitly_changed = matches!(
            &source,
            AssignmentSource::Named {
                confirmed_by: Some(_),
                ..
            }
        );
        let replacement = !explicitly_changed
            && previous.is_some_and(|old| {
                old.instance_id.as_str() != instance
                    && (old.exit == Some(RunExit::Failed) || old.withdrawal.is_some())
            });
        if source.permits(instance) && !replacement {
            return Ok(None);
        }
        let selected = self
            .state()?
            .instances
            .get(instance)
            .map(|member| member.label.clone())
            .unwrap_or_else(|| instance.into());
        Ok(Some(format!(
            "原消息指定的成员：{}。本次拟交给 {selected}{}，需要你明确确认这次改派；拒绝后保留原点名限制。",
            source.labels(),
            if replacement {
                "；原执行者已失败或停止"
            } else {
                "，超出原消息的点名范围"
            }
        )))
    }

    pub(crate) fn enforce_member_dispatch(
        &mut self,
        payload: &Value,
        user_confirmation: Option<&str>,
    ) -> Result<(), E> {
        self.reconcile_member_source_intents()?;
        if !payload["coordinator"].is_null() && user_confirmation.is_none() {
            self.require_member_reply(
                &self.member_payload_source(payload)?,
                payload["task"].as_str(),
            )?;
        }
        let Some(_) = self.member_dispatch_confirmation(payload)? else {
            return Ok(());
        };
        let task = payload["task"].as_str().ok_or(E::CorruptStore)?;
        let instance = payload["instance"].as_str().ok_or(E::CorruptStore)?;
        let source = self.member_payload_source(payload)?;
        let command = if payload["coordinator"].is_null() {
            payload["call"].as_str()
        } else {
            user_confirmation
        }
        .ok_or(E::MemberAssignmentRequired)?;
        let revision = u32::try_from(payload["revision"].as_u64().unwrap_or(1))
            .map_err(|_| E::CorruptStore)?;
        let view = self
            .application
            .task(&TaskId::new(task).map_err(|_| E::CorruptStore)?)
            .map_err(crate::app_error)?;
        // An old approval cannot rewrite the source of a newer revision before
        // the application's own CAS refusal. Replaying a recorded decision is
        // still idempotent when its original Authorize already committed.
        let recorded = self
            .conversation
            .connection
            .query_row(
                "SELECT 1 FROM member_assignment_decisions WHERE id=?1",
                [command],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !recorded
            && (view.task.current_revision().number.get() != revision
                || payload["version"].as_u64().unwrap_or(1) != view.version)
        {
            return Err(E::VersionConflict);
        }
        // A user decision changes the next Run, never the source of earlier
        // attempts. Backfill their exact revision bindings before the change.
        for run in view.task.runs() {
            let revisions: BTreeSet<_> = std::iter::once(run.dispatched_revision.get())
                .chain(run.adopted_revisions.iter().map(|revision| revision.get()))
                .collect();
            for revision in revisions {
                self.conversation
                    .freeze_run_assignment(task, run.id.as_str(), revision)?;
            }
        }
        self.conversation
            .confirm_assignment(command, task, revision, instance, &source)
    }

    pub(crate) fn freeze_member_run_assignment(&mut self, payload: &Value) -> Result<(), E> {
        let task = payload["task"].as_str().ok_or(E::CorruptStore)?;
        let run = payload["run"].as_str().ok_or(E::CorruptStore)?;
        let revision = u32::try_from(payload["revision"].as_u64().unwrap_or(1))
            .map_err(|_| E::CorruptStore)?;
        self.conversation.freeze_run_assignment(task, run, revision)
    }

    pub(crate) fn check_member_dispatch_executor(&mut self, payload: &Value) -> Result<(), E> {
        if payload["coordinator"].is_null() {
            return Ok(());
        }
        let source = self.member_payload_source(payload)?;
        let instance = payload["instance"].as_str().ok_or(E::CorruptStore)?;
        if source == AssignmentSource::Unrestricted || !source.permits(instance) {
            return Ok(());
        }
        if self
            .team()?
            .members
            .iter()
            .any(|member| member.instance_id == instance && member.available)
        {
            return Ok(());
        }
        let call = payload["call"].as_str().ok_or(E::CorruptStore)?;
        self.ask_member_failure(
            call,
            &source,
            payload["task"].as_str(),
            "这项任务选定的点名成员当前无法启动。",
        )?;
        Err(E::MentionedExecutorUnavailable)
    }

    pub(crate) fn note_member_rule_refusal(
        &mut self,
        call: &str,
        task: &str,
        revision: u32,
        reason: &str,
    ) -> Result<(), E> {
        let source = self.conversation.assignment_for_revision(task, revision)?;
        self.ask_member_failure(
            call,
            &source,
            Some(task),
            &format!("当前获准任务规则没有选出可启动的执行者：{reason}"),
        )
    }

    pub(crate) fn member_dispatch_summary(
        &self,
        payload: &Value,
        summary: &str,
    ) -> Result<String, E> {
        Ok(match self.member_dispatch_confirmation(payload)? {
            Some(reason) => format!("{reason}\n{summary}"),
            None => summary.into(),
        })
    }

    pub(crate) fn pick_member_executor(&mut self, call: &str) -> Result<String, E> {
        let source = self
            .conversation
            .legacy_call_source(call, &mut BTreeSet::new())?
            .unwrap_or(AssignmentSource::Unrestricted)
            .request_source();
        if source == AssignmentSource::Unrestricted {
            return self.pick_executor();
        }
        self.require_member_reply(&source, None)?;
        let AssignmentSource::Named { .. } = &source else {
            return Err(E::MemberAssignmentRequired);
        };
        let selected = self
            .team()?
            .members
            .into_iter()
            .filter(|member| member.available && source.permits(&member.instance_id))
            .min_by_key(|member| {
                (
                    member.recent_failure.is_some()
                        || member.login.is_some_and(|login| {
                            login.state == prismlab_host::LoginState::LoggedOut
                        }),
                    member.checking || member.login_checking,
                    member.active_runs,
                    member.coordinates,
                )
            })
            .map(|member| member.instance_id);
        match selected {
            Some(instance) => Ok(instance),
            None => {
                self.ask_member_failure(call, &source, None, "点名成员当前都无法启动。")?;
                Err(E::MentionedExecutorUnavailable)
            }
        }
    }

    pub(crate) fn check_member_executor(&mut self, call: &str, instance: &str) -> Result<(), E> {
        let source = self
            .conversation
            .legacy_call_source(call, &mut BTreeSet::new())?
            .unwrap_or(AssignmentSource::Unrestricted)
            .request_source();
        self.require_member_reply(&source, None)?;
        if source != AssignmentSource::Unrestricted
            && source.permits(instance)
            && !self
                .team()?
                .members
                .iter()
                .any(|member| member.instance_id == instance && member.available)
        {
            self.ask_member_failure(call, &source, None, "所选点名成员当前无法启动。")?;
            return Err(E::MentionedExecutorUnavailable);
        }
        match self.check_named_executor(&self.state()?, instance) {
            Err(E::ExecutorUnavailable) if source != AssignmentSource::Unrestricted => {
                Err(E::MentionedExecutorUnavailable)
            }
            result => result,
        }
    }

    pub(crate) fn member_assignment_view(
        &self,
        task: &str,
        revision: u32,
    ) -> Result<Option<Value>, E> {
        let source = self.conversation.assignment_for_revision(task, revision)?;
        Ok(if source == AssignmentSource::Unrestricted {
            None
        } else {
            Some(json!(source))
        })
    }
}
