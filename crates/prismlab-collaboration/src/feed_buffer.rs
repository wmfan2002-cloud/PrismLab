//! Coalesced writes of native display records. Assistant text and tool events
//! only change memory; every changed record is then written once, in
//! first-change order, at the end of a channel batch or before any other
//! effect of the next event. These records are display projections: dispatch,
//! submission and acceptance never derive from them.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::{
    ChatMessage, ChatTurn, CollaborationError as E, MessageDelivery, MessageKind,
    ProjectController, activity::ActivityEntry,
};

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    Text(String),
    Activity(String),
}

struct PendingText {
    message: ChatMessage,
    /// Appends to the stored text; `false` once a native snapshot replaced it.
    delta: bool,
}

#[derive(Default)]
pub(crate) struct FeedBuffer {
    /// Non-final items of turns still being observed. Final items and the
    /// items of ended turns leave memory and are reloaded from storage.
    activities: BTreeMap<String, ActivityEntry>,
    texts: BTreeMap<String, PendingText>,
    dirty: VecDeque<(String, Change)>,
    marked: BTreeSet<Change>,
    /// Native observation clocks coalesce separately from content. They are
    /// saved only after all changed records of the batch have been persisted.
    observations: BTreeMap<String, (String, u64)>,
}

impl FeedBuffer {
    fn mark(&mut self, session: &str, change: Change) {
        if self.marked.insert(change.clone()) {
            self.dirty.push_back((session.into(), change));
        }
    }

    pub(crate) fn observe(&mut self, session: &str, turn: &str) {
        if let Some(now) = crate::activity_store::now_ms() {
            let observation = self
                .observations
                .entry(turn.into())
                .or_insert_with(|| (session.into(), now));
            observation.1 = observation.1.max(now);
        }
    }
}

impl ProjectController {
    /// Native deltas append and snapshots replace the same stable message.
    pub(crate) fn buffer_text(
        &mut self,
        session: &str,
        turn: ChatTurn,
        message_id: &str,
        text: String,
        delta: bool,
    ) {
        let id = format!("{}:{message_id}", turn.id);
        if !text.is_empty() {
            self.feed.observe(session, &turn.id);
        }
        match self.feed.texts.get_mut(&id) {
            Some(pending) if delta => pending.message.text.push_str(&text),
            Some(pending) => {
                pending.message.text = text;
                pending.delta = false;
            }
            // A message that opens with no text (a failed upstream attempt
            // reports one per retry) is nothing to show yet.
            None if text.is_empty() => return,
            None => {
                self.feed.texts.insert(
                    id.clone(),
                    PendingText {
                        message: ChatMessage {
                            id: id.clone(),
                            sequence: 0,
                            author: turn.role,
                            instance_id: Some(turn.instance_id),
                            task_id: turn.task_id,
                            run_id: turn.run_id,
                            kind: MessageKind::Text,
                            text,
                            delivery: MessageDelivery::Processed,
                            turn_id: Some(turn.id),
                            recipient: None,
                            source_outbox: None,
                            target_run: None,
                        },
                        delta,
                    },
                );
            }
        }
        self.feed.mark(session, Change::Text(id));
    }

    /// Applies one native tool fact to the item's working state. A stored
    /// final record is never reopened: late frames for it are dropped.
    pub(crate) fn buffer_tool(
        &mut self,
        session: &str,
        turn: &ChatTurn,
        item_id: &str,
        apply: impl FnOnce(&mut ActivityEntry) -> bool,
    ) -> Result<(), E> {
        let id = format!("act:{}:{item_id}", turn.id);
        self.buffer_activity(session, turn, id, apply)
    }

