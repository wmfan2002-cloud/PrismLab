//! Same-session restoration after an explicitly retryable ACP load failure.
//! It shares the Lab's three continuation slots and never creates a Task,
//! Run, native identity or fictitious failed ChatTurn.

use crate::{
    CollaborationError as E,
    turn_errors::{RETRY_WAIT_PREFIX, TRANSIENT_RETRY_WAITS},
    *,
};
use prismlab_application::{Exit, FactKind, SessionAttemptState, SessionCommand};
use prismlab_domain::{TaskControl, TaskId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionResumeRetry {
    pub instance_id: String,
    pub worker: Option<WorkerAssignment>,
    pub failed_attempt_id: String,
    pub attempts: u8,
    pub due_ms: u64,
    pub started_attempt_id: Option<String>,
    #[serde(default)]
    pub summary_only: bool,
}

impl ProjectController {
    fn lead_resume_retry_attempts(
        &self,
        session: &str,
        instance: &str,
    ) -> Result<Option<usize>, E> {
        let Some(retry) = self
            .state()?
            .coordinator_retry
            .filter(|retry| retry.instance_id == instance && retry.session_id == session)
        else {
            return Ok(None);
        };
        // A resume can reuse a slot already reserved for a live Lab
        // continuation. Once that shared native+Lab budget is exhausted or
        // blocked, it cannot open a separate recovery retry loop.
        Ok(Some(
            if matches!(
                retry.phase,
                crate::CoordinatorRetryPhase::Exhausted | crate::CoordinatorRetryPhase::Blocked
            ) {
                TRANSIENT_RETRY_WAITS.len() + 1
            } else {
                usize::try_from(retry.attempts).unwrap_or(usize::MAX)
            },
        ))
    }

    pub(crate) fn arm_resume_retry(&mut self, session: &str, code: &str) -> Result<bool, E> {
        if code != "acp_resume_transient_failure" {
            return Ok(false);
        }
        let active = self.channels.get(session).ok_or(E::NotFound)?;
        if active.context.resume_native.is_none()
            || active.turn.is_some()
            || active.stop_requested
            || !self.exact_resume(&active.context.instance)
        {
            return Ok(false);
        }
        if self
            .conversation
            .latest_session_turn(session)?
            .map(|turn| self.conversation.turn(&turn))
            .transpose()?
            .is_some_and(|turn| turn.attempt_id == active.context.attempt_id)
        {
            return Ok(false);
        }
        let state = self.state()?;
        let previous = state.session_resume_retries.get(session);
        let lead_budget = if active.worker.is_none() {
            self.lead_resume_retry_attempts(session, &active.context.instance.instance_id)?
        } else {
            None
        };
        let attempts = if let Some(row) = previous {
            if row.failed_attempt_id == active.context.attempt_id {
                let active = self.channels.get_mut(session).ok_or(E::NotFound)?;
                active.failed = false;
                active.closing = true;
                return Ok(true);
            }
            row.attempts.saturating_add(1)
        } else if let Some(worker) = &active.worker {
            state
                .executor_retries
                .get(&worker.run_id)
                .filter(|row| row.session_id == session)
                .map_or(1, |row| {
                    if row.sent {
                        row.attempts.saturating_add(1)
                    } else {
                        row.attempts.max(1)
                    }
                })
        } else {
            lead_budget.map_or(1, |attempts| attempts.max(1) as u8)
        };
        if usize::from(attempts) > TRANSIENT_RETRY_WAITS.len() {
            let worker = active.worker.clone();
            let attempt = active.context.attempt_id.clone();
            self.remove_resume_retry(session, "已达到三次自动恢复上限")?;
            if let Some(worker) = &worker {
                self.notify_run_coordinator(format!("{attempt}-resume-retry-exhausted"),worker,format!("登记会话已自动恢复三次，原生仍报告瞬时失败（session_id={session}）。本次恢复没有投递任务输入，原 Run 和登记身份保留；请按恢复入口核对后决定继续。"))?;
            } else {
                self.record_problem("主控登记会话已自动恢复三次，原生仍报告瞬时失败；输入已保留，请按恢复入口处理。")?;
            }
            return Ok(false);
        }
        let attempt = active.context.attempt_id.clone();
        let lead_retry = active.worker.is_none() && lead_budget.is_some();
        let row = SessionResumeRetry {
            instance_id: active.context.instance.instance_id.clone(),
            worker: active.worker.clone(),
            failed_attempt_id: attempt.clone(),
            attempts,
            due_ms:
                crate::materials::now_ms()?.saturating_add(
                    TRANSIENT_RETRY_WAITS[usize::from(attempts) - 1].as_millis() as u64,
                ),
            started_attempt_id: None,
            summary_only: active.context.summary_only,
        };
        self.conversation.decide(
            &format!("{attempt}-resume-retry"),
            None,
            &(session, &row),
            |state| {
                state
                    .session_resume_retries
                    .insert(session.into(), row.clone());
                if lead_retry
                    && let Some(retry) = &mut state.coordinator_retry
                    && retry.session_id == session
                    && retry.instance_id == row.instance_id
                {
                    let restored_attempts = u32::from(row.attempts);
                    retry.resume_attempts = retry
                        .resume_attempts
                        .saturating_add(restored_attempts.saturating_sub(retry.attempts));
                    retry.attempts = retry.attempts.max(restored_attempts);
                }
                Ok(())
            },
        )?;
        let active = self.channels.get_mut(session).ok_or(E::NotFound)?;
        active.failed = false;
        active.closing = true;
        let recipient = if let Some(worker) = &row.worker {
            self.run_coordinator(&worker.task_id, &worker.run_id)?
        } else {
            Some(row.instance_id.clone())
        };
        self.conversation.append(ChatMessage {
            id:format!("{RETRY_WAIT_PREFIX}resume-{attempt}"),sequence:0,author:MessageAuthor::Lab,instance_id:Some(row.instance_id),
            task_id:row.worker.as_ref().map(|worker|worker.task_id.clone()),run_id:row.worker.as_ref().map(|worker|worker.run_id.clone()),kind:MessageKind::Status,
            text:format!("原生明确标记登记会话恢复失败为瞬时故障；Lab 先关闭本次失败进程，再等待 {} 秒恢复同一会话（第 {attempts}/3 次）。暂停、取消和预算限制照常生效。",TRANSIENT_RETRY_WAITS[usize::from(attempts)-1].as_secs()),
            delivery:if recipient.is_some(){MessageDelivery::Queued}else{MessageDelivery::Processed},turn_id:None,recipient,source_outbox:None,target_run:None,
        })?;
        Ok(true)
    }

    pub(crate) fn remove_resume_retry(&mut self, session: &str, reason: &str) -> Result<(), E> {
        let Some(row) = self.state()?.session_resume_retries.get(session).cloned() else {
            return Ok(());
        };
        self.conversation.decide(
            &format!("{}-resume-retry-end", row.failed_attempt_id),
            None,
            &(session, reason),
            |state| {
                state.session_resume_retries.remove(session);
                Ok(())
            },
        )?;
        Ok(())
    }

    /// Record the new attempt before native construction, so a failed write or
    /// constructor cannot leave a live restore behind an old backoff marker.
    pub(crate) fn resume_retry_started(
        &mut self,
        session: &str,
        previous: &str,
        attempt: &str,
        worker: Option<&WorkerAssignment>,
    ) -> Result<(), E> {
        if self
            .state()?
            .session_resume_retries
            .get(session)
            .is_none_or(|row| row.failed_attempt_id != previous)
        {
            return Ok(());
        }
        self.conversation.decide(
            &format!("{attempt}-resume-retry-started"),
            None,
            &(session, previous, attempt, worker),
            |state| {
                if let Some(retry) = state
                    .session_resume_retries
                    .get_mut(session)
                    .filter(|retry| retry.failed_attempt_id == previous)
                {
                    retry.started_attempt_id = Some(attempt.into());
                    retry.worker = worker.cloned();
                }
                for restart in state.restarts.values_mut().filter(|restart| {
                    restart.session_id.as_deref() == Some(session)
                        && restart.state == RestartState::Restarting
                }) {
                    restart.new_attempt_id = Some(attempt.into());
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    pub(crate) fn resume_retry_ready(&mut self, session: &str, attempt: &str) -> Result<(), E> {
        let Some(row) = self
            .state()?
            .session_resume_retries
            .get(session)
            .cloned()
            .filter(|row| row.started_attempt_id.as_deref() == Some(attempt))
        else {
            return Ok(());
        };
        let lead = row.worker.is_none()
            && self
                .lead_resume_retry_attempts(session, &row.instance_id)?
                .is_some();
        self.conversation.decide(
            &format!("{attempt}-resume-retry-ready"),
            None,
            &session,
            |state| {
                state.session_resume_retries.remove(session);
                if let Some(worker) = &row.worker
                    && let Some(retry) = state
                        .executor_retries
                        .get_mut(&worker.run_id)
                        .filter(|retry| retry.session_id == session)
                {
                    retry.attempts = retry.attempts.max(row.attempts);
                }
                if lead
                    && let Some(retry) = &mut state.coordinator_retry
                    && retry.session_id == session
                {
                    let restored_attempts = u32::from(row.attempts);
                    retry.resume_attempts = retry
                        .resume_attempts
                        .saturating_add(restored_attempts.saturating_sub(retry.attempts));
                    retry.attempts = retry.attempts.max(restored_attempts);
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    fn resume_retry_work_hold(&self, row: &SessionResumeRetry) -> Result<Option<&'static str>, E> {
        if self.state()?.control != LabControl::Active || self.shutdown_requested {
            return Ok(Some("paused"));
        }
        if !self.execution_permitted()? {
            return Ok(Some("budget"));
        }
        if let Some(worker) = &row.worker {
            let task = self
                .application
                .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?
                .task;
            if task.control() == TaskControl::Paused {
                return Ok(Some("paused"));
            }
            if let Some(reason) = self.worker_input_hold(worker)? {
                return Ok(Some(reason));
            }
            if task.current_revision().number.get() != worker.revision
                && self.revision_input_for(worker)?.is_none()
            {
                return Ok(Some("revision_authorization"));
            }
            let user = self
                .conversation
                .queued_input_key(&worker.instance_id, &worker.run_id)?
                .is_some_and(|(user, _)| user);
            if self.executor_slots_used() >= self.executor_slot_limit(user)? {
                return Ok(Some("input_parallel_limit"));
            }
        }
        let instance = self.worker_admission_instance(&row.instance_id, row.worker.as_ref())?;
        self.admission_reason(&instance, false, row.worker.is_some())
    }

    fn resume_retry_hold(&self, row: &SessionResumeRetry) -> Result<Option<&'static str>, E> {
        if let Some(reason) = self.resume_retry_work_hold(row)? {
            return Ok(Some(reason));
        }
        if self.session_table_full() {
            return Ok(Some(self.session_capacity_reason()));
        }
        let instance = self.worker_admission_instance(&row.instance_id, row.worker.as_ref())?;
        self.admission_reason(&instance, true, row.worker.is_some())
    }

    pub(crate) fn retry_session_resumes(&mut self) -> Result<(), E> {
        let now = crate::materials::now_ms()?;
        for (session, row) in self.state()?.session_resume_retries {
            let stopped_by = self
                .state()?
                .scoped_controls
                .into_iter()
                .find(|(_, bindings)| {
                    bindings.iter().any(|binding| {
                        binding.session_id == session
                            && (binding.attempt_id == row.failed_attempt_id
                                || row.started_attempt_id.as_ref() == Some(&binding.attempt_id))
                    })
                })
                .map(|(command, _)| command);
            if let Some(command) = stopped_by {
                let scope = row
                    .worker
                    .as_ref()
                    .map_or(ControlScope::Coordinator, |worker| ControlScope::Run {
                        task_id: worker.task_id.clone(),
                        run_id: worker.run_id.clone(),
                    });
                self.cancel_resume_retries(&command, &scope)?;
                continue;
            }
            if let Some(worker) = &row.worker {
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
                    self.cancel_resume_retries(
                        "resume-retry-cancelled",
                        &ControlScope::Run {
                            task_id: worker.task_id.clone(),
                            run_id: worker.run_id.clone(),
                        },
                    )?;
                    continue;
                }
            } else if self.state()?.coordinator.is_none_or(|coordinator| {
                coordinator.instance_id != row.instance_id
                    || coordinator.session_id.as_deref() != Some(session.as_str())
            }) {
                self.remove_resume_retry(&session, "主控绑定已改变")?;
                continue;
            }
            if row.started_attempt_id.is_some() {
                continue;
            }
            if self
                .channels
                .get(&session)
                .is_some_and(|channel| !channel.closed)
            {
                continue;
            }
            let record = self.application.session(&session).map_err(app_error)?;
            if record.current_attempt().id != row.failed_attempt_id {
                self.remove_resume_retry(&session, "已有其他获准恢复尝试")?;
                continue;
            }
            if record.current_attempt().state != SessionAttemptState::Closed || now < row.due_ms {
                continue;
            }
            let mut worker = row.worker.clone();
            if let Some(worker) = &mut worker
                && let Some((revision, authorization, _)) = self.revision_input_for(worker)?
            {
                worker.revision = revision;
                worker.authorization_id = authorization;
            }
            let mut resolved = row.clone();
            resolved.worker = worker.clone();
            if let Some(reason) = self.resume_retry_work_hold(&resolved)? {
                if let Some(worker) = &worker {
                    self.held_wakes.insert(worker.run_id.clone(), reason);
                    self.note_member_worker_hold(worker, reason)?;
                }
                continue;
            }
            let instance = self.worker_admission_instance(&row.instance_id, worker.as_ref())?;
            if let Some(reason) = self.prepare_process_capacity(&instance, worker.is_some())? {
                if let Some(worker) = &worker {
                    self.held_wakes.insert(worker.run_id.clone(), reason);
                }
                continue;
            }
            match self.resume_channel(&session, worker.clone(), row.summary_only) {
                Ok(()) => {}
                Err(error) if error.independent_review_hold_reason().is_some() => {
                    if let Some(worker) = &worker {
                        self.note_member_worker_hold(worker, error.code())?;
                    }
                }
                Err(E::MemberAssignmentRequired) => {
                    if let Some(worker) = &worker {
                        self.note_member_worker_hold(worker, "member_assignment")?;
                    }
                }
                Err(E::MemberAssignmentSourcePending) => {
                    if let Some(worker) = &worker {
                        self.note_member_worker_hold(worker, "member_source_pending")?;
                    }
                }
                Err(E::Busy) => {
                    if let Some(worker) = &worker {
                        self.held_wakes.insert(
                            worker.run_id.clone(),
                            self.admission_reason(&instance, true, true)?
                                .unwrap_or_else(|| self.session_capacity_reason()),
                        );
                    }
                }
                Err(error @ (E::Storage | E::CorruptStore)) => return Err(error),
                Err(error) => {
                    self.remove_resume_retry(&session, error.code())?;
                    if let Some(worker) = &worker {
                        self.failed_queued_resume(&session, worker, error)?;
                    } else {
                        self.record_problem(&format!("登记会话自动恢复已停止：{error}"))?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn cancel_resume_retries(
        &mut self,
        command: &str,
        scope: &ControlScope,
    ) -> Result<(), E> {
        for (session, row) in self.state()?.session_resume_retries {
            let selected = match scope {
                ControlScope::Project => true,
                ControlScope::Coordinator => row.worker.is_none(),
                ControlScope::Run { task_id, run_id } => row
                    .worker
                    .as_ref()
                    .is_some_and(|worker| &worker.task_id == task_id && &worker.run_id == run_id),
            };
            if !selected {
                continue;
            }
            let lead = row.worker.is_none()
                && self
                    .lead_resume_retry_attempts(&session, &row.instance_id)?
                    .is_some();
            if self
                .application
                .session(&session)
                .map_err(app_error)?
                .current_attempt()
                .state
                == SessionAttemptState::Closed
                && let Some(worker) = &row.worker
                && self
                    .application
                    .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
                    .map_err(app_error)?
                    .task
                    .runs()
                    .iter()
                    .any(|run| run.id.as_str() == worker.run_id && run.is_live())
            {
                self.record_worker_fact(
                    worker,
                    &format!("{}-resume-stopped", row.failed_attempt_id),
                    FactKind::Exited(Exit::Interrupted),
                )?;
            }
            self.conversation.decide(
                &format!("{}-resume-stop-resolved", row.failed_attempt_id),
                None,
                &(command, &session, scope),
                |state| {
                    if state
                        .session_resume_retries
                        .get(&session)
                        .is_some_and(|retry| retry.failed_attempt_id == row.failed_attempt_id)
                    {
                        state.session_resume_retries.remove(&session);
                    }
                    state.worker_resumes.remove(&session);
                    if lead {
                        state.coordinator_retry = None;
                    }
                    if let Some(worker) = &row.worker {
                        for question in state.questions.values_mut().filter(|question| {
                            question.task_id.as_deref() == Some(&worker.task_id)
                                && question.run_id.as_deref() == Some(&worker.run_id)
                                && question.answer.is_none()
                                && question.closed_reason.is_none()
                        }) {
                            question.closed_reason =
                                Some("用户或主控已停止此运行；原问题保留在任务记录中。".into());
                        }
                    }
                    Ok(())
                },
            )?;
            self.conversation.retire_coordinator_retry_notes()?;
        }
        Ok(())
    }

    /// A restored process that has received no new Lab input cannot end the
    /// original Run. Internal restart/early-exit states remain in structured
    /// recovery records without adding a scary coordinator chat row.
    pub(crate) fn resume_startup_exited(&mut self, session: &str) -> Result<bool, E> {
        let active = self.channels.get(session).ok_or(E::NotFound)?;
        if active.context.resume_native.is_none() || active.stop_requested || active.turn.is_some()
        {
            return Ok(false);
        }
        if self
            .conversation
            .latest_session_turn(session)?
            .map(|turn| self.conversation.turn(&turn))
            .transpose()?
            .is_some_and(|turn| turn.attempt_id == active.context.attempt_id)
        {
            return Ok(false);
        }
        let state = self.state()?;
        let attempt = active.context.attempt_id.clone();
        let failure = state
            .session_startup_failures
            .get(session)
            .filter(|failure| failure.attempt_id == attempt);
        let retry = state.session_resume_retries.get(session).filter(|row| {
            row.failed_attempt_id == attempt
                || row.started_attempt_id.as_deref() == Some(attempt.as_str())
        });
        if retry
            .is_some_and(|row| row.failed_attempt_id == attempt && row.started_attempt_id.is_none())
            && failure.is_some_and(|failure| failure.code == "acp_resume_transient_failure")
        {
            return Ok(true);
        }
        if active.confirmed && active.closing && failure.is_none() && retry.is_none() {
            return Ok(true);
        }
        let code = failure
            .map_or("native_resume_startup_exited", |failure| {
                failure.code.as_str()
            })
            .to_owned();
        let worker = active.worker.clone();
        self.record_resume_startup_failure(session, &attempt, &code, worker.as_ref(), false)?;
        Ok(true)
    }

    fn record_resume_startup_failure(
        &mut self,
        session: &str,
        attempt: &str,
        code: &str,
        worker: Option<&WorkerAssignment>,
        on_reopen: bool,
    ) -> Result<(), E> {
        let phase = if on_reopen {
            "resume-reopen"
        } else {
            "resume-exited"
        };
        let has_live_coordinator_work = if worker.is_none() && !on_reopen {
            let active = self.channels.get(session).ok_or(E::NotFound)?;
            active.turn.is_some()
                || !self
                    .coordinator_batch(
                        &active.context.instance.instance_id,
                        active.context.mode,
                        Some(active.context.summary_only),
                    )?
                    .1
                    .is_empty()
        } else {
            false
        };
        let clear_coordinator_failure = should_clear_coordinator_failure(
            worker.is_some(),
            on_reopen,
            has_live_coordinator_work,
            code,
        );
        self.session_command(
            format!("{attempt}-{phase}"),
            session,
            SessionCommand::MarkInterrupted {
                attempt: attempt.into(),
                reason: crate::diagnostics::startup_failure_message(code).into(),
            },
            false,
        )?;
        self.conversation.decide(
            &format!("{attempt}-{phase}-recorded"),
            None,
            &(session, attempt, code),
            |state| {
                let error = state
                    .session_startup_failures
                    .get(session)
                    .filter(|failure| failure.attempt_id == attempt && failure.code == code)
                    .and_then(|failure| failure.error.clone());
                if clear_coordinator_failure {
                    state.session_startup_failures.remove(session);
                } else {
                    state.session_startup_failures.insert(
                        session.into(),
                        SessionStartupFailure {
                            attempt_id: attempt.into(),
                            code: code.into(),
                            error,
                        },
                    );
                }
                if state
                    .session_resume_retries
                    .get(session)
                    .is_some_and(|row| {
                        row.failed_attempt_id == attempt
                            || row.started_attempt_id.as_deref() == Some(attempt)
                    })
                {
                    state.session_resume_retries.remove(session);
                }
                state.worker_resumes.remove(session);
                Ok(())
            },
        )?;
        let observed = if on_reopen {
            "Lab 重开时，本次恢复尚未确认就绪，新输入没有投递；"
        } else {
            "恢复进程已退出，本次没有投递新输入；"
        };
        let retained = if worker.is_some() {
            "原 Run 与登记会话保留，请按恢复入口核对。"
        } else {
            "登记会话和已保存输入保留，请按恢复入口核对。"
        };
        let text = format!(
            "{}{observed}{retained}",
            crate::diagnostics::startup_failure_message(code)
        );
        if let Some(worker) = worker {
            self.record_worker_fact(
                worker,
                &format!("{attempt}-{phase}-observed"),
                FactKind::Observation {
                    category: "native_resume_startup_failed".into(),
                    detail: text,
                },
            )?;
        } else if has_live_coordinator_work {
            self.status_message_once(session, &format!("{attempt}-startup-failure-notice"), &text)?;
        } else if !clear_coordinator_failure {
            self.conversation.append(ChatMessage {
                id: format!("{attempt}-{phase}-notice"),
                sequence: 0,
                author: MessageAuthor::Lab,
                instance_id: None,
                task_id: None,
                run_id: None,
                kind: MessageKind::Status,
                text,
                delivery: MessageDelivery::Processed,
                turn_id: None,
                recipient: None,
                source_outbox: None,
                target_run: None,
            })?;
        }
        Ok(())
    }

    pub(crate) fn reconcile_resume_retries_on_open(&mut self) -> Result<(), E> {
        for (session, row) in self.state()?.session_resume_retries {
            let Some(attempt) = &row.started_attempt_id else {
                continue;
            };
            let record = self.application.session(&session).map_err(app_error)?;
            if record.current_attempt().id != *attempt {
                self.remove_resume_retry(&session, "已有其他获准尝试")?;
                continue;
            }
            if record.current_attempt().state == SessionAttemptState::Active {
                self.resume_retry_ready(&session, attempt)?;
            } else {
                let code = self
                    .state()?
                    .session_startup_failures
                    .get(&session)
                    .filter(|failure| failure.attempt_id == *attempt)
                    .map_or("native_resume_startup_interrupted".into(), |failure| {
                        failure.code.clone()
                    });
                self.record_resume_startup_failure(
                    &session,
                    attempt,
                    &code,
                    row.worker.as_ref(),
                    true,
                )?;
            }
        }
        Ok(())
    }

    pub fn session_resume_retry_views(&self) -> Result<BTreeMap<String, Value>, E> {
        self.state()?.session_resume_retries.into_iter().map(|(session,row)| {
            let held = if row.started_attempt_id.is_none() {self.resume_retry_hold(&row)?} else {None};
            Ok((session,json!({"scope":"session_resume","source":"session_resume","attempt":row.attempts,"max":TRANSIENT_RETRY_WAITS.len(),"category":"upstream_transient","reason":"acp_resume_transient_failure","due_ms":row.due_ms,"sent":row.started_attempt_id.is_some(),"tools_ran":false,"held":held,"failed_attempt_id":row.failed_attempt_id,"instance_id":row.instance_id,"run_id":row.worker.as_ref().map(|worker|worker.run_id.as_str())})))
        }).collect()
    }
}

fn should_clear_coordinator_failure(
    has_worker: bool,
    on_reopen: bool,
    has_live_coordinator_work: bool,
    code: &str,
) -> bool {
    !has_worker
        && (on_reopen
            || (!has_live_coordinator_work
                && matches!(
                    code,
                    "native_resume_startup_exited" | "native_resume_startup_interrupted"
                )))
}

#[cfg(test)]
mod resume_startup_failure_tests {
    use super::should_clear_coordinator_failure;

    #[test]
    fn coordinator_startup_exit_with_live_work_keeps_failure_visible() {
        assert!(!should_clear_coordinator_failure(
            false,
            false,
            true,
            "native_resume_startup_exited"
        ));
        assert!(!should_clear_coordinator_failure(
            false,
            false,
            true,
            "native_resume_startup_interrupted"
        ));
    }

    #[test]
    fn coordinator_startup_failure_clears_only_when_reopened_or_no_live_work() {
        assert!(should_clear_coordinator_failure(
            false,
            false,
            false,
            "native_resume_startup_exited"
        ));
        assert!(should_clear_coordinator_failure(
            false,
            true,
            false,
            "other_failure"
        ));
        assert!(!should_clear_coordinator_failure(
            true,
            true,
            false,
            "native_resume_startup_exited"
        ));
    }
}
