//! A user's one check of an existing Task Run, with its own durable input.
//! Scheduling never creates a Task/Run, grows a budget or replaces a session.
use crate::{
    CollaborationError as E,
    activity_store::{next_value, now_ms},
    store::{decode, encode},
    *,
};
use prismlab_application::SessionAttemptState;
use prismlab_domain::{TaskControl, TaskId, TaskStatus};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::json;

// The Web appointment and readback use ECMAScript Date's Unix-millisecond
// domain. This is below Number.MAX_SAFE_INTEGER, so the saved time is exact.
const MAX_WEB_TIME_MS: u64 = 8_640_000_000_000_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduledCheckRequest {
    pub check_id: String,
    pub task_id: String,
    pub run_id: String,
    pub revision: u32,
    pub expected_task_version: u64,
    pub due_at_ms: u64,
    pub text: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduledCheckState {
    Scheduled,
    Held,
    AwaitingApproval,
    Queuing,
    Queued,
    Accepted,
    Running,
    TurnEnded,
    DeliveryFailed,
    Reconcile,
    Cancelled,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledCheckView {
    pub check_id: String,
    pub task_id: String,
    pub run_id: String,
    pub revision: u32,
    pub session_id: String,
    pub instance_id: String,
    pub due_at_ms: u64,
    pub text: String,
    pub state: ScheduledCheckState,
    pub reason: Option<String>,
    pub approval_id: Option<String>,
    pub message_id: Option<String>,
    pub turn_id: Option<String>,
    pub turn_state: Option<TurnState>,
    pub created_mode: ControlMode,
    pub run_turn_limit: Option<u32>,
    pub run_turns_at_schedule: u32,
    pub project_turn_limit: Option<u32>,
    pub rule_ref: Option<prismlab_application::DispatchRuleRef>,
    pub created_at_ms: Option<u64>,
    pub observed_at_ms: Option<u64>,
    pub can_cancel: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ScheduledCheckTarget {
    pub task_id: String,
    pub run_id: String,
    pub revision: u32,
    pub task_version: String,
    pub available: bool,
    pub reason: Option<String>,
    pub run_turn_limit: Option<u32>,
    pub used_run_turns: u32,
}
#[derive(Debug, Clone, Serialize)]
pub struct ScheduledCheckOverview {
    pub items: Vec<ScheduledCheckView>,
    pub target: Option<ScheduledCheckTarget>,
}
#[derive(Clone, Serialize, Deserialize)]
struct ScheduledCheck {
    view: ScheduledCheckView,
    request: ScheduledCheckRequest,
    command: String,
    expected: u64,
    input_command: String,
    approval: String,
    source: crate::mention_dispatch::AssignmentSource,
    #[serde(default)]
    approved_by: Option<String>,
}

impl ScheduledCheck {
    fn input_id(&self) -> String {
        format!("user-worker-{}", self.input_command)
    }
    fn input_text(&self) -> String {
        check_input_text(&self.request)
    }
    fn pending(&self) -> bool {
        !matches!(
            self.view.state,
            ScheduledCheckState::TurnEnded
                | ScheduledCheckState::DeliveryFailed
                | ScheduledCheckState::Reconcile
                | ScheduledCheckState::Cancelled
        )
    }
}

fn check_input_text(request: &ScheduledCheckRequest) -> String {
    format!(
        "原任务当前运行的一次检查（预约 {}；任务 {}，修订 r{}，原运行 {}）\n只进行本次检查，沿用本运行已有要求、工具与预算；在原任务中报告结果。\n{}",
        request.check_id, request.task_id, request.revision, request.run_id, request.text
    )
}

impl ProjectController {
    fn check_run_worker(
        &self,
        task: &str,
        run: &str,
        revision: u32,
        session: Option<String>,
    ) -> Result<WorkerAssignment, E> {
        let view = self
            .application
            .task(&TaskId::new(task).map_err(|_| E::InvalidInput)?)
            .map_err(app_error)?;
        let record = view
            .task
            .runs()
            .iter()
            .find(|record| record.id.as_str() == run)
            .ok_or(E::NotFound)?;
        Ok(WorkerAssignment {
            task_id: task.into(),
            run_id: run.into(),
            instance_id: record.instance_id.as_str().into(),
            revision,
            authorization_id: record.authorization_id.as_str().into(),
            session_id: session,
        })
    }

    fn check_session(&self, task: &str, run: &str, instance: &str) -> Result<Option<String>, E> {
        let mut after = None;
        let mut found = None;
        loop {
            let page = self
                .application
                .session_page(after.as_deref(), 256)
                .map_err(app_error)?;
            after = page.next_after;
            for record in page.items {
                if record.intent.instance != instance
                    || record.native_session_id.is_none()
                    || record
                        .current_attempt()
                        .run_binding
                        .as_ref()
                        .is_none_or(|binding| binding.task != task || binding.run != run)
                {
                    continue;
                }
                if found.replace(record.session_id).is_some() {
                    return Err(E::CorruptStore);
                }
            }
            if after.is_none() {
                break;
            }
        }
        Ok(found)
    }

    fn check_hold(&self, check: &ScheduledCheck) -> Result<Option<&'static str>, E> {
        let state = self.state()?;
        let task = TaskId::new(&check.view.task_id).map_err(|_| E::CorruptStore)?;
        let view = self.application.task(&task).map_err(app_error)?;
        if matches!(
            view.task.status(),
            TaskStatus::Completed | TaskStatus::Cancelled
        ) {
            return Ok(Some("task_ended"));
        }
        if view.task.current_revision().number.get() != check.view.revision {
            return Ok(Some("revision_changed"));
        }
        let run = view
            .task
            .runs()
            .iter()
            .find(|run| run.id.as_str() == check.view.run_id)
            .ok_or(E::CorruptStore)?;
        if !run.is_live() || run.review_closed {
            return Ok(Some("run_ended"));
        }
        if run.instance_id.as_str() != check.view.instance_id {
            return Err(E::CorruptStore);
        }
        if run.revision_for_progress().get() != check.view.revision {
            return Ok(Some("revision_authorization"));
        }
        let source = match self.conversation.assignment_for_run(
            &check.view.task_id,
            &check.view.run_id,
            check.view.revision,
        ) {
            Ok(source) => source,
            Err(E::MemberAssignmentSourcePending) => return Ok(Some("member_source_pending")),
            Err(error) => return Err(error),
        };
        if source != check.source {
            return Ok(Some("assignment_changed"));
        }
        let session = self
            .application
            .session(&check.view.session_id)
            .map_err(app_error)?;
        if session.intent.project != self.registration.project_id
            || session.intent.instance != check.view.instance_id
            || session.native_session_id.is_none()
            || session
                .current_attempt()
                .run_binding
                .as_ref()
                .is_none_or(|binding| {
                    binding.task != check.view.task_id || binding.run != check.view.run_id
                })
        {
            return Ok(Some("session_changed"));
        }
        if session.current_attempt().state == SessionAttemptState::Reconcile {
            return Ok(Some("session_reconcile"));
        }
        if self.conversation.active_turns()?.iter().any(|turn| {
            turn.task_id.as_deref() == Some(&check.view.task_id)
                && turn.run_id.as_deref() == Some(&check.view.run_id)
                && turn.state == TurnState::Reconcile
        }) {
            return Ok(Some("input_reconcile"));
        }
        if self
            .channels
            .get(&check.view.session_id)
            .is_some_and(|channel| {
                channel.stopping()
                    || channel.stop_requested
                    || channel.interruption_requested()
                    || channel.failed
            })
        {
            return Ok(Some("run_stopping"));
        }
        if !state.authorization.native_config || !state.authorization.model_calls {
            return Ok(Some("authorization_required"));
        }
        if state.authorization.turns_exhausted() {
            return Ok(Some("project_budget"));
        }
        if state.authorization.reported_budget.enabled()
            && self.conversation.reported_budget()?.blocked()
        {
            return Ok(Some("reported_budget"));
        }
        let worker = self.check_run_worker(
            &check.view.task_id,
            &check.view.run_id,
            check.view.revision,
            Some(check.view.session_id.clone()),
        )?;
        if let Some(reason) = self.worker_input_hold(&worker)? {
            return Ok(Some(reason));
        }
        if state.control != LabControl::Active || self.shutdown_requested {
            return Ok(Some("conversation_paused"));
        }
        if view.task.control() != TaskControl::Active {
            return Ok(Some("task_paused"));
        }
        if session.current_attempt().state == SessionAttemptState::Closed
            && !state.parked_sessions.contains_key(&check.view.session_id)
            && !state.worker_resumes.contains_key(&check.view.session_id)
            && !self
                .channels
                .get(&check.view.session_id)
                .is_some_and(|channel| !channel.closed)
        {
            return Ok(Some("resume_required"));
        }
        Ok(None)
    }

    fn check_user_proof(&self, check: &ScheduledCheck) -> Result<(), E> {
        if !self.conversation.decision_replay(
            &check.command,
            Some(check.expected),
            &("schedule_check", &check.request),
        )? {
            return Err(E::CorruptStore);
        }
        if let Some(command) = &check.approved_by {
            if !self.conversation.decision_replay(
                command,
                None,
                &("approve", &check.approval, true),
            )? {
                return Err(E::CorruptStore);
            }
        } else {
            let state = self.state()?;
            if check.view.created_mode == ControlMode::Fine
                || state.mode == ControlMode::Fine
                || state.approvals.contains_key(&check.approval)
            {
                return Err(E::AuthorizationRequired);
            }
        }
        Ok(())
    }

    fn new_check(
        &self,
        command: &str,
        expected: u64,
        request: ScheduledCheckRequest,
        input_command: String,
        approval: String,
    ) -> Result<ScheduledCheck, E> {
        let view = self
            .application
            .task(&TaskId::new(&request.task_id).map_err(|_| E::InvalidInput)?)
            .map_err(app_error)?;
        if view.version != request.expected_task_version
            || view.task.current_revision().number.get() != request.revision
        {
            return Err(E::VersionConflict);
        }
        let run = view
            .task
            .runs()
            .iter()
            .find(|run| run.id.as_str() == request.run_id)
            .ok_or(E::NotFound)?;
        let session = self
            .check_session(&request.task_id, &request.run_id, run.instance_id.as_str())?
            .ok_or(E::InvalidTransition)?;
        let customization = self
            .application
            .run_customization(view.task.id(), &request.run_id)
            .map_err(app_error)?;
        let governed = self
            .application
            .run_dispatch_selection(view.task.id(), &request.run_id)
            .map_err(app_error)?;
        let state = self.state()?;
        let source = self.conversation.assignment_for_run(
            &request.task_id,
            &request.run_id,
            request.revision,
        )?;
        Ok(ScheduledCheck {
            view: ScheduledCheckView {
                check_id: request.check_id.clone(),
                task_id: request.task_id.clone(),
                run_id: request.run_id.clone(),
                revision: request.revision,
                session_id: session,
                instance_id: run.instance_id.as_str().into(),
                due_at_ms: request.due_at_ms,
                text: request.text.clone(),
                state: ScheduledCheckState::Scheduled,
                reason: None,
                approval_id: None,
                message_id: None,
                turn_id: None,
                turn_state: None,
                created_mode: state.mode,
                run_turn_limit: customization.authorized_turn_limit,
                run_turns_at_schedule: customization.admitted_turns,
                project_turn_limit: (state.authorization.max_turns > 0)
                    .then_some(state.authorization.max_turns),
                rule_ref: governed.and_then(|record| record.approval.selection.rule_ref),
                created_at_ms: now_ms(),
                observed_at_ms: now_ms(),
                can_cancel: true,
            },
            request,
            command: command.into(),
            expected,
            input_command,
            approval,
            source,
            approved_by: None,
        })
    }

    pub fn schedule_task_check(
        &mut self,
        command: &str,
        expected: u64,
        request: ScheduledCheckRequest,
    ) -> Result<ScheduledCheckView, E> {
        valid_id(command)?;
        valid_id(&request.check_id)?;
        valid_id(&request.task_id)?;
        valid_id(&request.run_id)?;
        if request.text.len() > 16 * 1024 {
            return Err(E::ScheduledCheckInputTooLong);
        }
        valid_text(&request.text)?;
        if self.conversation.decision_replay(
            command,
            Some(expected),
            &("schedule_check", &request),
        )? {
            return Ok(self
                .conversation
                .control_record::<ScheduledCheck>("scheduled_check", &request.check_id)?
                .ok_or(E::CorruptStore)?
                .view);
        }
        // Validate the exact text send_worker will receive, including all
        // original-object identifiers, before accepting a durable booking.
        valid_text(&check_input_text(&request)).map_err(|_| E::ScheduledCheckInputTooLong)?;
        self.ensure_handoff_idle()?;
        let now = now_ms().ok_or(E::Storage)?;
        if request.due_at_ms < now || request.due_at_ms > MAX_WEB_TIME_MS || request.revision == 0 {
            return Err(E::InvalidInput);
        }
        let mut check = self.new_check(
            command,
            expected,
            request,
            fresh_id("check-input-")?,
            fresh_id("check-approval-")?,
        )?;
        if let Some(reason) = self.check_hold(&check)? {
            match reason {
                "conversation_paused" | "task_paused" => check.view.reason = Some(reason.into()),
                "project_budget" | "budget" => return Err(E::BudgetExhausted),
                "reported_budget" => return Err(E::ReportedBudgetExhausted),
                "authorization_required" => return Err(E::AuthorizationRequired),
                _ => return Err(E::InvalidTransition),
            }
        }
        self.conversation.create_scheduled_check(&check)?;
        Ok(check.view)
    }

    pub fn scheduled_checks(
        &self,
        task: &str,
        run: Option<&str>,
    ) -> Result<ScheduledCheckOverview, E> {
        let task_id = TaskId::new(task).map_err(|_| E::InvalidInput)?;
        let view = self.application.task(&task_id).map_err(app_error)?;
        let mut items = self
            .conversation
            .check_records(Some(task), false)?
            .into_iter()
            .map(|record| record.view)
            .collect::<Vec<_>>();
        items.sort_by_key(|record| (record.due_at_ms, record.check_id.clone()));
        let target = run
            .map(|run| {
                let customization = self
                    .application
                    .run_customization(&task_id, run)
                    .map_err(app_error)?;
                let request = ScheduledCheckRequest {
                    check_id: "check-preview".into(),
                    task_id: task.into(),
                    run_id: run.into(),
                    revision: view.task.current_revision().number.get(),
                    expected_task_version: view.version,
                    due_at_ms: now_ms().unwrap_or(0),
                    text: "本次检查预览".into(),
                };
                let reason = match self.new_check(
                    "check-preview",
                    self.state()?.version,
                    request,
                    String::new(),
                    String::new(),
                ) {
                    Ok(check) => self.check_hold(&check)?.map(str::to_owned),
                    Err(E::InvalidTransition) => Some("session_unregistered".into()),
                    Err(E::MemberAssignmentSourcePending) => Some("member_source_pending".into()),
                    Err(error) => return Err(error),
                };
                Ok::<_, E>(ScheduledCheckTarget {
                    task_id: task.into(),
                    run_id: run.into(),
                    revision: view.task.current_revision().number.get(),
                    task_version: view.version.to_string(),
                    available: reason.as_deref().is_none_or(|reason| {
                        matches!(reason, "conversation_paused" | "task_paused")
                    }),
                    reason: reason.as_deref().map(check_reason).map(str::to_owned),
                    run_turn_limit: customization.authorized_turn_limit,
                    used_run_turns: customization.admitted_turns,
                })
            })
            .transpose()?;
        Ok(ScheduledCheckOverview { items, target })
    }

    pub fn cancel_task_check(
        &mut self,
        command: &str,
        expected: u64,
        id: &str,
    ) -> Result<ScheduledCheckView, E> {
        valid_id(command)?;
        valid_id(id)?;
        if self
            .conversation
            .decision_replay(command, Some(expected), &("cancel_check", id))?
        {
            return Ok(self
                .conversation
                .control_record::<ScheduledCheck>("scheduled_check", id)?
                .ok_or(E::CorruptStore)?
                .view);
        }
        self.ensure_handoff_idle()?;
        let mut check = self
            .conversation
            .control_record::<ScheduledCheck>("scheduled_check", id)?
            .ok_or(E::NotFound)?;
        if !check.view.can_cancel {
            return Err(E::InvalidTransition);
        }
        if let Some(message) = &check.view.message_id {
            match self.conversation.message(message) {
                Ok(input)
                    if input.delivery == MessageDelivery::Queued && input.turn_id.is_none() => {}
                Ok(_) => return Err(E::InvalidTransition),
                // The durable Queuing preparation can precede its message.
                // Cancelling it must not repair or submit that input.
                Err(E::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        check.view.state = ScheduledCheckState::Cancelled;
        check.view.can_cancel = false;
        check.view.reason = Some("user_cancelled".into());
        check.view.observed_at_ms = now_ms();
        self.conversation
            .cancel_scheduled_check(command, expected, &check)?;
        Ok(check.view)
    }

    pub(crate) fn approve_scheduled_check(
        &mut self,
        command: &str,
        id: &str,
        allow: bool,
    ) -> Result<(), E> {
        let approval = self
            .state()?
            .approvals
            .get(id)
            .cloned()
            .ok_or(E::NotFound)?;
        let check_id = approval.payload["check_id"]
            .as_str()
            .ok_or(E::CorruptStore)?;
        let mut check = self
            .conversation
            .control_record::<ScheduledCheck>("scheduled_check", check_id)?
            .ok_or(E::CorruptStore)?;
        if approval.kind != "scheduled_check" || check.approval != id {
            return Err(E::InvalidInput);
        }
        let replay = self
            .conversation
            .decision_replay(command, None, &("approve", id, allow))?;
        if !replay {
            if approval.decision.is_some()
                || approval.payload["invalidated"] == true
                || approval.payload["resolved"] == true
            {
                return Err(E::InvalidTransition);
            }
            self.ensure_handoff_idle()?;
            if allow
                && (now_ms().is_none_or(|now| now < check.view.due_at_ms)
                    || self.check_hold(&check)?.is_some())
            {
                return Err(E::InvalidTransition);
            }
            self.conversation
                .decide(command, None, &("approve", id, allow), |state| {
                    let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                    approval.decision = Some(allow);
                    approval.payload["decision_command"] = json!(command);
                    Ok(())
                })?;
        }
        if !allow {
            check.view.state = ScheduledCheckState::Cancelled;
            check.view.can_cancel = false;
            check.view.reason = Some("user_denied".into());
            self.conversation.finish_unadmitted_check(&mut check)?;
            return self.resolve_check_approval(&check);
        }
        check.approved_by = Some(command.into());
        self.conversation.save_check(&mut check)?;
        // A replay of an already queued decision repairs receipts only.
        if let Some(message) = &check.view.message_id {
            match self.conversation.message(message) {
                Ok(_) => return self.resolve_check_approval(&check),
                Err(E::NotFound) => {}
                Err(error) => return Err(error),
            }
        }
        self.enqueue_check(&mut check)?;
        self.resolve_check_approval(&check)
    }

    fn resolve_check_approval(&mut self, check: &ScheduledCheck) -> Result<(), E> {
        let state = self.state()?;
        let Some(approval) = state.approvals.get(&check.approval) else {
            return Ok(());
        };
        if approval.payload["resolved"] == true {
            return Ok(());
        }
        let unadmitted_end = matches!(
            check.view.state,
            ScheduledCheckState::Cancelled | ScheduledCheckState::DeliveryFailed
        );
        if !unadmitted_end {
            if approval.decision != Some(true) || check.approved_by.is_none() {
                return Ok(());
            }
            match self.conversation.message(&check.input_id()) {
                Ok(_) => {}
                Err(E::NotFound) => return Ok(()),
                Err(error) => return Err(error),
            }
        }
        let mut request = json!({"check_id":check.view.check_id,"message_id":check.view.message_id,"cancelled":check.view.state==ScheduledCheckState::Cancelled});
        if check.view.state == ScheduledCheckState::DeliveryFailed {
            request["delivery_failed"] = json!(true);
        }
        self.conversation.decide(
            &format!("{}-resolved", check.approval),
            None,
            &request,
            |state| {
                let approval = state
                    .approvals
                    .get_mut(&check.approval)
                    .ok_or(E::NotFound)?;
                approval.payload["resolved"] = json!(true);
                approval.payload["response_delivery"] =
                    json!(if check.view.state == ScheduledCheckState::Cancelled {
                        "cancelled"
                    } else if check.view.state == ScheduledCheckState::DeliveryFailed {
                        "delivery_failed"
                    } else if check.view.message_id.is_some() {
                        "queued"
                    } else {
                        "not_queued"
                    });
                Ok(())
            },
        )?;
        Ok(())
    }

    fn enqueue_check(&mut self, check: &mut ScheduledCheck) -> Result<(), E> {
        self.check_user_proof(check)?;
        if let Some(reason) = self.check_hold(check)? {
            check.view.state = ScheduledCheckState::Held;
            check.view.reason = Some(reason.into());
            self.conversation.save_check(check)?;
            return Ok(());
        }
        if valid_text(&check.input_text()).is_err() {
            return self.finish_check_input_failure(check, "input_too_long");
        }
        check.view.state = ScheduledCheckState::Queuing;
        check.view.reason = None;
        check.view.message_id = Some(check.input_id());
        self.conversation.save_control_record(
            "scheduled_check_input",
            &check.input_id(),
            &check.view.check_id,
        )?;
        self.conversation.save_check(check)?;
        if !self.send_check_input(check)? {
            return Ok(());
        }
        check.view.state = ScheduledCheckState::Queued;
        self.conversation.save_check(check)
    }

    fn finish_check_input_failure(
        &mut self,
        check: &mut ScheduledCheck,
        reason: &str,
    ) -> Result<(), E> {
        check.view.state = ScheduledCheckState::DeliveryFailed;
        check.view.reason = Some(reason.into());
        check.view.can_cancel = false;
        self.conversation.finish_unadmitted_check(check)?;
        self.resolve_check_approval(check)
    }

    /// A malformed unadmitted appointment is local to that appointment. Store
    /// failures retain the established error path; they are not swallowed.
    fn send_check_input(&mut self, check: &mut ScheduledCheck) -> Result<bool, E> {
        let text = check.input_text();
        match self.send_worker(
            &check.input_command,
            &check.view.task_id,
            &check.view.run_id,
            &text,
        ) {
            Ok(()) => Ok(true),
            Err(E::InvalidInput) => {
                let reason = if valid_text(&text).is_err() {
                    "input_too_long"
                } else {
                    "input_invalid"
                };
                self.finish_check_input_failure(check, reason)?;
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    fn update_check_delivery(&mut self, check: &mut ScheduledCheck) -> Result<(), E> {
        let message = match self.conversation.message(&check.input_id()) {
            Ok(message) => message,
            Err(E::NotFound) => return Ok(()),
            Err(error) => return Err(error),
        };
        check.view.message_id = Some(message.id.clone());
        check.view.turn_id = message.turn_id.clone();
        check.view.can_cancel =
            message.delivery == MessageDelivery::Queued && message.turn_id.is_none();
        if let Some(turn) = &message.turn_id {
            let turn = self.conversation.turn(turn)?;
            check.view.turn_state = Some(turn.state);
            check.view.state = if message.delivery == MessageDelivery::Reconcile {
                ScheduledCheckState::Reconcile
            } else {
                match turn.state {
                    TurnState::Completed | TurnState::Failed | TurnState::Interrupted => {
                        ScheduledCheckState::TurnEnded
                    }
                    TurnState::Reconcile | TurnState::Abandoned => ScheduledCheckState::Reconcile,
                    TurnState::Running => ScheduledCheckState::Running,
                    TurnState::Accepted => ScheduledCheckState::Accepted,
                    _ => ScheduledCheckState::Queued,
                }
            };
        } else {
            check.view.state = match message.delivery {
                MessageDelivery::Reconcile => ScheduledCheckState::Reconcile,
                MessageDelivery::Failed => ScheduledCheckState::DeliveryFailed,
                MessageDelivery::Accepted | MessageDelivery::Processed => {
                    ScheduledCheckState::Accepted
                }
                _ => ScheduledCheckState::Queued,
            };
        }
        check.view.reason = if check.view.can_cancel {
            self.check_hold(check)?.map(str::to_owned)
        } else {
            None
        };
        self.conversation.save_check(check)
    }

    pub(crate) fn process_scheduled_checks(&mut self) -> Result<(), E> {
        let now = now_ms().ok_or(E::Storage)?;
        for mut check in self.conversation.check_records(None, true)? {
            let mut queued_input = false;
            let queuing = check.view.state == ScheduledCheckState::Queuing;
            if check.view.message_id.is_some() {
                if queuing {
                    match self.conversation.message(&check.input_id()) {
                        Ok(_) => {
                            // Receipt repair finishes the same tool journal and
                            // coordinator mirror, never a second native input.
                            if !self.send_check_input(&mut check)? {
                                continue;
                            }
                        }
                        Err(E::NotFound) => {}
                        Err(error) => return Err(error),
                    }
                }
                self.update_check_delivery(&mut check)?;
                match self.conversation.message(&check.input_id()) {
                    Ok(message) => {
                        self.resolve_check_approval(&check)?;
                        if message.delivery != MessageDelivery::Queued || message.turn_id.is_some()
                        {
                            continue;
                        }
                        queued_input = true;
                    }
                    Err(E::NotFound) => {}
                    Err(error) => return Err(error),
                }
            }
            if !check.pending() || now < check.view.due_at_ms {
                continue;
            }
            let state = self.state()?;
            let approval = state.approvals.get(&check.approval).cloned();
            if let Some(approval) = &approval {
                if let Some(allow) = approval.decision {
                    let command = approval.payload["decision_command"]
                        .as_str()
                        .ok_or(E::CorruptStore)?;
                    match self.approve_scheduled_check(command, &approval.id, allow) {
                        Ok(()) => {}
                        Err(
                            E::InvalidTransition
                            | E::BudgetExhausted
                            | E::ReportedBudgetExhausted
                            | E::AuthorizationRequired,
                        ) => {}
                        Err(error) => return Err(error),
                    }
                    continue;
                }
            }
            let hold = self.check_hold(&check)?;
            if hold.is_some_and(|reason| !matches!(reason, "conversation_paused" | "task_paused")) {
                check.view.state = ScheduledCheckState::Held;
                check.view.reason = hold.map(str::to_owned);
                self.conversation.save_check(&mut check)?;
                continue;
            }
            let fine = check.view.created_mode == ControlMode::Fine
                || state.mode == ControlMode::Fine
                || approval.is_some();
            if fine {
                let payload = json!({"check_id":check.view.check_id,"task":check.view.task_id,"run":check.view.run_id,"revision":check.view.revision,"due_at_ms":check.view.due_at_ms,"check_text":check.view.text,"allow_available":hold.is_none()});
                if approval.is_none() {
                    self.conversation.decide(&format!("{}-proposed",check.approval),None,&payload,|state|{state.approvals.insert(check.approval.clone(),Approval{id:check.approval.clone(),task_id:Some(check.view.task_id.clone()),instance_id:check.view.instance_id.clone(),kind:"scheduled_check".into(),summary:format!("原任务当前运行的一次检查已到期：任务 {}，r{}，运行 {}\n{}\n沿用原 Run 的工具、成员与剩余预算；这次确认只批准这一项检查输入。",check.view.task_id,check.view.revision,check.view.run_id,check.view.text),payload:payload.clone(),decision:None});Ok(())})?;
                } else if approval.as_ref().is_some_and(|approval| {
                    approval.payload["allow_available"] != json!(hold.is_none())
                }) {
                    let command = fresh_id("check-admission-")?;
                    self.conversation
                        .decide(&command, None, &payload, |state| {
                            let approval = state
                                .approvals
                                .get_mut(&check.approval)
                                .ok_or(E::NotFound)?;
                            approval.payload["allow_available"] = json!(hold.is_none());
                            Ok(())
                        })?;
                }
                check.view.state = ScheduledCheckState::AwaitingApproval;
                check.view.approval_id = Some(check.approval.clone());
                check.view.reason = hold.map(str::to_owned);
                self.conversation.save_check(&mut check)?;
            } else if let Some(reason) = hold {
                check.view.state = ScheduledCheckState::Held;
                check.view.reason = Some(reason.into());
                self.conversation.save_check(&mut check)?;
            } else if !queued_input {
                self.enqueue_check(&mut check)?;
            }
        }
        Ok(())
    }

    /// Used by live, parked and restart wake paths before native admission.
    pub(crate) fn scheduled_check_input_allowed(&self, message: &ChatMessage) -> Result<bool, E> {
        let Some(id) = self
            .conversation
            .control_record::<String>("scheduled_check_input", &message.id)?
        else {
            return Ok(true);
        };
        let check = self
            .conversation
            .control_record::<ScheduledCheck>("scheduled_check", &id)?
            .ok_or(E::CorruptStore)?;
        if message.id != check.input_id()
            || message.author != MessageAuthor::User
            || message.kind != MessageKind::Text
            || message.task_id.as_ref() != Some(&check.view.task_id)
            || message.run_id.as_ref() != Some(&check.view.run_id)
            || message.target_run.as_ref() != Some(&check.view.run_id)
            || message.recipient.as_ref() != Some(&check.view.instance_id)
            || message.text != check.input_text()
        {
            return Err(E::CorruptStore);
        }
        if matches!(
            check.view.state,
            ScheduledCheckState::Cancelled | ScheduledCheckState::DeliveryFailed
        ) {
            return Ok(false);
        }
        match self.check_user_proof(&check) {
            Ok(()) => {}
            Err(E::AuthorizationRequired) => return Ok(false),
            Err(error) => return Err(error),
        }
        Ok(now_ms().is_some_and(|now| now >= check.view.due_at_ms)
            && self.check_hold(&check)?.is_none())
    }

    pub(crate) fn scheduled_check_approval_configuration(
        &self,
        approval: &Approval,
    ) -> Result<ApprovalConfiguration, E> {
        let id = approval.payload["check_id"]
            .as_str()
            .ok_or(E::CorruptStore)?;
        let check = self
            .conversation
            .control_record::<ScheduledCheck>("scheduled_check", id)?
            .ok_or(E::CorruptStore)?;
        let blocker = self
            .check_hold(&check)?
            .map(check_reason)
            .map(str::to_owned);
        Ok(ApprovalConfiguration {
            plan_blocker: blocker,
            deny_available: check.view.can_cancel && approval.decision.is_none(),
            ..Default::default()
        })
    }
}

fn check_reason(code: &str) -> &'static str {
    match code {
        "task_ended" => "原任务已结束；先在原任务中明确重新打开或继续，再重新预约。",
        "run_ended" => "原运行已真正结束；先继续原任务并选择新运行，再重新预约。",
        "revision_changed" => "原任务要求已修订；检查仍绑定旧修订，请核对原任务后重新预约。",
        "revision_authorization" => "原运行尚未获准采用这一修订，请先完成原修订的批准与采用。",
        "assignment_changed" | "member_assignment" | "member_source_pending" => {
            "原 @ 派工来源需要确认或已改变，请在原任务中核对。"
        }
        "session_changed" => {
            "原登记会话已改为其他运行，不能为检查另选会话；请核对原任务后重新预约。"
        }
        "session_reconcile" | "input_reconcile" => {
            "原会话或输入结果待核对，处理原运行的恢复要求后才能检查。"
        }
        "run_stopping" => "原运行正在停止，等准确退出并核对原任务后再预约。",
        "conversation_paused" => "对话已暂停，保留到期项，恢复后按原授权推进。",
        "task_paused" => "任务已暂停，保留到期项，恢复原任务后按原授权推进。",
        "authorization_required" => "本对话的原生配置或模型授权已关闭，请先核对原授权。",
        "project_budget" | "budget" => {
            "原对话或原 Run 的轮次预算已用尽；需要用户为原对象追加预算。"
        }
        "reported_budget" | "cost_reservation" | "usage_unknown" => {
            "原用量预算阻断了这次检查，请先核对原预算与用量。"
        }
        "resume_required" => "原登记会话需要恢复，请在原运行的恢复入口处理。",
        "session_unregistered" => "原运行尚无准确登记的原生会话，请先完成启动或恢复。",
        "dependencies" => "原任务依赖尚未满足，检查保留到依赖满足后。",
        "user_cancelled" => "你已取消本次预约。",
        "user_denied" => "你未批准本次到期检查。",
        "input_too_long" => "检查内容与原对象标识的总输入超过 16 KiB；请删减内容后重新预约。",
        "input_invalid" => "本次检查输入不符合原运行的发送要求；请核对内容后重新预约。",
        _ => "原运行的执行准入尚未满足，请核对原任务与运行。",
    }
}

impl ConversationStore {
    fn create_scheduled_check(&mut self, check: &ScheduledCheck) -> Result<(), E> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut state: LabState = decode(&tx.query_row(
            "SELECT state FROM lab_state WHERE singleton=1",
            [],
            |row| row.get::<_, String>(0),
        )?)?;
        if state.version != check.expected {
            return Err(E::VersionConflict);
        }
        if state.pending_handoff.is_some() {
            return Err(E::CoordinatorLocked);
        }
        if tx
            .query_row(
                "SELECT 1 FROM execution_control_records WHERE kind='scheduled_check' AND id=?1",
                [&check.view.check_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
        {
            return Err(E::IdempotencyConflict);
        }
        tx.execute(
            "INSERT INTO execution_control_records(kind,id,record) VALUES('scheduled_check',?1,?2)",
            params![check.view.check_id, encode(check)?],
        )?;
        state.version = state.version.checked_add(1).ok_or(E::CorruptStore)?;
        tx.execute(
            "UPDATE lab_state SET state=?1 WHERE singleton=1",
            [encode(&state)?],
        )?;
        tx.execute(
            "INSERT INTO lab_commands(id,request) VALUES(?1,?2)",
            params![
                check.command,
                encode(&(Some(check.expected), ("schedule_check", &check.request)))?
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn check_records(&self, task: Option<&str>, pending: bool) -> Result<Vec<ScheduledCheck>, E> {
        let mut statement=self.connection.prepare("SELECT record FROM execution_control_records WHERE kind='scheduled_check' AND (?1 IS NULL OR json_extract(record,'$.view.task_id')=?1) AND (?2=0 OR json_extract(record,'$.view.state') NOT IN('turn_ended','delivery_failed','cancelled')) ORDER BY id")?;
        statement
            .query_map(params![task, pending], |row| row.get::<_, String>(0))?
            .map(|row| decode(&row?))
            .collect()
    }

    fn save_check(&mut self, check: &mut ScheduledCheck) -> Result<(), E> {
        if let Some(saved) =
            self.control_record::<ScheduledCheck>("scheduled_check", &check.view.check_id)?
            && encode(&saved)? == encode(check)?
        {
            return Ok(());
        }
        check.view.observed_at_ms = now_ms();
        self.save_control_record("scheduled_check", &check.view.check_id, check)
    }

    fn finish_unadmitted_check(&mut self, check: &mut ScheduledCheck) -> Result<(), E> {
        check.view.observed_at_ms = now_ms();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        fail_check_message(&tx, check)?;
        tx.execute(
            "UPDATE execution_control_records SET record=?1 WHERE kind='scheduled_check' AND id=?2",
            params![encode(check)?, check.view.check_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn cancel_scheduled_check(
        &mut self,
        command: &str,
        expected: u64,
        check: &ScheduledCheck,
    ) -> Result<(), E> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut state: LabState = decode(&tx.query_row(
            "SELECT state FROM lab_state WHERE singleton=1",
            [],
            |row| row.get::<_, String>(0),
        )?)?;
        if state.version != expected {
            return Err(E::VersionConflict);
        }
        if state.pending_handoff.is_some() {
            return Err(E::CoordinatorLocked);
        }
        fail_check_message(&tx, check)?;
        if let Some(approval) = state.approvals.get_mut(&check.approval) {
            approval.payload["invalidated"] = json!(true);
            approval.payload["resolved"] = json!(true);
            crate::activity_store::sync_approval(&tx, approval)?;
        }
        tx.execute(
            "UPDATE execution_control_records SET record=?1 WHERE kind='scheduled_check' AND id=?2",
            params![encode(check)?, check.view.check_id],
        )?;
        state.version = state.version.checked_add(1).ok_or(E::CorruptStore)?;
        tx.execute(
            "UPDATE lab_state SET state=?1 WHERE singleton=1",
            [encode(&state)?],
        )?;
        tx.execute(
            "INSERT INTO lab_commands(id,request) VALUES(?1,?2)",
            params![
                command,
                encode(&(Some(expected), ("cancel_check", &check.view.check_id)))?
            ],
        )?;
        tx.commit()?;
        Ok(())
    }
}

fn fail_check_message(tx: &rusqlite::Transaction<'_>, check: &ScheduledCheck) -> Result<(), E> {
    let Some(id) = &check.view.message_id else {
        return Ok(());
    };
    if *id != check.input_id() {
        return Err(E::CorruptStore);
    }
    let Some(record) = tx
        .query_row("SELECT record FROM messages WHERE id=?1", [id], |row| {
            row.get::<_, String>(0)
        })
        .optional()?
    else {
        return Ok(());
    };
    let mut message: ChatMessage = decode(&record)?;
    if message.author != MessageAuthor::User
        || message.task_id.as_ref() != Some(&check.view.task_id)
        || message.run_id.as_ref() != Some(&check.view.run_id)
        || message.target_run.as_ref() != Some(&check.view.run_id)
        || message.text != check.input_text()
    {
        return Err(E::CorruptStore);
    }
    if message.delivery == MessageDelivery::Failed && message.turn_id.is_none() {
        return Ok(());
    }
    if message.delivery != MessageDelivery::Queued || message.turn_id.is_some() {
        return Err(E::InvalidTransition);
    }
    message.delivery = MessageDelivery::Failed;
    tx.execute(
        "UPDATE messages SET delivery='failed',record=?1,rev=?2 WHERE id=?3",
        params![encode(&message)?, next_value(tx, "rev")?, id],
    )?;
    Ok(())
}
