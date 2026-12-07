//! Owned-session convergence and explicit continuation. Old inputs remain in
//! their original records; restart never replays them or changes a user pause.
use crate::{CollaborationError as E, *};
use prismlab_application::{
    Application, Exit, FactKind, Policy, SessionAttemptState, SessionCommand, SessionRecord,
};
use prismlab_domain::{TaskControl, TaskId};
use rusqlite::OptionalExtension;

impl ProjectController {
    /// The owner lease has been reacquired: prior processes cannot receive
    /// inputs. Retain their records, end attempts and never replay old turns.
    pub(crate) fn converge_after_restart(&mut self) -> Result<(), E> {
        self.handoff_fence
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let before = self.state()?;
        let turns = self.conversation.prior_owner_turns()?;
        let mut interrupted = false;
        let mut ended_runs = std::collections::BTreeSet::new();
        for turn in &turns {
            let final_state = before
                .summary_reports
                .get(&turn.id)
                .and_then(|report| report.recovered_turn_state());
            interrupted |= final_state.is_none();
            self.conversation.update_turn(
                &turn.id,
                final_state.unwrap_or(TurnState::Interrupted),
                None,
            )?;
            self.invalidate_turn_permissions(&turn.id)?;
        }
        let mut records = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .application
                .session_page(after.as_deref(), 256)
                .map_err(app_error)?;
            after = page.next_after;
            records.extend(page.items);
            if after.is_none() {
                break;
            }
        }
        for record in &records {
            let attempt = record.current_attempt();
            let open = matches!(
                attempt.state,
                SessionAttemptState::Starting
                    | SessionAttemptState::Active
                    | SessionAttemptState::Reconcile
            );
            let unresolved = turns.iter().any(|turn| {
                turn.session_id == record.session_id
                    && turn.attempt_id == attempt.id
                    && before
                        .summary_reports
                        .get(&turn.id)
                        .and_then(|report| report.recovered_turn_state())
                        .is_none()
            });
            let latest = self
                .conversation
                .latest_session_turn(&record.session_id)?
                .map(|id| self.conversation.turn(&id))
                .transpose()?;
            let idle = latest.as_ref().is_some_and(|turn| {
                turn.attempt_id == attempt.id && turn.state == TurnState::Completed
            });
            let unsettled = latest.as_ref().is_some_and(|turn| {
                turn.attempt_id == attempt.id
                    && matches!(
                        turn.state,
                        TurnState::Planned
                            | TurnState::Writing
                            | TurnState::Accepted
                            | TurnState::Running
                            | TurnState::Reconcile
                            | TurnState::Interrupted
                            | TurnState::Abandoned
                    )
            });
            if let Some(worker) = self.recovery_worker(record)?
                && (unresolved || unsettled || open && !idle)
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
                    &worker,
                    &format!("{}-restart-interrupted", attempt.id),
                    FactKind::Exited(Exit::Interrupted),
                )?;
                ended_runs.insert(worker.run_id);
                interrupted = true;
            }
            for prior in record.attempts.iter().filter(|attempt| {
                matches!(
                    attempt.state,
                    SessionAttemptState::Starting
                        | SessionAttemptState::Active
                        | SessionAttemptState::Reconcile
                )
            }) {
                self.session_command(format!("{}-{}-restart-closed", record.session_id, prior.id), &record.session_id,
                    SessionCommand::CloseAttempt { attempt: prior.id.clone(), evidence: "Lab service restarted: previous owner ended; prior attempt closed without replaying old inputs.".into() }, false)?;
            }
        }
        self.conversation.decide(
            &fresh_id("restart-converged-")?,
            None,
            &"restart-converged",
            |state| {
                if state.control == LabControl::Active || state.paused_for_shutdown {
                    state.control = LabControl::Active;
                }
                state.paused_for_shutdown = false;
                state.pending_handoff = None;
                state.session_recoveries.clear();
                state.recovery_confirmations.clear();
                state.session_resume_retries.clear();
                state.coordinator_retry = None;
                state.worker_resumes.clear();
                state
                    .executor_retries
                    .retain(|run, _| !ended_runs.contains(run));
                if let Some(coordinator) = &mut state.coordinator
                    && records.iter().any(|record| {
                        coordinator.session_id.as_deref() == Some(record.session_id.as_str())
                            && record.native_session_id.is_none()
                    })
                {
                    coordinator.session_id = None;
                }
                state.session_startup_failures.retain(|session, failure| {
                    !records.iter().any(|record| {
                        record.session_id == *session
                            && record.current_attempt().id == failure.attempt_id
                    })
                });
                for restart in state.restarts.values_mut() {
                    if matches!(
                        restart.state,
                        RestartState::Restarting | RestartState::ReconciliationRequired
                    ) {
                        restart.state = RestartState::Deferred;
                        restart.reason =
                            Some("服务已重启，原尝试已结束；下次启动沿用当前配置。".into());
                    }
                }
                for approval in state.approvals.values_mut() {
                    if records
                        .iter()
                        .any(|record| approval.payload["session"] == record.session_id)
                    {
                        approval.payload["invalidated"] = serde_json::json!(true);
                        approval.payload["allow_available"] = serde_json::json!(false);
                        if approval.kind == "mcp_call"
                            && !approval.payload["mcp_outcome"].is_object()
                            && crate::library::mcp_call_unfinished(approval)
                        {
                            // Unknown effects remain recorded; cancelled authorizes
                            // neither a retry nor a claim that the call succeeded.
                            approval.payload["mcp_state"] = serde_json::json!("cancelled");
                            approval.payload["mcp_cancel_reason"] = serde_json::json!(
                                "原 Lab owner 已结束，旧调用不重放；未保存的结果仍未知。"
                            );
                        }
                    }
                }
                for question in state
                    .questions
                    .values_mut()
                    .filter(|q| q.native.is_some() && q.closed_reason.is_none())
                {
                    question.closed_reason = Some("原生进程已结束，旧提问已保留。".into());
                }
                Ok(())
            },
        )?;
        self.handoff_fence
            .store(false, std::sync::atomic::Ordering::SeqCst);
        if interrupted {
            self.conversation.append(ChatMessage {
                id: fresh_id("restart-interrupted-")?,
                sequence: 0,
                author: MessageAuthor::Lab,
                instance_id: None,
                task_id: None,
                run_id: None,
                kind: MessageKind::Status,
                text: "服务已重启，上次未完成的响应已中断并保留记录，可直接继续对话。".into(),
                delivery: MessageDelivery::Processed,
                turn_id: None,
                recipient: None,
                source_outbox: None,
                target_run: None,
            })?;
        }
        Ok(())
    }
    pub(crate) fn coordinator_task_snapshot(&self, instance: &str) -> Result<serde_json::Value, E> {
        let state = self.state()?;
        let mut tasks = vec![];
        let mut after = None;
        loop {
            let page = self
                .application
                .task_page(after.as_deref(), 256)
                .map_err(app_error)?;
            after = page.next_after;
            for view in page.items {
                if view
                    .task
                    .coordinator()
                    .is_none_or(|c| c.as_str() != instance)
                {
                    continue;
                }
                let policy = self
                    .application
                    .task_customization(view.task.id())
                    .map_err(app_error)?;
                let id = view.task.id().as_str();
                let questions = state
                    .questions
                    .values()
                    .filter(|q| {
                        q.task_id.as_deref() == Some(id)
                            && q.answer.is_none()
                            && q.closed_reason.is_none()
                    })
                    .map(|q| q.id.as_str())
                    .collect::<Vec<_>>();
                tasks.push(serde_json::json!({
                    "task_id":id,"version":view.version.to_string(),"revision":view.task.current_revision().number.get(),
                    "goal":view.task.current_revision().requirements.goal(),"status":format!("{:?}",view.task.status()),
                    "submission":view.task.current_review_candidate().map(|s|s.id.as_str()),
                    "awaiting_review":view.task.status()==prismlab_domain::TaskStatus::AwaitingReview && view.task.current_review_candidate().is_some() && !policy.is_some_and(|p|p.review_policy==prismlab_application::ReviewPolicy::UserRequired),
                    "open_questions":questions,
                }));
            }
            if after.is_none() {
                break;
            }
        }
        Ok(serde_json::Value::Array(tasks))
    }
    /// A requested exact resume that failed its preconditions must return to
    /// recovery, rather than pausing every tick behind a hidden queue entry.
    pub(crate) fn failed_queued_resume(
        &mut self,
        session: &str,
        worker: &WorkerAssignment,
        error: E,
    ) -> Result<(), E> {
        let id = fresh_id("resume-queue-failed-")?;
        self.conversation
            .decide(&id, None, &(session, error.code()), |state| {
                state.worker_resumes.remove(session);
                Ok(())
            })?;
        self.notify_run_coordinator(format!("{id}-notice"), worker, format!(
            "执行者 {} 的原会话未能续连（task_id={}，run_id={}）：{error}。输入已保存，已转回恢复核对；用户确认原运行结束前保留同一任务。",
            worker.instance_id, worker.task_id, worker.run_id
        ))
    }

    pub(crate) fn recovery_worker(
        &self,
        record: &SessionRecord,
    ) -> Result<Option<WorkerAssignment>, E> {
        let Some(binding) = &record.current_attempt().run_binding else {
            return Ok(None);
        };
        let task = self
            .application
            .task(&TaskId::new(&binding.task).map_err(|_| E::CorruptStore)?)
            .map_err(app_error)?
            .task;
        let run = task
            .runs()
            .iter()
            .find(|r| r.id.as_str() == binding.run)
            .ok_or(E::CorruptStore)?;
        if run.instance_id.as_str() != record.intent.instance {
            return Err(E::CorruptStore);
        }
        let grant = task.authorizations().iter().filter(|a| a.used_by.as_ref() == Some(&run.id)
            || matches!(&a.target, prismlab_domain::ExecutionTarget::ExistingRun(id) if id == &run.id))
            .max_by_key(|a| a.revision).ok_or(E::CorruptStore)?;
        let revision = grant.revision;
        Ok(Some(WorkerAssignment {
            task_id: binding.task.clone(),
            run_id: binding.run.clone(),
            instance_id: record.intent.instance.clone(),
            revision: revision.get(),
            authorization_id: grant.id.as_str().into(),
            session_id: Some(record.session_id.clone()),
        }))
    }

    pub fn recovery_items(&self) -> Result<Vec<RecoveryItem>, E> {
        let state = self.state()?;
        let turns = self.conversation.active_turns()?;
        let mut result = vec![];
        let mut after = None;
        loop {
            let page = self
                .application
                .session_page(after.as_deref(), 256)
                .map_err(app_error)?;
            after = page.next_after;
            for record in page.items {
                let unknown_mcp = crate::library::session_mcp_uncertain(&state, &record.session_id);
                let handoff_coordinator = state.pending_handoff.is_some()
                    && state
                        .coordinator
                        .as_ref()
                        .and_then(|c| c.session_id.as_ref())
                        == Some(&record.session_id);
                if self
                    .channels
                    .get(&record.session_id)
                    .is_some_and(|c| !c.closed && !c.failed)
                {
                    continue;
                }
                let coordinator = state
                    .coordinator
                    .as_ref()
                    .is_some_and(|c| c.session_id.as_ref() == Some(&record.session_id));
                if state
                    .parked_sessions
                    .get(&record.session_id)
                    .is_some_and(|marker| {
                        marker.attempt_id == record.current_attempt().id
                            && record.current_attempt().state == SessionAttemptState::Closed
                    })
                    && !unknown_mcp
                {
                    continue;
                }
                if state
                    .session_resume_retries
                    .get(&record.session_id)
                    .is_some_and(|retry| {
                        retry.failed_attempt_id == record.current_attempt().id
                            && record.current_attempt().state == SessionAttemptState::Closed
                    })
                    && !unknown_mcp
                {
                    continue;
                }
                let worker = self.recovery_worker(&record)?;
                if !coordinator && worker.is_none() {
                    continue;
                }
                let unresolved = turns.iter().any(|t| t.session_id == record.session_id);
                let startup_failure = state
                    .session_startup_failures
                    .get(&record.session_id)
                    .filter(|failure| failure.attempt_id == record.current_attempt().id);
                // Only require manual recovery for an unconfirmed session when
                // at least one turn was already attempted on it. A cleanly
                // closed pre-warmed session with zero turns and no native
                // identity can be started fresh without a recovery prompt.
                let uninitialized_pending = coordinator
                    && record.native_session_id.is_none()
                    && self.conversation.session_has_turns(&record.session_id)?
                    && self
                        .conversation
                        .has_pending_for(&record.intent.instance, None)?;
                let configured = self
                    .worker_configuration(&record.intent.instance, worker.as_ref())
                    .ok();
                let exact = configured
                    .as_ref()
                    .is_none_or(|(instance, _, _, _)| self.exact_resume(instance));
                let model_issue = configured.as_ref().and_then(|(instance, _, _, _)| {
                    record.native_session_id.as_ref().and_then(|native| {
                        self.factory
                            .check_resume_model(
                                instance,
                                &record.intent.private_state_dir,
                                &record.session_id,
                                native,
                                &self.registration.workspace,
                            )
                            .err()
                    })
                });
                // A closed coordinator conversation of an Agent without exact
                // restoration can only continue in a new session the user
                // confirms (RUNTIMES DESIGN §8), so it stays listed here.
                let unresumable = coordinator
                    && (!exact || model_issue.is_some())
                    && record.native_session_id.is_some();
                let (run_live, run_resumable) = if let Some(w) = &worker {
                    let task = self
                        .application
                        .task(&TaskId::new(&w.task_id).map_err(|_| E::CorruptStore)?)
                        .map_err(app_error)?
                        .task;
                    let current = task.runs().iter().find(|r| r.id.as_str() == w.run_id);
                    let live = current.is_some_and(|r| r.is_live());
                    (
                        live,
                        live && current.is_some_and(|r| !r.review_closed)
                            && task.control() == TaskControl::Active
                            && task.current_revision().number.get() == w.revision,
                    )
                } else {
                    (false, true)
                };
                // A process may exit before its first input: no ChatTurn exists
                // to mark Reconcile, but the unresolved Run still needs this
                // same explicit recovery path, never an implicit success/retry.
                // A resume already decided (by the user, or after a restart
                // with nothing in flight) waits for the scheduler instead.
                let resume_decided = state.worker_resumes.contains_key(&record.session_id);
                let owned_profile = configured.as_ref().is_some_and(|(instance, _, _, frozen)| {
                    if frozen.is_some() {
                        record.intent.private_state_dir
                            == crate::engine::pinned_profile_directory(
                                &self.runtime_registration(),
                                instance,
                                frozen.as_ref(),
                            )
                    } else {
                        self.session_root_compatible(
                            &state,
                            &record.intent.private_state_dir,
                            instance,
                        )
                    }
                });
                if record.current_attempt().state == SessionAttemptState::Closed
                    && !unresolved
                    && (!run_live
                        || resume_decided
                            && owned_profile
                            && exact
                            && model_issue.is_none()
                            && run_resumable)
                    && !uninitialized_pending
                    && !unresumable
                    && !unknown_mcp
                    && startup_failure.is_none()
                {
                    continue;
                }
                result.push(RecoveryItem {
                    session_id: record.session_id, instance_id: record.intent.instance,
                    role: if coordinator { MessageAuthor::Coordinator } else { MessageAuthor::Executor },
                    task_id: worker.as_ref().map(|w| w.task_id.clone()), run_id: worker.as_ref().map(|w| w.run_id.clone()),
                    revision: worker.as_ref().map(|w| w.revision),
                    can_resume: state.pending_handoff.is_none() && owned_profile && exact && model_issue.is_none() && record.native_session_id.is_some() && run_resumable,
                    can_end: if state.pending_handoff.is_some() {handoff_coordinator} else {worker.is_some()},
                    can_start_new: state.pending_handoff.is_none() && coordinator,
                    reason: if let Some(issue) = model_issue {issue.to_string()} else if let Some(failure) = startup_failure {crate::diagnostics::startup_failure_message(&failure.code).into()} else if handoff_coordinator {"原主控关闭结果待核对；确认原进程已停止和副作用已核对后，重试已保存的交接。此操作不恢复执行、不重放旧输入。".into()} else if unknown_mcp {"已领取的工具服务调用缺少确定结果。核对原进程和工具调用副作用后恢复或确认结束；旧工具调用不会重放。".into()} else if !exact && coordinator {crate::engine::NO_EXACT_RESUME.into()} else {"核对原进程已停止及已有文件/外部副作用。恢复只继续登记的原生会话；未知旧输入不会重发。无法续连的执行者可确认结束后为同一任务授权新运行。".into()},
                });
            }
            if after.is_none() {
                break;
            }
        }
        Ok(result)
    }

    pub fn recover_session(
        &mut self,
        command: &str,
        expected: u64,
        request: SessionRecoveryRequest,
    ) -> Result<(), E> {
        self.recover_session_with_options(command, expected, request, false)
    }

    pub fn recover_session_with_options(
        &mut self,
        command: &str,
        expected: u64,
        request: SessionRecoveryRequest,
        notify_coordinator: bool,
    ) -> Result<(), E> {
        let notify_coordinator =
            request.action == RecoveryAction::ConfirmEnded && notify_coordinator;
        valid_text(&request.reason)?;
        if !request.process_stopped || !request.effects_checked {
            return Err(E::InvalidInput);
        }
        let replay = self
            .conversation
            .decision_replay(command, Some(expected), &request)?;
        if replay {
            if self.state()?.session_recoveries.contains_key(command)
                && self.conversation.decision_replay(
                    &format!("{command}-resolved"),
                    None,
                    &request,
                )?
            {
                self.conversation
                    .reconcile_resolved_session_recoveries(&self.application)?;
            }
            if let Some(recovery) = self.state()?.session_recovery_results.get(command).cloned() {
                if recovery.request != request || recovery.notify_coordinator != notify_coordinator
                {
                    return Err(E::IdempotencyConflict);
                }
                return self.finish_session_recovery(command, &recovery);
            }
        }
        if !replay {
            let item = self
                .recovery_items()?
                .into_iter()
                .find(|r| r.session_id == request.session_id)
                .ok_or(E::InvalidTransition)?;
            let allowed = match request.action {
                RecoveryAction::ResumeOriginal => item.can_resume,
                RecoveryAction::ConfirmEnded => item.can_end,
                RecoveryAction::NewCoordinatorSession => item.can_start_new,
            };
            if !allowed {
                return Err(E::InvalidTransition);
            }
            let state = self.state()?;
            if request.action != RecoveryAction::ConfirmEnded {
                if !state.authorization.native_config || !state.authorization.model_calls {
                    return Err(E::AuthorizationRequired);
                }
                if state.authorization.turns_exhausted() {
                    return Err(E::BudgetExhausted);
                }
                if state.authorization.reported_budget.enabled() {
                    self.conversation.reported_budget()?.check()?;
                }
            }
            let record = self
                .application
                .session(&request.session_id)
                .map_err(app_error)?;
            let turns = self
                .conversation
                .active_turns()?
                .into_iter()
                .filter(|t| t.session_id == request.session_id)
                .map(|t| t.id)
                .collect::<Vec<_>>();
            let worker = self.recovery_worker(&record)?;
            let context = self.recovery_digest(&record.intent.instance, worker.as_ref())?;
            let unknown_inputs = if turns.is_empty() {
                String::new()
            } else {
                format!(
                    "\n以下旧轮次处理结果仍未知，输入不重发：{}。",
                    turns.join(", ")
                )
            };
            let handoff = format!(
                "用户已确认旧进程停止并核对副作用。操作：{:?}；原会话：{}；原尝试：{}。\n原因：{}{}\n先核对已有产物和记录。\nLab 工作上下文：{}",
                request.action,
                request.session_id,
                record.current_attempt().id,
                request.reason,
                unknown_inputs,
                context
            );
            let recovery = SessionRecoveryRecord {
                request: request.clone(),
                instance_id: record.intent.instance.clone(),
                attempt_id: record.current_attempt().id.clone(),
                worker,
                turns,
                replacement_session_id: None,
                handoff,
                notify_coordinator,
            };
            self.conversation
                .decide_handoff_recovery(command, expected, &request, |state| {
                    for approval in state.approvals.values_mut() {
                        if approval.payload["session"] == request.session_id {
                            crate::library::invalidate_mcp_approval(
                                approval,
                                "用户已核对旧会话和工具调用副作用，旧请求不重放。",
                                true,
                            );
                        }
                    }
                    state.session_recoveries.insert(command.into(), recovery);
                    Ok(())
                })?;
        }
        let recovery = self
            .state()?
            .session_recoveries
            .get(command)
            .cloned()
            .ok_or(E::CorruptStore)?;
        if recovery.request != request || recovery.notify_coordinator != notify_coordinator {
            return Err(E::IdempotencyConflict);
        }
        // A legacy resolved row whose saved closure/turn identity could not be
        // reconciled stays pending; do not repeat its already-applied actions.
        if self
            .conversation
            .decision_replay(&format!("{command}-resolved"), None, &request)?
        {
            return Err(E::InvalidTransition);
        }
        self.session_command(format!("{command}-close-owned"), &request.session_id, SessionCommand::CloseAttempt {
            attempt: recovery.attempt_id.clone(), evidence: format!("User confirmed prior process stopped and effects checked; recovery decision {command} retains the reason and handoff."),
        }, false)?;
        self.confirm_startup_closed(&request.session_id, &recovery.attempt_id);
        if let Some(channel) = self.channels.get_mut(&request.session_id)
            && channel.context.attempt_id == recovery.attempt_id
        {
            // Explicit user reconciliation is the closure evidence; the old
            // bridge and scheduler must not keep treating the handle as live.
            channel.closed = true;
            channel.failed = true;
            channel.admission = None;
        }
        for turn in &recovery.turns {
            self.conversation
                .update_turn(turn, TurnState::Abandoned, None)?;
            self.invalidate_turn_permissions(turn)?;
        }
        self.conversation
            .decide(&format!("{command}-resolved"), None, &request, |state| {
                archive_session_recovery(state, command, &recovery)?;
                for approval in state.approvals.values_mut() {
                    if approval.kind != "mcp_call"
                        && approval.payload["session"] == request.session_id
                    {
                        approval.payload["invalidated"] = serde_json::json!(true);
                    }
                }
                // The confirmed recovery decision resolves this failed
                // handshake; a later failed attempt records its own marker.
                if state
                    .session_startup_failures
                    .get(&request.session_id)
                    .is_some_and(|failure| failure.attempt_id == recovery.attempt_id)
                {
                    state.session_startup_failures.remove(&request.session_id);
                }
                state.session_resume_retries.remove(&request.session_id);
                if recovery.worker.is_none()
                    && state
                        .coordinator_retry
                        .as_ref()
                        .is_some_and(|retry| retry.session_id == request.session_id)
                {
                    state.coordinator_retry = None;
                }
                match request.action {
                    RecoveryAction::ResumeOriginal => {
                        if recovery.worker.is_none() {
                            state.control = LabControl::Active;
                            state.paused_for_shutdown = false;
                        }
                        state.parked_sessions.remove(&request.session_id);
                        if let Some(worker) = &recovery.worker {
                            state
                                .worker_resumes
                                .insert(request.session_id.clone(), worker.clone());
                        }
                    }
                    RecoveryAction::ConfirmEnded => {
                        state.worker_resumes.remove(&request.session_id);
                        state.parked_sessions.remove(&request.session_id);
                        state.session_resume_retries.remove(&request.session_id);
                        if let Some(worker) = &recovery.worker {
                            if recovery.notify_coordinator {
                                state.silent_run_exits.remove(&worker.run_id);
                            } else {
                                state.silent_run_exits.insert(worker.run_id.clone());
                            }
                            for question in state.questions.values_mut() {
                                if question.run_id.as_deref() == Some(&worker.run_id)
                                    && question.answer.is_none()
                                {
                                    question.closed_reason = Some(
                                        "用户核对副作用后确认原运行结束；问题保留供后续尝试参考。"
                                            .into(),
                                    );
                                }
                            }
                        }
                    }
                    RecoveryAction::NewCoordinatorSession => {
                        state.control = LabControl::Active;
                        state.paused_for_shutdown = false;
                        let coordinator = state.coordinator.as_mut().ok_or(E::InvalidTransition)?;
                        if coordinator.instance_id != recovery.instance_id
                            || coordinator.session_id.as_ref() != Some(&request.session_id)
                        {
                            return Err(E::InvalidTransition);
                        }
                        coordinator.session_id = None;
                        state.coordinator_session_recovery = Some(command.into());
                    }
                }
                Ok(())
            })?;
        self.finish_session_recovery(command, &recovery)
    }

    /// Resolution is already durable. Only finish the original factual tail;
    /// replays never close a newer attempt or reapply its control decision.
    fn finish_session_recovery(
        &mut self,
        command: &str,
        recovery: &SessionRecoveryRecord,
    ) -> Result<(), E> {
        self.conversation.retire_coordinator_retry_notes()?;
        if recovery.request.action == RecoveryAction::ConfirmEnded
            && let Some(worker) = &recovery.worker
        {
            let task = self
                .application
                .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?
                .task;
            if task
                .runs()
                .iter()
                .any(|r| r.id.as_str() == worker.run_id && r.is_live())
            {
                self.record_worker_fact(
                    worker,
                    &format!("{command}-confirmed-end"),
                    FactKind::Exited(Exit::Interrupted),
                )?;
            }
        }
        let resume = recovery.request.action != RecoveryAction::ConfirmEnded;
        self.conversation.append(ChatMessage {
            id: format!("{command}-recovery-handoff"),
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: None,
            task_id: recovery.worker.as_ref().map(|w| w.task_id.clone()),
            run_id: recovery.worker.as_ref().map(|w| w.run_id.clone()),
            kind: MessageKind::Status,
            text: if resume {
                "已恢复原会话，可直接继续对话。".into()
            } else if recovery.worker.is_some() && recovery.notify_coordinator {
                "原运行已结束，已通知主控核对。".into()
            } else {
                "原运行已结束，记录已保留。".into()
            },
            delivery: MessageDelivery::Processed,
            turn_id: None,
            recipient: None,
            source_outbox: None,
            target_run: recovery.worker.as_ref().map(|w| w.run_id.clone()),
        })?;
        Ok(())
    }

    pub(crate) fn reconcile_session_recovery_results(&mut self) -> Result<(), E> {
        let state = self.state()?;
        for (command, recovery) in state.session_recovery_results {
            // Message presence is the tail's commit boundary: the original Run
            // fact precedes it. Existing delivery/turn state is never rewound.
            if !self
                .conversation
                .message_exists(&format!("{command}-recovery-handoff"))?
            {
                if state.pending_handoff.is_some()
                    && recovery.request.action != RecoveryAction::ConfirmEnded
                {
                    continue;
                }
                self.finish_session_recovery(&command, &recovery)?;
            }
        }
        Ok(())
    }

    /// Idle executor sessions continue through the scheduler under their
    /// existing task authorization. This produces no visible restart message.
    pub(crate) fn resume_after_restart(&mut self) -> Result<(), E> {
        let state = self.state()?;
        let mut resumes = vec![];
        for item in self.recovery_items()? {
            if item.role != MessageAuthor::Executor || !item.can_resume {
                continue;
            }
            let record = self
                .application
                .session(&item.session_id)
                .map_err(app_error)?;
            if state
                .session_startup_failures
                .get(&item.session_id)
                .is_some_and(|failure| failure.attempt_id == record.current_attempt().id)
            {
                continue;
            }
            if let Some(worker) = self.recovery_worker(&record)?
                && self
                    .conversation
                    .latest_run_turn(&worker.task_id, &worker.run_id)?
                    .is_some_and(|turn| {
                        turn.attempt_id == record.current_attempt().id
                            && !matches!(turn.state, TurnState::Completed)
                    })
            {
                continue;
            }
            // A Run the scheduler would not resume now (unmet dependency of a
            // newer revision, spent turn budget) stays listed for the user.
            if let Some(worker) = self.recovery_worker(&record)?
                && self.worker_input_available(&worker)?
            {
                resumes.push((item.session_id, worker));
            }
        }
        if !resumes.is_empty() {
            self.conversation.decide(
                &fresh_id("restart-resume-")?,
                None,
                &"restart-resume",
                |state| {
                    state.worker_resumes.extend(resumes);
                    Ok(())
                },
            )?;
        }
        Ok(())
    }
}

