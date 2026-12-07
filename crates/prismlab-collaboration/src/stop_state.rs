//! Stop requests and confirmed termination are separate observations.

use crate::{
    CollaborationError as E, ControlBinding, ControlScope, ProjectController, WorkerAssignment,
};
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize)]
pub struct RunStopState {
    /// stopping: native termination is pending; reconcile: the close failed
    /// or exceeded its bound and requires a user's process/effects check.
    pub state: &'static str,
    pub session_id: String,
    pub attempt_id: String,
    pub turn_id: Option<String>,
}

impl ProjectController {
    pub(crate) fn cold_stop_bindings(
        &self,
        scope: &ControlScope,
    ) -> Result<Vec<ControlBinding>, E> {
        let selected = |worker: Option<&WorkerAssignment>| match scope {
            ControlScope::Project => true,
            ControlScope::Coordinator => worker.is_none(),
            ControlScope::Run { task_id, run_id } => {
                worker.is_some_and(|worker| &worker.task_id == task_id && &worker.run_id == run_id)
            }
        };
        let state = self.state()?;
        let mut bindings = vec![];
        for (session, marker) in state.parked_sessions {
            if selected(Some(&marker.worker)) {
                bindings.push(ControlBinding {
                    session_id: session,
                    attempt_id: marker.attempt_id,
                    turn_id: None,
                });
            }
        }
        for (session, row) in state.session_resume_retries {
            if !selected(row.worker.as_ref()) {
                continue;
            }
            bindings.push(ControlBinding {
                session_id: session.clone(),
                attempt_id: row.failed_attempt_id,
                turn_id: None,
            });
            if let Some(attempt) = row.started_attempt_id {
                bindings.push(ControlBinding {
                    session_id: session,
                    attempt_id: attempt,
                    turn_id: None,
                });
            }
        }
        for (session, pending) in &self.unconfirmed_startups {
            if selected(pending.worker.as_ref()) {
                bindings.push(ControlBinding {
                    session_id: session.clone(),
                    attempt_id: pending.attempt_id.clone(),
                    turn_id: None,
                });
            }
        }
        Ok(bindings)
    }

    pub fn run_stop_states(&self) -> BTreeMap<String, RunStopState> {
        let mut states: BTreeMap<_, _> = self
            .channels
            .values()
            .filter(|channel| !channel.closed && channel.stop_requested)
            .filter_map(|channel| {
                let worker = channel.worker.as_ref()?;
                Some((
                    worker.run_id.clone(),
                    RunStopState {
                        state: if channel.failed {
                            "reconcile"
                        } else {
                            "stopping"
                        },
                        session_id: channel.context.session_id.clone(),
                        attempt_id: channel.context.attempt_id.clone(),
                        turn_id: channel.turn.clone(),
                    },
                ))
            })
            .collect();
        for (session, pending) in &self.unconfirmed_startups {
            if let Some(worker) = &pending.worker {
                states.insert(
                    worker.run_id.clone(),
                    RunStopState {
                        state: "reconcile",
                        session_id: session.clone(),
                        attempt_id: pending.attempt_id.clone(),
                        turn_id: None,
                    },
                );
            }
        }
        states
    }

    pub fn native_retry_views(&self) -> BTreeMap<String, prismlab_host::NativeRetryProgress> {
        self.channels
            .values()
            .filter(|channel| !channel.closed && channel.turn.is_some())
            .filter_map(|channel| {
                Some((
                    channel.worker.as_ref()?.run_id.clone(),
                    channel.channel.retry_progress()?,
                ))
            })
            .collect()
    }

    pub fn coordinator_native_retry(&self) -> Option<prismlab_host::NativeRetryProgress> {
        self.channels
            .values()
            .find(|channel| channel.worker.is_none() && !channel.closed && channel.turn.is_some())
            .and_then(|channel| channel.channel.retry_progress())
    }

    pub fn coordinator_queue_reason(&self) -> Result<Option<&'static str>, E> {
        let state = self.state()?;
        let Some(coordinator) = state.coordinator else {
            return Ok(None);
        };
        let process = coordinator
            .session_id
            .as_ref()
            .is_none_or(|id| self.channels.get(id).is_none_or(|channel| channel.closed));
        if coordinator.session_id.as_ref().is_some_and(|id| {
            self.channels
                .get(id)
                .is_some_and(|channel| channel.turn.is_some() && !channel.closed)
        }) {
            return Ok(None);
        }
        if let Some(reason) = self.usage_reservation_reason(&coordinator.instance_id, None)? {
            return Ok(Some(reason));
        }
        if let Some(reason) = self.coordinator_retry_hold(&coordinator.instance_id)? {
            return Ok(Some(reason));
        }
        let instance = coordinator
            .session_id
            .as_ref()
            .and_then(|session| self.channels.get(session))
            .filter(|channel| !channel.closed)
            .map(|channel| channel.context.instance.clone())
            .map_or_else(
                || self.worker_admission_instance(&coordinator.instance_id, None),
                Ok,
            )?;
        self.admission_reason(&instance, process, true)
    }
}
