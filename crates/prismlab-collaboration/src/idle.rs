//! Reclaim safe idle native processes under capacity pressure, retaining the
//! Lab Run and exact registered native session for on-demand cold restoration.

use crate::{CollaborationError as E, *};
use prismlab_application::{Exit, FactKind, SessionAttemptState};
use prismlab_domain::{TaskControl, TaskId};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::time::Duration;

const PARK_AFTER_IDLE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParkedSession {
    pub worker: WorkerAssignment,
    pub attempt_id: String,
    pub parked_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct IdleProcessCandidate {
    pub session_id: String,
    pub instance_id: String,
    pub run_id: String,
    pub idle_for_ms: u64,
}

impl ProjectController {
    pub fn run_is_parked(&self, run: &str) -> Result<bool, E> {
        for (session, parked) in self.state()?.parked_sessions {
            if parked.worker.run_id != run {
                continue;
            }
            let record = self.application.session(&session).map_err(app_error)?;
            return Ok(record.current_attempt().id == parked.attempt_id
                && record.current_attempt().state == SessionAttemptState::Closed);
        }
        Ok(false)
    }

    pub fn idle_process_candidates(&self) -> Result<Vec<IdleProcessCandidate>, E> {
        let state = self.state()?;
        let mut candidates = vec![];
        for (id, active) in &self.channels {
            if !active.parkable_transport()
                || !self.factory.parks_idle(&active.context.instance)
                || self.restart_barrier(id)?
                || state.restart_markers.values().any(|marker| {
                    marker.targets.iter().any(|target| {
                        target.session_id == *id && target.attempt_id == active.context.attempt_id
                    })
                })
            {
                continue;
            }
            let worker = active.worker.as_ref().ok_or(E::CorruptStore)?;
            let task = self
                .application
                .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?
                .task;
            if task.control() == TaskControl::Cancelled
                || task
                    .runs()
                    .iter()
                    .find(|run| run.id.as_str() == worker.run_id)
                    .is_none_or(|run| !run.is_live() || run.review_closed)
            {
                continue;
            }
            let submitted = task
                .submissions()
                .iter()
                .any(|s| s.run_id.as_str() == worker.run_id && s.revision.get() == worker.revision);
            if !submitted
                && active
                    .idle_since
                    .is_none_or(|at| at.elapsed() < PARK_AFTER_IDLE)
            {
                continue;
            }
            if self.executor_retry_waiting(&worker.run_id)? || self.parked_input_waiting(worker)? {
                continue;
            }
            if state.approvals.values().any(|approval| {
                approval.payload["session"] == id.as_str()
                    && (approval_requires_user(approval)
                        || matches!(
                            approval.payload["response_delivery"].as_str(),
                            Some("queued" | "reconcile")
                        ))
            }) || state.questions.values().any(|question| {
                question.answer.is_none()
                    && question.closed_reason.is_none()
                    && question
                        .native
                        .as_ref()
                        .is_some_and(|native| native.binding.session_id == *id)
            }) {
                continue;
            }
            let record = self.application.session(id).map_err(app_error)?;
            let Some(native) = &record.native_session_id else {
                continue;
            };
            if record.current_attempt().id != active.context.attempt_id
                || record.current_attempt().state != SessionAttemptState::Active
            {
                continue;
            }
            let (instance, _, _, frozen) =
                self.worker_configuration(&worker.instance_id, Some(worker))?;
            let profile = if let Some(set) = &frozen {
                record.intent.private_state_dir
                    == crate::engine::pinned_profile_directory(
                        &self.runtime_registration(),
                        &instance,
                        Some(set),
                    )
            } else {
                self.session_root_compatible(&state, &record.intent.private_state_dir, &instance)
            };
            if !profile
                || !self.exact_resume(&instance)
                || self
                    .factory
                    .check_resume_model(
                        &instance,
                        &record.intent.private_state_dir,
                        id,
                        native,
                        &self.registration.workspace,
                    )
                    .is_err()
            {
                continue;
            }
            candidates.push((
                submitted,
                IdleProcessCandidate {
                    session_id: id.clone(),
                    instance_id: worker.instance_id.clone(),
                    run_id: worker.run_id.clone(),
                    idle_for_ms: active
                        .idle_since
                        .map_or(0, |at| at.elapsed().as_millis() as u64),
                },
            ));
        }
        candidates.sort_by_key(|(submitted, candidate)| {
            (
                Reverse(*submitted),
                Reverse(candidate.idle_for_ms),
                candidate.session_id.clone(),
            )
        });
        Ok(candidates
            .into_iter()
            .map(|(_, candidate)| candidate)
            .collect())
    }

    /// The service may choose an LRU candidate across conversations when its
    /// user-set process cap is reached. Eligibility is rechecked under the owner.
    pub fn park_idle_process(&mut self, session: &str) -> Result<bool, E> {
        if !self
            .idle_process_candidates()?
            .iter()
            .any(|candidate| candidate.session_id == session)
        {
            return Ok(false);
        }
        self.channels.get_mut(session).ok_or(E::NotFound)?.parking = true;
        let _ = self.close_channel(session)?;
        Ok(true)
    }

    pub(crate) fn park_idle_executor(&mut self) -> Result<bool, E> {
        let Some(candidate) = self.idle_process_candidates()?.into_iter().next() else {
            return Ok(false);
        };
        self.park_idle_process(&candidate.session_id)
    }

    pub(crate) fn persist_parked_session(&mut self, session: &str) -> Result<(), E> {
        let active = self.channels.get(session).ok_or(E::NotFound)?;
        if !active.parking {
            return Ok(());
        }
        let mut worker = active.worker.clone().ok_or(E::CorruptStore)?;
        worker.session_id = Some(session.into());
        let attempt = active.context.attempt_id.clone();
        let marker = ParkedSession {
            worker: worker.clone(),
            attempt_id: attempt.clone(),
            parked_at_ms: crate::materials::now_ms()?,
        };
        self.conversation.decide(
            &format!("{attempt}-parked"),
            None,
            &(session, &attempt),
            |state| {
                state.parked_sessions.insert(session.into(), marker);
                Ok(())
            },
        )?;
        self.conversation.append(ChatMessage {
            id: format!("{attempt}-parked-note"), sequence: 0, author: MessageAuthor::Lab,
            instance_id: Some(worker.instance_id), task_id: Some(worker.task_id), run_id: Some(worker.run_id),
            kind: crate::MessageKind::Status,
            text: "空闲进程已暂时收起以腾出会话位；原生会话、任务和待答信息保留。收到消息或获准修订后，Lab 自动续连登记的同一会话。".into(),
            delivery: MessageDelivery::Processed, turn_id: None, recipient: None, source_outbox: None, target_run: None,
        })?;
        Ok(())
    }

    fn remove_parked(&mut self, session: &str, attempt: &str) -> Result<(), E> {
        self.conversation.decide(
            &format!("{attempt}-unparked"),
            None,
            &(session, attempt),
            |state| {
                if state
                    .parked_sessions
                    .get(session)
                    .is_some_and(|parked| parked.attempt_id == attempt)
                {
                    state.parked_sessions.remove(session);
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    pub(crate) fn parked_input_waiting(&self, worker: &WorkerAssignment) -> Result<bool, E> {
        if !self
            .eligible_inputs(&worker.instance_id, Some(&worker.run_id))?
            .is_empty()
        {
            return Ok(true);
        }
        Ok(self.revision_input_for(worker)?.is_some())
    }

    pub(crate) fn finish_stopped_parked_sessions(&mut self) -> Result<(), E> {
        let state = self.state()?;
        for (session, marker) in state.parked_sessions {
            if let Some((command, _)) = state.scoped_controls.iter().find(|(_, bindings)| {
                bindings.iter().any(|binding| {
                    binding.session_id == session && binding.attempt_id == marker.attempt_id
                })
            }) {
                self.stop_parked_run(command, &marker.worker.task_id, &marker.worker.run_id)?;
            }
        }
        Ok(())
    }

    pub(crate) fn resume_parked_sessions(&mut self) -> Result<(), E> {
        self.finish_stopped_parked_sessions()?;
        let mut parked = self
            .state()?
            .parked_sessions
            .into_iter()
            .map(|(session, marker)| {
                let order = self
                    .conversation
                    .queued_input_key(&marker.worker.instance_id, &marker.worker.run_id)?
                    .unwrap_or((false, u64::MAX));
                Ok((Reverse(order.0), order.1, session, marker))
            })
            .collect::<Result<Vec<_>, E>>()?;
        parked.sort_by(|a, b| (&a.0, a.1, &a.2).cmp(&(&b.0, b.1, &b.2)));
        for (_, _, session, marker) in parked {
            if !self.execution_permitted()? {
                break;
            }
            if self
                .channels
                .get(&session)
                .is_some_and(|active| !active.closed)
            {
                continue;
            }
            let record = self.application.session(&session).map_err(app_error)?;
            if record.current_attempt().id != marker.attempt_id
                || record.current_attempt().state != SessionAttemptState::Closed
            {
                self.remove_parked(&session, &marker.attempt_id)?;
                continue;
            }
            let view = self
                .application
                .task(&TaskId::new(&marker.worker.task_id).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?;
            if view
                .task
                .runs()
                .iter()
                .find(|run| run.id.as_str() == marker.worker.run_id)
                .is_none_or(|run| !run.is_live() || run.review_closed)
            {
                self.remove_parked(&session, &marker.attempt_id)?;
                continue;
            }
            if view.task.control() == TaskControl::Cancelled {
                self.stop_parked_run(
                    &format!("{}-cancelled", marker.attempt_id),
                    &marker.worker.task_id,
                    &marker.worker.run_id,
                )?;
                continue;
            }
            if view.task.control() != TaskControl::Active
                || !self.parked_input_waiting(&marker.worker)?
            {
                continue;
            }
            let mut worker = marker.worker.clone();
            if let Some((revision, authorization, _)) = self.revision_input_for(&worker)? {
                worker.revision = revision;
                worker.authorization_id = authorization;
            }
            if view.task.current_revision().number.get() != worker.revision {
                self.held_wakes
                    .insert(worker.run_id.clone(), "revision_authorization");
                continue;
            }
            if let Some(reason) = self.worker_input_hold(&worker)? {
                self.held_wakes.insert(worker.run_id.clone(), reason);
                self.note_member_worker_hold(&worker, reason)?;
                continue;
            }
            let user = self
                .conversation
                .queued_input_key(&worker.instance_id, &worker.run_id)?
                .is_some_and(|(user, _)| user);
            if self.executor_slots_used() >= self.executor_slot_limit(user)? {
                self.held_wakes
                    .insert(worker.run_id.clone(), "input_parallel_limit");
                continue;
            }
            let instance = self.worker_admission_instance(&worker.instance_id, Some(&worker))?;
            if let Some(reason) = self.prepare_process_capacity(&instance, true)? {
                self.held_wakes.insert(worker.run_id.clone(), reason);
                continue;
            }
            match self.resume_channel(&session, Some(worker.clone()), false) {
                Ok(()) => {
                    self.remove_parked(&session, &marker.attempt_id)?;
                    let attempt = self
                        .channels
                        .get(&session)
                        .ok_or(E::NotFound)?
                        .context
                        .attempt_id
                        .clone();
                    self.conversation.append(ChatMessage {
                        id: format!("{attempt}-cold-resumed"),
                        sequence: 0,
                        author: MessageAuthor::Lab,
                        instance_id: Some(worker.instance_id),
                        task_id: Some(worker.task_id),
                        run_id: Some(worker.run_id),
                        kind: crate::MessageKind::Status,
                        text: "正在续连登记的同一原生会话；原生确认后投递已保存输入。".into(),
                        delivery: MessageDelivery::Processed,
                        turn_id: None,
                        recipient: None,
                        source_outbox: None,
                        target_run: None,
                    })?;
                }
                Err(error) if error.independent_review_hold_reason().is_some() => {
                    self.note_member_worker_hold(&worker, error.code())?;
                }
                Err(E::MemberAssignmentRequired) => {
                    self.note_member_worker_hold(&worker, "member_assignment")?;
                }
                Err(E::MemberAssignmentSourcePending) => {
                    self.note_member_worker_hold(&worker, "member_source_pending")?;
                }
                Err(E::Busy) => {
                    self.held_wakes.insert(
                        worker.run_id.clone(),
                        self.admission_reason(&instance, true, true)?
                            .unwrap_or_else(|| self.session_capacity_reason()),
                    );
                }
                Err(error @ (E::Storage | E::CorruptStore)) => return Err(error),
                Err(error) => {
                    self.remove_parked(&session, &marker.attempt_id)?;
                    self.failed_queued_resume(&session, &worker, error)?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn session_capacity_reason(&self) -> &'static str {
        if self
            .channels
            .values()
            .any(|channel| !channel.closed && channel.failed)
            || !self.unconfirmed_startups.is_empty()
        {
            "sessions_unconfirmed"
        } else {
            "sessions"
        }
    }

    /// Fallback under process capacity pressure when no idle worker supports
    /// cold parking: cleanly close one idle worker that has already formally
    /// submitted and awaits review, freeing a process slot without interrupting
    /// active work.
    fn reclaim_submitted_idle_executor(&mut self) -> Result<bool, E> {
        let state = self.state()?;
        let mut candidates = vec![];
        for (id, active) in &self.channels {
            if !active.parkable_transport() || self.restart_barrier(id)? {
                continue;
            }
            let Some(worker) = active.worker.as_ref() else {
                continue;
            };
            let task = self
                .application
                .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?
                .task;
            let submitted = task
                .submissions()
                .iter()
                .any(|s| s.run_id.as_str() == worker.run_id && s.revision.get() == worker.revision);
            if !submitted
                || self.executor_retry_waiting(&worker.run_id)?
                || self.parked_input_waiting(worker)?
                || state.approvals.values().any(|approval| {
                    approval.payload["session"] == id.as_str()
                        && (approval_requires_user(approval)
                            || matches!(
                                approval.payload["response_delivery"].as_str(),
                                Some("queued" | "reconcile")
                            ))
                })
                || state.questions.values().any(|question| {
                    question.run_id.as_deref() == Some(&worker.run_id)
                        && question.answer.is_none()
                        && question.closed_reason.is_none()
                })
            {
                continue;
            }
            candidates.push((
                active
                    .idle_since
                    .map_or(0, |at| at.elapsed().as_millis() as u64),
                id.clone(),
            ));
        }
        candidates.sort_by_key(|(idle_ms, id)| (Reverse(*idle_ms), id.clone()));
        let Some((_, session)) = candidates.into_iter().next() else {
            return Ok(false);
        };
        let _ = self.close_channel(&session)?;
        Ok(true)
    }

    /// Attempt one safe idle reclamation only where process capacity blocks
    /// this launch. The actual reservation remains atomic in the shared pool.
    pub(crate) fn prepare_process_capacity(
        &mut self,
        instance: &AgentInstance,
        work: bool,
    ) -> Result<Option<&'static str>, E> {
        if self.admission_reason(instance, true, work)? == Some("startup_queue") {
            return Ok(Some("startup_queue"));
        }
        if self.session_table_full() {
            if !self.park_idle_executor()? {
                let _ = self.reclaim_submitted_idle_executor()?;
            }
            if self.session_table_full() {
                return Ok(Some(self.session_capacity_reason()));
            }
        }
        if self.admission_reason(instance, true, work)? == Some("global_process_limit")
            && !self.park_idle_executor()?
        {
            let _ = self.reclaim_submitted_idle_executor()?;
        }
        self.admission_reason(instance, true, work)
    }

    pub(crate) fn stop_parked_run(
        &mut self,
        command: &str,
        task: &str,
        run: &str,
    ) -> Result<bool, E> {
        let Some((session, marker)) = self
            .state()?
            .parked_sessions
            .into_iter()
            .find(|(_, marker)| marker.worker.task_id == task && marker.worker.run_id == run)
        else {
            return Ok(false);
        };
        if self
            .channels
            .get(&session)
            .is_some_and(|active| !active.closed)
        {
            return Ok(false);
        }
        let record = self.application.session(&session).map_err(app_error)?;
        if record.current_attempt().id != marker.attempt_id {
            self.remove_parked(&session, &marker.attempt_id)?;
            return Ok(false);
        }
        if record.current_attempt().state != SessionAttemptState::Closed {
            return Err(E::InvalidTransition);
        }
        self.record_worker_fact(
            &marker.worker,
            &format!("{}-parked-stopped", marker.attempt_id),
            FactKind::Exited(Exit::Interrupted),
        )?;
        self.conversation.decide(
            &format!("{}-parked-stop-resolved", marker.attempt_id),
            None,
            &(command, task, run),
            |state| {
                if state
                    .parked_sessions
                    .get(&session)
                    .is_some_and(|parked| parked.attempt_id == marker.attempt_id)
                {
                    state.parked_sessions.remove(&session);
                }
                for question in state.questions.values_mut().filter(|q| {
                    q.task_id.as_deref() == Some(task)
                        && q.run_id.as_deref() == Some(run)
                        && q.answer.is_none()
                        && q.closed_reason.is_none()
                }) {
                    question.closed_reason =
                        Some("用户或主控已结束此运行；原问题保留在任务记录中。".into());
                }
                Ok(())
            },
        )?;
        Ok(true)
    }
}
