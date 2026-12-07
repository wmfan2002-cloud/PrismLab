//! Read-only public native background facts. The existing attempt observation
//! owns their persistence; no job is launched, stopped or given a new slot.

use prismlab_host::{NativeBackgroundStatus, NativeBackgroundUpdate};
use serde::{Deserialize, Serialize};

use crate::{
    CollaborationError as E, ConversationStore, MessageAuthor, ProcessResourceScope,
    ProjectController, app_error,
};

const TASK_LIMIT: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeBackgroundTask {
    pub native_task_id: String,
    pub status: NativeBackgroundStatus,
    pub task_type: Option<String>,
    pub tool_use_id: Option<String>,
    pub started_at_ms: Option<u64>,
    pub observed_at_ms: Option<u64>,
    pub ended_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeBackgroundEvidence {
    pub incomplete: bool,
    pub tasks: Vec<NativeBackgroundTask>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NativeBackgroundAttempt {
    pub attempt_id: String,
    pub session_id: String,
    pub instance_id: String,
    pub observation_current: bool,
    pub evidence: Option<NativeBackgroundEvidence>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NativeBackgroundView {
    pub project_id: String,
    pub conversation_id: String,
    pub scope: ProcessResourceScope,
    pub source: Option<&'static str>,
    pub coverage: &'static str,
    pub attempts: Vec<NativeBackgroundAttempt>,
}

impl ConversationStore {
    pub(crate) fn record_native_background(
        &mut self,
        attempt: &str,
        mut update: NativeBackgroundUpdate,
        now: Option<u64>,
    ) -> Result<bool, E> {
        let mut redactor = crate::activity::Redactor::default();
        if update.task.as_ref().is_some_and(|task| {
            [
                Some(task.native_task_id.as_str()),
                task.task_type.as_deref(),
                task.tool_use_id.as_deref(),
            ]
            .into_iter()
            .flatten()
            .any(|value| redactor.line(value) != value)
        }) {
            update.task = None;
            update.incomplete = true;
        }
        self.update_tool_evidence(attempt, |evidence| {
            let background = evidence.background.get_or_insert_with(Default::default);
            let previous = background.clone();
            background.incomplete |= update.incomplete;
            if let Some(task) = update.task {
                if let Some(saved) = background
                    .tasks
                    .iter_mut()
                    .find(|saved| saved.native_task_id == task.native_task_id)
                {
                    // A delayed progress push cannot reopen a settled job.
                    if !saved.status.is_terminal() {
                        saved.status = task.status;
                        saved.task_type = saved.task_type.clone().or(task.task_type);
                        saved.tool_use_id = saved.tool_use_id.clone().or(task.tool_use_id);
                        if task.started && saved.started_at_ms.is_none() {
                            saved.started_at_ms = now;
                        }
                        saved.observed_at_ms = now;
                        if task.status.is_terminal() {
                            saved.ended_at_ms = now;
                        }
                    }
                } else if background.tasks.len() < TASK_LIMIT {
                    background.tasks.push(NativeBackgroundTask {
                        native_task_id: task.native_task_id,
                        status: task.status,
                        task_type: task.task_type,
                        tool_use_id: task.tool_use_id,
                        started_at_ms: task.started.then_some(now).flatten(),
                        observed_at_ms: now,
                        ended_at_ms: task.status.is_terminal().then_some(now).flatten(),
                    });
                } else {
                    background.incomplete = true;
                }
            }
            *background != previous
        })
    }
}

impl ProjectController {
    pub fn native_background(
        &self,
        scope: ProcessResourceScope,
    ) -> Result<NativeBackgroundView, E> {
        let mut result = NativeBackgroundView {
            project_id: self.registration.project_id.clone(),
            conversation_id: self.conversation_registration.conversation_id.clone(),
            scope,
            source: None,
            coverage: "reported_only",
            attempts: vec![],
        };
        match &result.scope {
            ProcessResourceScope::Coordinator => {
                let state = self.state()?;
                if let Some(coordinator) = state.coordinator
                    && let Some(session) = coordinator.session_id
                {
                    let record = self.application.session(&session).map_err(app_error)?;
                    if record.intent.project != self.registration.project_id
                        || record.intent.instance != coordinator.instance_id
                    {
                        return Err(E::CorruptStore);
                    }
                    let id = &record.current_attempt().id;
                    let observation = self.conversation.attempt_observation(id)?;
                    result.attempts.push(NativeBackgroundAttempt {
                        attempt_id: id.clone(),
                        session_id: session.clone(),
                        instance_id: coordinator.instance_id,
                        observation_current: self.background_attempt_current(&session, id, None),
                        evidence: observation
                            .and_then(|item| item.tool_evidence)
                            .and_then(|item| item.background),
                    });
                }
            }
            ProcessResourceScope::Run { task_id, run_id } => {
                let task =
                    prismlab_domain::TaskId::new(task_id.clone()).map_err(|_| E::InvalidInput)?;
                let view = self.application.task(&task).map_err(app_error)?;
                if view.task.project_id().as_str() != self.registration.project_id {
                    return Err(E::Forbidden);
                }
                let run = view
                    .task
                    .runs()
                    .iter()
                    .find(|item| item.id.as_str() == run_id)
                    .ok_or(E::NotFound)?;
                if let Some(evidence) = self.conversation.run_tool_evidence(task_id, run_id)? {
                    for item in evidence.attempts {
                        result.attempts.push(NativeBackgroundAttempt {
                            observation_current: self.background_attempt_current(
                                &item.session_id,
                                &item.attempt_id,
                                Some((task_id, run_id)),
                            ),
                            attempt_id: item.attempt_id,
                            session_id: item.session_id,
                            instance_id: run.instance_id.as_str().to_owned(),
                            evidence: item.evidence.background,
                        });
                    }
                }
            }
        }
        if result.attempts.iter().any(|item| item.evidence.is_some()) {
            result.source = Some("claude_task_lifecycle");
        }
        Ok(result)
    }

    fn background_attempt_current(
        &self,
        session: &str,
        attempt: &str,
        run: Option<(&str, &str)>,
    ) -> bool {
        self.channels.get(session).is_some_and(|active| {
            active.confirmed
                && !active.closed
                && !active.failed
                && !active.closing
                && !active.stopping()
                && active.context.session_id == session
                && active.context.attempt_id == attempt
                && self.application.session(session).is_ok_and(|record| {
                    record.intent.project == self.registration.project_id
                        && record.intent.instance == active.context.instance.instance_id
                        && record.current_attempt().id == attempt
                        && record.current_attempt().state
                            == prismlab_application::SessionAttemptState::Active
                })
                && match (run, &active.worker) {
                    (Some((task, run)), Some(worker)) => {
                        worker.task_id == task && worker.run_id == run
                    }
                    (None, None) => active.role == MessageAuthor::Coordinator,
                    _ => false,
                }
        })
    }
}
