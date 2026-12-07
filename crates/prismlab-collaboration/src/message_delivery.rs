//! Effective queued-input views derived from the exact target Run's saved facts.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use prismlab_application::{
    Command, Exit, FactKind, MessageKind as OutboxKind, Recipient, RetireReason,
};
use prismlab_domain::{RunExit, RunId, RunRecord};
use rusqlite::params;
use serde::Serialize;

use crate::{
    ChatMessage, CollaborationError as E, FeedRun, MessageDelivery, ProjectController, app_error,
    valid_id,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageInputRetireReason {
    RunEnded,
    RunWithdrawn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageInputRetirementTimeSource {
    OutboxRetirement,
    ExitFeedbackObserved,
}

/// The target Run ended or was withdrawn before this input was delivered.
/// Missing historical timing stays `None`; reads never invent a timestamp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MessageInputRetirement {
    pub task_id: String,
    pub target_run: String,
    pub reason: MessageInputRetireReason,
    pub at_ms: Option<u64>,
    pub time_source: Option<MessageInputRetirementTimeSource>,
}

/// Independent of the saved native delivery state on `ChatMessage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MessageDeliveryView {
    pub effective_pending: bool,
    pub retirement: Option<MessageInputRetirement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_turn: Option<crate::CurrentInputView>,
}

/// A derived update for an existing queued message, without its body or references.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MessageDeliveryUpdate {
    pub id: String,
    pub target_run: String,
    pub recipient: String,
    pub delivery_view: MessageDeliveryView,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ExitInputView {
    pub effective_pending_inputs: u64,
    pub retired_inputs: u64,
    pub last_user_input: u64,
}

// Run IDs alone need not be globally unique. The recipient is part of the
// routing identity; an ambiguous (Run, recipient) remains pending.
type RunKey = (String, String);

struct TerminalRun {
    task_id: String,
    run: RunRecord,
}

struct InputRouting<'a> {
    queued: bool,
    target_run: Option<&'a str>,
    recipient: Option<&'a str>,
    source_outbox: Option<u64>,
}

impl TerminalRun {
    fn reason(&self) -> MessageInputRetireReason {
        if self.run.exit.is_some() {
            MessageInputRetireReason::RunEnded
        } else {
            MessageInputRetireReason::RunWithdrawn
        }
    }
}

impl ProjectController {
    /// Batch DTO/feed projection keyed by message ID. Original text, delivery
    /// and native receipts are untouched; source Task/Run never select a target.
    pub fn message_delivery_views(
        &self,
        messages: &[ChatMessage],
    ) -> Result<BTreeMap<String, MessageDeliveryView>, E> {
        let targets = messages
            .iter()
            .filter(|message| queued_input(message))
            .filter_map(|message| message.target_run.clone())
            .collect::<BTreeSet<_>>();
        let terminal = self.terminal_input_runs(&targets)?;
        let mut observed_times = BTreeMap::new();
        let mut views = BTreeMap::new();
        for message in messages {
            let mut view = self.input_delivery_view(
                InputRouting {
                    queued: queued_input(message),
                    target_run: message.target_run.as_deref(),
                    recipient: message.recipient.as_deref(),
                    source_outbox: message.source_outbox,
                },
                &terminal,
                &mut observed_times,
            )?;
            view.current_turn = self.current_input_view(&message.id)?;
            views.insert(message.id.clone(), view);
        }
        Ok(views)
    }

