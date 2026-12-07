//! Freeze the existing native owner behind a read-only resource observation.
//! Cloning this capability is cheap; the caller samples after leaving the actor
//! and checks the same session/attempt/owner again before publishing current data.

use prismlab_application::SessionAttemptState;
use prismlab_domain::TaskId;
use prismlab_runtime::process::OwnedProcessView;
use serde::Serialize;

use crate::{CollaborationError as E, MessageAuthor, ProjectController, app_error};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProcessResourceScope {
    Coordinator,
    Run { task_id: String, run_id: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessResourceBindingState {
    Observing,
    Starting,
    Stopping,
    NeedsReconciliation,
    NotSelected,
    NotStarted,
    NotObserved,
    NotRunning,
    Ended,
    Withdrawn,
    IdentityUnavailable,
    Unavailable,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessResourceBinding {
    pub project_id: String,
    pub conversation_id: String,
    pub scope: ProcessResourceScope,
    pub state: ProcessResourceBindingState,
    pub instance_id: Option<String>,
    pub session_id: Option<String>,
    pub attempt_id: Option<String>,
    #[serde(skip)]
    pub owned: Option<OwnedProcessView>,
}

impl ProcessResourceBinding {
    /// Scope and the actual native owner must still match. A matching PID or
    /// instance label cannot authorize values from a retired/new attempt.
    pub fn same_owner(&self, other: &Self) -> bool {
        self.project_id == other.project_id
            && self.conversation_id == other.conversation_id
            && self.scope == other.scope
            && self.instance_id == other.instance_id
            && self.session_id == other.session_id
            && self.attempt_id == other.attempt_id
            && match (&self.owned, &other.owned) {
                (Some(left), Some(right)) => left.same_owner(right),
                (None, None) => true,
                _ => false,
            }
    }
}

impl ProjectController {
    pub fn process_resource_binding(
        &self,
        scope: ProcessResourceScope,
    ) -> Result<ProcessResourceBinding, E> {
        let mut binding = ProcessResourceBinding {
            project_id: self.registration.project_id.clone(),
            conversation_id: self.conversation_registration.conversation_id.clone(),
            scope,
            state: ProcessResourceBindingState::NotObserved,
            instance_id: None,
            session_id: None,
            attempt_id: None,
            owned: None,
        };
        let state = self.state()?;
        let session = match &binding.scope {
            ProcessResourceScope::Coordinator => {
                let Some(coordinator) = state.coordinator else {
                    binding.state = ProcessResourceBindingState::NotSelected;
                    return Ok(binding);
                };
                binding.instance_id = Some(coordinator.instance_id);
                let Some(session) = coordinator.session_id else {
                    binding.state = ProcessResourceBindingState::NotStarted;
                    return Ok(binding);
                };
                session
            }
            ProcessResourceScope::Run { task_id, run_id } => {
                let task = TaskId::new(task_id.clone()).map_err(|_| E::InvalidInput)?;
                let detail = self.application.task(&task).map_err(app_error)?;
                if detail.task.project_id().as_str() != self.registration.project_id {
                    return Err(E::Forbidden);
                }
                let run = detail
                    .task
                    .runs()
                    .iter()
                    .find(|run| run.id.as_str() == run_id)
                    .ok_or(E::NotFound)?;
                binding.instance_id = Some(run.instance_id.as_str().to_owned());
                if run.withdrawal.is_some() {
                    binding.state = ProcessResourceBindingState::Withdrawn;
                    return Ok(binding);
                }
                if run.exit.is_some() {
                    binding.state = ProcessResourceBindingState::Ended;
                    return Ok(binding);
                }
                let candidates = self
                    .channels
                    .iter()
                    .filter(|(_, active)| {
                        !active.closed
                            && active.worker.as_ref().is_some_and(|worker| {
                                worker.task_id == *task_id
                                    && worker.run_id == *run_id
                                    && worker.instance_id == run.instance_id.as_str()
                            })
                    })
                    .map(|(session, _)| session.clone())
                    .collect::<Vec<_>>();
                if candidates.len() > 1 {
                    binding.state = ProcessResourceBindingState::IdentityUnavailable;
                    return Ok(binding);
                }
                let Some(session) = candidates.into_iter().next() else {
                    return Ok(binding);
                };
                session
            }
        };
        let record = self.application.session(&session).map_err(app_error)?;
        let attempt = record.current_attempt();
        binding.session_id = Some(session.clone());
        binding.attempt_id = Some(attempt.id.clone());
        if record.intent.project != self.registration.project_id
            || Some(&record.intent.instance) != binding.instance_id.as_ref()
        {
            binding.state = ProcessResourceBindingState::IdentityUnavailable;
            return Ok(binding);
        }
        if let ProcessResourceScope::Run { task_id, run_id } = &binding.scope
            && attempt
                .run_binding
                .as_ref()
                .is_none_or(|run| run.task != *task_id || run.run != *run_id)
        {
            binding.state = ProcessResourceBindingState::IdentityUnavailable;
            return Ok(binding);
        }
        if attempt.state == SessionAttemptState::Closed {
            binding.state = ProcessResourceBindingState::NotRunning;
            return Ok(binding);
        }
        let Some(active) = self.channels.get(&session) else {
            return Ok(binding);
        };
        let role_matches = match &binding.scope {
            ProcessResourceScope::Coordinator => {
                active.role == MessageAuthor::Coordinator && active.worker.is_none()
            }
            ProcessResourceScope::Run { task_id, run_id } => active
                .worker
                .as_ref()
                .is_some_and(|worker| worker.task_id == *task_id && worker.run_id == *run_id),
        };
        if active.context.session_id != session
            || active.context.attempt_id != attempt.id
            || active.context.project.project_id != self.registration.project_id
            || Some(&active.context.instance.instance_id) != binding.instance_id.as_ref()
            || !role_matches
        {
            binding.state = ProcessResourceBindingState::IdentityUnavailable;
            return Ok(binding);
        }
        if active.closed {
            binding.state = ProcessResourceBindingState::NotRunning;
            return Ok(binding);
        }
        let Some(owned) = active.channel.owned_process() else {
            binding.state = ProcessResourceBindingState::Unavailable;
            return Ok(binding);
        };
        if !owned.is_live() {
            binding.state = ProcessResourceBindingState::NotRunning;
            return Ok(binding);
        }
        binding.state = if active.stopping() || active.closing {
            ProcessResourceBindingState::Stopping
        } else if active.failed || attempt.state == SessionAttemptState::Reconcile {
            ProcessResourceBindingState::NeedsReconciliation
        } else if !active.ready {
            ProcessResourceBindingState::Starting
        } else {
            ProcessResourceBindingState::Observing
        };
        binding.owned = Some(owned);
        Ok(binding)
    }
}