    /// Display-only streams have their own identity namespace, so a native
    /// tool literally named `plan` or `reasoning:...` cannot overwrite them.
    pub(crate) fn buffer_activity(
        &mut self,
        session: &str,
        turn: &ChatTurn,
        id: String,
        apply: impl FnOnce(&mut ActivityEntry) -> bool,
    ) -> Result<(), E> {
        if !self.feed.activities.contains_key(&id) {
            let entry = match self.conversation.activity(&id) {
                Ok(record)
                    if record.status.is_terminal()
                        && record.kind != crate::ActivityKind::Reasoning =>
                {
                    return Ok(());
                }
                Ok(record) => ActivityEntry::restore(record),
                Err(E::NotFound) => ActivityEntry::new(id.clone(), turn),
                Err(error) => return Err(error),
            };
            self.feed.activities.insert(id.clone(), entry);
        }
        // Approval mutations are committed outside this buffer. They must
        // win without discarding a still-held, unverified output line.
        if !self.feed.marked.contains(&Change::Activity(id.clone()))
            && self
                .feed
                .activities
                .get(&id)
                .is_some_and(|entry| entry.record.approval_id.is_some())
        {
            match self.conversation.activity(&id) {
                Ok(record) if record.status.is_terminal() => {
                    self.feed.activities.remove(&id);
                    return Ok(());
                }
                Ok(record) if record.approval_id.is_some() => {
                    if let Some(entry) = self.feed.activities.get_mut(&id) {
                        entry.approval_state(&record);
                    }
                }
                Ok(_) | Err(E::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        let entry = self.feed.activities.get_mut(&id).ok_or(E::CorruptStore)?;
        if apply(entry) {
            self.feed.mark(session, Change::Activity(id));
            self.feed.observe(session, &turn.id);
        } else if !self.feed.marked.contains(&Change::Activity(id.clone()))
            && (entry.record.order == 0 || entry.is_terminal())
        {
            // In particular, an empty reasoning start/completion is not an
            // observable activity and should not create a retained shell.
            self.feed.activities.remove(&id);
        }
        Ok(())
    }

    /// Writes every changed record once. A failed write stops its channel,
    /// as an unbuffered write did, and that record is not retried each tick.
    pub(crate) fn flush_feed(&mut self) -> Result<(), E> {
        while let Some((session, change)) = self.feed.dirty.pop_front() {
            self.feed.marked.remove(&change);
            let result = match &change {
                Change::Text(id) => match self.feed.texts.remove(id) {
                    Some(pending) => self
                        .conversation
                        .assistant_text(pending.message, pending.delta),
                    None => Ok(()),
                },
                Change::Activity(id) => self.save_entry(id),
            };
            if let Err(error) = result {
                self.feed
                    .observations
                    .retain(|_, (owner, _)| owner != &session);
                if let Change::Activity(id) = &change {
                    self.feed.activities.remove(id);
                }
                if let Some(channel) = self.channels.get_mut(&session) {
                    channel.failed = true;
                }
                return Err(error);
            }
        }
        while let Some((turn, (session, at))) = self.feed.observations.pop_first() {
            if let Err(error) = self.conversation.observe_turn_activity(&turn, at) {
                if let Some(channel) = self.channels.get_mut(&session) {
                    channel.failed = true;
                }
                return Err(error);
            }
        }
        Ok(())
    }

    fn save_entry(&mut self, id: &str) -> Result<(), E> {
        let Some(entry) = self.feed.activities.get_mut(id) else {
            return Ok(());
        };
        if entry.is_native_error_result()
            && entry.record.status == crate::ActivityStatus::Failed
            && let Some(approval_id) = entry.record.approval_id.as_ref()
        {
            // Claude's denied tool_result can precede the permission write
            // receipt. Other native failures (e.g. nonzero command exit) keep
            // their failure fact even if a denial was concurrently requested.
            if let Some(approval) = self.conversation.state()?.approvals.get(approval_id)
                && approval.decision == Some(false)
                && approval.payload["response_delivery"] != "not_queued"
            {
                entry.record.status = crate::ActivityStatus::Declined;
            }
        }
        let (mut record, details) = entry.snapshot();
        if entry.replaces_final_reasoning() {
            self.conversation
                .save_reasoning_snapshot(&mut record, details.as_deref())?;
        } else {
            self.conversation
                .save_activity(&mut record, details.as_deref())?;
        }
        entry.saved(record);
        if entry.is_terminal() {
            self.feed.activities.remove(id);
        }
        Ok(())
    }

    pub(crate) fn finish_display_streams(&mut self, session: &str, turn: &str) -> Result<(), E> {
        let now = crate::activity_store::now_ms();
        // Normal native TurnEnded keeps the buffered trailing line. On
        // restart a restored item intentionally withholds its lost line.
        for record in self.conversation.display_streams(turn)? {
            let id = record.id.clone();
            let entry = self
                .feed
                .activities
                .entry(id.clone())
                .or_insert_with(|| ActivityEntry::restore(record));
            if entry.finish_stream(now) {
                self.feed.mark(session, Change::Activity(id));
            }
        }
        self.flush_feed()
    }

    /// The turn's observation ended and storage marked its open items
    /// `unresolved`; a late final snapshot reloads them on demand.
    pub(crate) fn release_turn_activities(&mut self, turn: &str) {
        let FeedBuffer {
            activities, marked, ..
        } = &mut self.feed;
        activities.retain(|id, entry| {
            entry.record.turn_id != turn || marked.contains(&Change::Activity(id.clone()))
        });
    }
}