/// Move only the exact frozen intent; a later recovery of the same instance is
/// an independent command and remains pending.
fn archive_session_recovery(
    state: &mut LabState,
    command: &str,
    recovery: &SessionRecoveryRecord,
) -> Result<(), E> {
    if state.session_recoveries.get(command) != Some(recovery)
        || state
            .session_recovery_results
            .get(command)
            .is_some_and(|saved| saved != recovery)
    {
        return Err(E::IdempotencyConflict);
    }
    state.session_recoveries.remove(command);
    state
        .session_recovery_results
        .insert(command.into(), recovery.clone());
    Ok(())
}

impl ConversationStore {
    pub(crate) fn prior_owner_turns(&self) -> Result<Vec<ChatTurn>, E> {
        let mut query = self.connection.prepare("SELECT record FROM turns WHERE active=1 OR json_extract(record, '$.state')='reconcile' ORDER BY id")?;
        query
            .query_map([], |row| row.get::<_, String>(0))?
            .map(|row| crate::store::decode(&row?))
            .collect()
    }
    /// Repair legacy resolved intents before the cold-start safety decision.
    /// Both saved decisions, the exact CloseAttempt result and the old turns'
    /// ownership must agree. No current-session or empty-work heuristic applies.
    pub(crate) fn reconcile_resolved_session_recoveries(
        &mut self,
        application: &Application<impl Policy>,
    ) -> Result<(), E> {
        let mut resolved = Vec::new();
        for (command, recovery) in self.state()?.session_recoveries {
            if !recovery.request.process_stopped || !recovery.request.effects_checked {
                continue;
            }
            let Some(text) = self
                .connection
                .query_row(
                    "SELECT request FROM lab_commands WHERE id=?1",
                    [&command],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
            else {
                continue;
            };
            let (expected, request): (Option<u64>, SessionRecoveryRequest) =
                crate::store::decode(&text)?;
            if expected.is_none()
                || request != recovery.request
                || !self.decision_replay(&format!("{command}-resolved"), None, &request)?
            {
                continue;
            }
            let Some(closed) = application
                .session_close_record(
                    &format!("{command}-close-owned"),
                    &request.session_id,
                    &recovery.attempt_id,
                )
                .map_err(app_error)?
            else {
                continue;
            };
            let attempt = closed
                .attempts
                .iter()
                .find(|attempt| attempt.id == recovery.attempt_id)
                .ok_or(E::CorruptStore)?;
            if closed.intent.instance != recovery.instance_id
                || match (&recovery.worker, &attempt.run_binding) {
                    (Some(worker), Some(binding)) => {
                        worker.instance_id != recovery.instance_id
                            || worker.session_id.as_deref() != Some(request.session_id.as_str())
                            || worker.task_id != binding.task
                            || worker.run_id != binding.run
                    }
                    (None, None) => false,
                    _ => true,
                }
            {
                continue;
            }
            let mut exact = true;
            for id in &recovery.turns {
                let turn = self.turn(id)?;
                exact &= turn.session_id == request.session_id
                    && turn.attempt_id == recovery.attempt_id
                    && turn.instance_id == recovery.instance_id
                    && turn.state == TurnState::Abandoned
                    && match &recovery.worker {
                        Some(worker) => {
                            turn.task_id.as_deref() == Some(worker.task_id.as_str())
                                && turn.run_id.as_deref() == Some(worker.run_id.as_str())
                        }
                        None => turn.task_id.is_none() && turn.run_id.is_none(),
                    };
            }
            if exact {
                let order: u64 = self.connection.query_row(
                    "SELECT rowid FROM lab_commands WHERE id=?1",
                    [format!("{command}-resolved")],
                    |row| row.get(0),
                )?;
                resolved.push((order, command, recovery));
            }
        }
        // If a legacy new-coordinator decision is still waiting to bind, only
        // the latest exact completed decision may claim that replacement.
        resolved.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, command, recovery) in resolved {
            self.decide(
                &fresh_id("recovery-result-repair-")?,
                None,
                &("resolved_session_recovery", &command, &recovery),
                |state| {
                    archive_session_recovery(state, &command, &recovery)?;
                    if recovery.request.action == RecoveryAction::NewCoordinatorSession
                        && recovery.replacement_session_id.is_none()
                        && state.coordinator_session_recovery.is_none()
                        && state.coordinator.as_ref().is_some_and(|coordinator| {
                            coordinator.instance_id == recovery.instance_id
                                && coordinator.session_id.is_none()
                        })
                    {
                        state.coordinator_session_recovery = Some(command.clone());
                    }
                    Ok(())
                },
            )?;
        }
        Ok(())
    }
}