    /// Reproject queued inputs for this feed page's finite Run/instance set.
    /// The existing recipient/delivery index excludes all nonqueued history;
    /// neither message bodies nor references are returned or decoded.
    pub fn queued_message_delivery_updates(
        &self,
        runs: &[FeedRun],
    ) -> Result<Vec<MessageDeliveryUpdate>, E> {
        if runs.len() > 256 {
            return Err(E::InvalidInput);
        }
        let mut keys = BTreeSet::new();
        for run in runs {
            valid_id(&run.task_id)?;
            valid_id(&run.run_id)?;
            valid_id(&run.instance_id)?;
            keys.insert((run.run_id.as_str(), run.instance_id.as_str()));
        }
        let targets = keys.iter().map(|(run, _)| (*run).to_owned()).collect();
        let terminal = self.terminal_input_runs(&targets)?;
        let mut observed_times = BTreeMap::new();
        let mut updates = Vec::new();
        let mut query = self.conversation.connection.prepare(
            "SELECT id,json_extract(record,'$.target_run'),json_extract(record,'$.source_outbox') \
             FROM messages INDEXED BY message_delivery \
             WHERE recipient=?1 AND delivery='queued' AND json_extract(record,'$.target_run')=?2 \
             ORDER BY seq",
        )?;
        for (run, recipient) in keys {
            let rows = query.query_map(params![recipient, run], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<u64>>(2)?,
                ))
            })?;
            for row in rows {
                let (id, target_run, source_outbox) = row?;
                let mut delivery_view = self.input_delivery_view(
                    InputRouting {
                        queued: true,
                        target_run: Some(&target_run),
                        recipient: Some(recipient),
                        source_outbox,
                    },
                    &terminal,
                    &mut observed_times,
                )?;
                delivery_view.current_turn = self.current_input_view(&id)?;
                updates.push(MessageDeliveryUpdate {
                    id,
                    target_run,
                    recipient: recipient.into(),
                    delivery_view,
                });
            }
        }
        Ok(updates)
    }

    /// Exit previews use queue metadata and verified target facts, not message
    /// text. `ConversationStore::exit_input_summary` retains its physical count.
    pub fn exit_input_view(&self) -> Result<ExitInputView, E> {
        let (physical, last_user_input) = self.conversation.exit_input_summary()?;
        let mut statement = self.conversation.connection.prepare(
            "SELECT json_extract(record,'$.target_run'),recipient,count(*) FROM messages \
             WHERE recipient IS NOT NULL AND delivery='queued' \
             AND json_extract(record,'$.target_run') IS NOT NULL \
             GROUP BY json_extract(record,'$.target_run'),recipient",
        )?;
        let counts = statement
            .query_map([], |row| {
                Ok((
                    (row.get::<_, String>(0)?, row.get::<_, String>(1)?),
                    row.get::<_, u64>(2)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let targets = counts.iter().map(|((run, _), _)| run.clone()).collect();
        let terminal = self.terminal_input_runs(&targets)?;
        let retired_inputs = counts
            .iter()
            .filter(|(key, _)| terminal.contains_key(key))
            .try_fold(0u64, |sum, (_, count)| {
                sum.checked_add(*count).ok_or(E::CorruptStore)
            })?;
        Ok(ExitInputView {
            effective_pending_inputs: physical
                .checked_sub(retired_inputs)
                .ok_or(E::CorruptStore)?,
            retired_inputs,
            last_user_input,
        })
    }

    fn input_delivery_view(
        &self,
        routing: InputRouting<'_>,
        terminal: &BTreeMap<RunKey, TerminalRun>,
        observed_times: &mut BTreeMap<RunKey, Option<u64>>,
    ) -> Result<MessageDeliveryView, E> {
        let key = routing
            .queued
            .then(|| routing.target_run.zip(routing.recipient))
            .flatten()
            .map(|(run, recipient)| (run.to_owned(), recipient.to_owned()));
        let retirement = if let Some((key, target)) = key
            .as_ref()
            .and_then(|key| terminal.get(key).map(|target| (key, target)))
        {
            let time = match self.input_outbox_retirement_time(
                routing.source_outbox,
                routing.recipient,
                target,
            )? {
                Some(time) => Some(time),
                None => {
                    if !observed_times.contains_key(key) {
                        observed_times.insert(key.clone(), self.input_exit_observed_time(target)?);
                    }
                    observed_times.get(key).copied().flatten().map(|at_ms| {
                        (
                            at_ms,
                            MessageInputRetirementTimeSource::ExitFeedbackObserved,
                        )
                    })
                }
            };
            Some(MessageInputRetirement {
                task_id: target.task_id.clone(),
                target_run: target.run.id.as_str().into(),
                reason: target.reason(),
                at_ms: time.map(|(at_ms, _)| at_ms),
                time_source: time.map(|(_, source)| source),
            })
        } else {
            None
        };
        Ok(MessageDeliveryView {
            effective_pending: routing.queued && retirement.is_none(),
            retirement,
            current_turn: None,
        })
    }

    fn terminal_input_runs(
        &self,
        targets: &BTreeSet<String>,
    ) -> Result<BTreeMap<RunKey, TerminalRun>, E> {
        let runs = targets
            .iter()
            .map(|run| RunId::new(run).map_err(|_| E::CorruptStore))
            .collect::<Result<Vec<_>, _>>()?;
        let mut matched = BTreeMap::new();
        for batch in runs.chunks(256) {
            let ids = batch.iter().map(RunId::as_str).collect::<BTreeSet<_>>();
            for view in self.application.tasks_for_runs(batch).map_err(app_error)? {
                for run in view
                    .task
                    .runs()
                    .iter()
                    .filter(|run| ids.contains(run.id.as_str()))
                {
                    let key = (run.id.as_str().into(), run.instance_id.as_str().into());
                    match matched.entry(key) {
                        Entry::Vacant(entry) => {
                            entry.insert((!run.is_live()).then(|| TerminalRun {
                                task_id: view.task.id().as_str().into(),
                                run: run.clone(),
                            }));
                        }
                        Entry::Occupied(mut entry) => {
                            entry.insert(None);
                        }
                    }
                }
            }
        }
        Ok(matched
            .into_iter()
            .filter_map(|(key, target)| target.map(|target| (key, target)))
            .collect())
    }

    fn input_outbox_retirement_time(
        &self,
        source_outbox: Option<u64>,
        recipient: Option<&str>,
        target: &TerminalRun,
    ) -> Result<Option<(u64, MessageInputRetirementTimeSource)>, E> {
        let Some(id) = source_outbox else {
            return Ok(None);
        };
        let Some(retirement) = self.application.outbox_retirement(id).map_err(app_error)? else {
            return Ok(None);
        };
        let expected = match target.reason() {
            MessageInputRetireReason::RunEnded => RetireReason::RunEnded,
            MessageInputRetireReason::RunWithdrawn => RetireReason::RunWithdrawn,
        };
        if retirement.reason != expected || retirement.at_ms == 0 {
            return Ok(None);
        }
        let outbox = self.application.outbox(id).map_err(app_error)?;
        if matches!(
            outbox.message.kind,
            OutboxKind::Execute | OutboxKind::AdoptRevision | OutboxKind::Stop
        ) && outbox.message.project == self.registration.project_id
            && outbox.message.task == target.task_id
            && outbox.message.run == target.run.id.as_str()
            && outbox.message.executor == target.run.instance_id.as_str()
            && outbox.message.recipient
                == Recipient::Instance(target.run.instance_id.as_str().into())
            && recipient == Some(target.run.instance_id.as_str())
        {
            Ok(Some((
                retirement.at_ms,
                MessageInputRetirementTimeSource::OutboxRetirement,
            )))
        } else {
            Ok(None)
        }
    }

    fn input_exit_observed_time(&self, target: &TerminalRun) -> Result<Option<u64>, E> {
        let Some(exit) = target.run.exit else {
            return Ok(None);
        };
        let expected = match exit {
            RunExit::Succeeded => Exit::Succeeded,
            RunExit::Failed => Exit::Failed,
            RunExit::Interrupted => Exit::Interrupted,
        };
        let mut query = self.conversation.connection.prepare(
            "SELECT observed_ms,json_extract(record,'$.source_outbox'), \
             json_extract(record,'$.author'),json_extract(record,'$.kind'), \
             json_extract(record,'$.task_id'),json_extract(record,'$.run_id'), \
             json_extract(record,'$.instance_id'),json_extract(record,'$.recipient') \
             FROM messages WHERE task=?1 \
             AND json_extract(record,'$.run_id')=?2 \
             AND json_extract(record,'$.source_outbox') IS NOT NULL ORDER BY seq",
        )?;
        let rows = query.query_map(params![target.task_id, target.run.id.as_str()], |row| {
            Ok((
                row.get::<_, Option<u64>>(0)?,
                row.get::<_, u64>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
            ))
        })?;
        for row in rows {
            let (
                at_ms,
                source_outbox,
                author,
                kind,
                task_id,
                run_id,
                instance_id,
                message_recipient,
            ) = row?;
            let outbox = self.application.outbox(source_outbox).map_err(app_error)?;
            if outbox.message.kind != OutboxKind::Feedback {
                continue;
            }
            let Command::RecordFact(fact) = &outbox.message.command else {
                continue;
            };
            if !matches!(&fact.kind, FactKind::Exited(value) if *value == expected) {
                continue;
            }
            let recipient = match &outbox.message.recipient {
                Recipient::Instance(id) => Some(id.as_str()),
                Recipient::User => None,
            };
            if outbox.message.project != self.registration.project_id
                || outbox.message.task != target.task_id
                || outbox.message.run != target.run.id.as_str()
                || outbox.message.executor != target.run.instance_id.as_str()
                || outbox.message.revision != target.run.dispatched_revision.get()
                || fact.run_id != target.run.id.as_str()
                || fact.instance_id != target.run.instance_id.as_str()
                || fact.revision != outbox.message.revision
                || author.as_deref() != Some("lab")
                || kind.as_deref() != Some("status")
                || task_id.as_deref() != Some(target.task_id.as_str())
                || run_id.as_deref() != Some(target.run.id.as_str())
                || instance_id.as_deref() != Some(target.run.instance_id.as_str())
                || message_recipient.as_deref() != recipient
            {
                return Err(E::CorruptStore);
            }
            if let Some(at_ms) = at_ms.filter(|at_ms| *at_ms > 0) {
                return Ok(Some(at_ms));
            }
        }
        Ok(None)
    }
}

fn queued_input(message: &ChatMessage) -> bool {
    message.delivery == MessageDelivery::Queued && message.recipient.is_some()
}
