//! A short hold before a coordinator turn that would carry only executor
//! returns while other Runs of this conversation are still working, so returns
//! that land close together cost one coordinator turn instead of several.
//! PrismLab's own heuristic (dsh delivers at step boundaries instead). It
//! never holds user input, executor questions or anything that is not a
//! recorded executor return, and it never starts a turn the normal gates
//! refuse: it only decides to wait, inside `schedule_coordinator`, after
//! pause, authorization, turn cap and budget have let the tick through.
//! The record lives in memory; a restart only opens a fresh window.

use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

use crate::{CollaborationError as E, *};

/// Seconds without a new actionable return before the turn starts.
pub const GATHER_QUIET_DEFAULT: u8 = 3;
/// The most the user can set.
pub(crate) const GATHER_QUIET_MAX: u8 = 10;
/// The longest hold of one batch is this many times the quiet gap.
pub(crate) const GATHER_CAP_FACTOR: u32 = 3;

/// The batch a coordinator turn is waiting to carry.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ReturnGather {
    /// `ChatMessage::sequence` of the batch's first message.
    first: u64,
    /// When this batch head was first seen, even while the coordinator was busy.
    opened: Instant,
    /// Last time the count of inputs that need the coordinator rose.
    grown: Instant,
    actionable: usize,
}

impl ProjectController {
    /// Seconds a coordinator turn of returns only waits for further returns
    /// while others work; 0 is off.
    pub fn return_gather_seconds(&self) -> Result<u8, E> {
        Ok(self.state()?.return_gather.unwrap_or(GATHER_QUIET_DEFAULT))
    }

    /// Sets that number; `None` returns to the default. A batch already held
    /// uses the new number from the next tick.
    pub fn set_return_gather(&mut self, command: &str, seconds: Option<u8>) -> Result<(), E> {
        if seconds.is_some_and(|seconds| seconds > GATHER_QUIET_MAX) {
            return Err(E::InvalidInput);
        }
        self.conversation
            .decide(command, None, &("return_gather", seconds), |state| {
                state.return_gather = seconds;
                Ok(())
            })?;
        Ok(())
    }

    /// The inputs of a coordinator batch that need the coordinator (`wake`).
    pub(crate) fn actionable_inputs<'a>(
        &self,
        batch: &'a [ChatMessage],
    ) -> Result<Vec<&'a ChatMessage>, E> {
        let mut actionable = vec![];
        for message in batch {
            if self.progress_note(message)?.is_none() {
                actionable.push(message);
            }
        }
        Ok(actionable)
    }

    /// The gather record of the batch headed by `first`: the same batch keeps
    /// when it was opened, and it grows only when more inputs need handling.
    pub(crate) fn track_returns(&self, first: u64, actionable: usize) -> ReturnGather {
        let now = Instant::now();
        match self.return_gather {
            Some(previous) if previous.first == first => ReturnGather {
                grown: if actionable > previous.actionable {
                    now
                } else {
                    previous.grown
                },
                actionable,
                ..previous
            },
            _ => ReturnGather {
                first,
                opened: now,
                grown: now,
                actionable,
            },
        }
    }

    /// Whether the coordinator turn waits this tick. It starts now when the
    /// window is off, when anything needing the coordinator is not a recorded
    /// executor return (user text, executor questions, other Lab input), when
    /// only progress fills the window, when the batch is full, when no other
    /// Run of this conversation is starting or in a turn, after the quiet gap
    /// with no new return, or once the batch has waited its longest hold.
    pub(crate) fn holds_returns(
        &self,
        gather: &ReturnGather,
        actionable: &[&ChatMessage],
    ) -> Result<bool, E> {
        let quiet = self.return_gather_seconds()?;
        if quiet == 0
            || gather.actionable == 0
            || gather.actionable >= crate::wake::ACTIONABLE_BATCH
        {
            return Ok(false);
        }
        let quiet = Duration::from_secs(u64::from(quiet));
        if gather.grown.elapsed() >= quiet || gather.opened.elapsed() >= quiet * GATHER_CAP_FACTOR {
            return Ok(false);
        }
        for message in actionable {
            if !self.is_return(message)? {
                return Ok(false);
            }
        }
        // A Run that just submitted is still in its own native turn.
        let returned = actionable
            .iter()
            .filter_map(|message| message.run_id.as_deref())
            .collect::<BTreeSet<_>>();
        Ok(self.channels.values().any(|channel| {
            channel.occupies_slot()
                && channel
                    .worker
                    .as_ref()
                    .is_some_and(|worker| !returned.contains(worker.run_id.as_str()))
        }))
    }

    /// An executor's recorded feedback, in the shape `collect_feedback` writes.
    fn is_return(&self, message: &ChatMessage) -> Result<bool, E> {
        let Some(source) = message.source_outbox else {
            return Ok(false);
        };
        if message.author != MessageAuthor::Lab || message.kind != MessageKind::Status {
            return Ok(false);
        }
        Ok(self
            .application
            .outbox(source)
            .map_err(app_error)?
            .message
            .kind
            == prismlab_application::MessageKind::Feedback)
    }
}
