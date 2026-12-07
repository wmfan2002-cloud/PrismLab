use crate::{CollaborationError as E, *};
use prismlab_application::{DeliveryState, HandoffTask};
use prismlab_domain::{TaskId, TaskStatus};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::atomic::Ordering;

pub(crate) const HANDOFF_WITHDRAWAL_PREFIX: &str = "handoff-withdrawn-";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffIdentity {
    pub instance_id: String,
    pub label: String,
    pub version: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffBlocker {
    pub code: String,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub detail: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffAction {
    pub kind: String,
    pub run_id: Option<String>,
    pub authorization_id: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffTaskPreview {
    pub task_id: String,
    pub title: String,
    pub version: String,
    pub revision: u32,
    pub status: String,
    pub transfer: bool,
    pub from_instance_id: Option<String>,
    pub to_instance_id: Option<String>,
    pub actions: Vec<HandoffAction>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoordinatorPreview {
    pub project_id: String,
    pub version: String,
    pub from: Option<HandoffIdentity>,
    pub to: Option<HandoffIdentity>,
    pub executor_ids: Vec<String>,
    pub mode: ControlMode,
    pub requires_handoff: bool,
    pub blockers: Vec<HandoffBlocker>,
    pub tasks: Vec<HandoffTaskPreview>,
    pub summary: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandoffConfirmation {
    pub expected_preview: CoordinatorPreview,
    pub note: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingHandoff {
    pub command_id: String,
    pub confirmation: HandoffConfirmation,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffContextStatus {
    Pending,
    Delivered,
    Processed,
    Superseded,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffContext {
    pub command_id: String,
    pub from_instance_id: Option<String>,
    pub to_instance_id: Option<String>,
    pub task_ids: Vec<String>,
    pub summary: String,
    pub note: String,
    pub status: HandoffContextStatus,
    pub turn_id: Option<String>,
}

fn blocker(code: &str, task: Option<&str>, run: Option<&str>, detail: &str) -> HandoffBlocker {
    HandoffBlocker {
        code: code.into(),
        task_id: task.map(Into::into),
        run_id: run.map(Into::into),
        detail: detail.into(),
    }
}

impl ProjectController {
    /// Direct selection and legacy confirmation share the durable handoff
    /// transaction; no user confirmation is needed to change the coordinator.
    pub(crate) fn legacy_empty_handoff(
        &mut self,
        command: &str,
        expected: u64,
        instance: Option<String>,
        executors: Vec<String>,
        mode: ControlMode,
    ) -> Result<bool, E> {
        type Saved = (
            Option<String>,
            Vec<String>,
            ControlMode,
            u64,
            HandoffConfirmation,
        );
        if let Some((saved_to, saved_executors, saved_mode, saved_version, confirmation)) = self
            .conversation
            .tool_request::<Saved>(&format!("handoff-{command}"))?
        {
            if saved_to != instance
                || saved_executors != executors
                || saved_mode != mode
                || saved_version != expected
            {
                return Err(E::IdempotencyConflict);
            }
            self.confirm_coordinator_handoff(
                command,
                expected,
                instance,
                executors,
                mode,
                confirmation,
            )?;
            return Ok(true);
        }
        let preview = self.coordinator_preview(instance.as_deref(), executors.clone(), mode)?;
        if preview.from.as_ref().map(|from| from.instance_id.as_str()) == instance.as_deref() {
            return Ok(false);
        }
        if !preview.blockers.is_empty() {
            return Err(E::CoordinatorLocked);
        }
        self.confirm_coordinator_handoff(
            command,
            expected,
            instance,
            executors,
            mode,
            HandoffConfirmation {
                expected_preview: preview,
                note: String::new(),
            },
        )?;
        Ok(true)
    }

    pub(crate) fn ensure_handoff_idle(&self) -> Result<(), E> {
        if self.state()?.pending_handoff.is_some() {
            Err(E::CoordinatorLocked)
        } else {
            Ok(())
        }
    }

    pub fn coordinator_preview(
        &self,
        instance: Option<&str>,
        executors: Vec<String>,
        mode: ControlMode,
    ) -> Result<CoordinatorPreview, E> {
        let state = self.state()?;
        if executors.len() > 16
            || executors.iter().collect::<BTreeSet<_>>().len() != executors.len()
        {
            return Err(E::InvalidInput);
        }
        if executors.iter().any(|id| !state.instances.contains_key(id)) {
            return Err(E::NotFound);
        }
        let identity = |id: &str| -> Result<HandoffIdentity, E> {
            let agent = state.instances.get(id).ok_or(E::NotFound)?;
            Ok(HandoffIdentity {
                instance_id: id.into(),
                label: agent.label.clone(),
                version: agent.version.to_string(),
            })
        };
        let from = state
            .coordinator
            .as_ref()
            .map(|c| identity(&c.instance_id))
            .transpose()?;
        let to = instance.map(identity).transpose()?;
        let changed = from.as_ref().map(|c| c.instance_id.as_str()) != instance;
        let blockers = self.handoff_blockers()?;
        let mut tasks = vec![];
        let mut task_summary = vec![];
        let mut after = None;
        loop {
            let page = self
                .application
                .task_page(after.as_deref(), 256)
                .map_err(app_error)?;
            after = page.next_after;
            for view in page.items {
                let task = view.task;
                let terminal =
                    matches!(task.status(), TaskStatus::Completed | TaskStatus::Cancelled);
                let untouched = task.submissions().is_empty()
                    && task.reviews().is_empty()
                    && task.runs().iter().all(|r| {
                        !r.started
                            && !r.delivered
                            && r.exit.is_none()
                            && r.adopted_revisions.is_empty()
                    });
                let mut safe = untouched;
                for run in task.runs() {
                    safe &= self
                        .application
                        .run_never_started(task.id(), run.id.as_str())
                        .map_err(app_error)?;
                }
                let transfer = changed && !terminal && safe;
                let mut actions = vec![];
                if transfer {
                    for grant in task
                        .authorizations()
                        .iter()
                        .filter(|g| g.used_by.is_none() && g.revoked.is_none())
                    {
                        actions.push(HandoffAction {
                            kind: "revoke_authorization".into(),
                            run_id: None,
                            authorization_id: Some(grant.id.as_str().into()),
                        });
                    }
                    for run in task.runs().iter().filter(|r| r.withdrawal.is_none()) {
                        actions.push(HandoffAction {
                            kind: "withdraw_dispatch".into(),
                            run_id: Some(run.id.as_str().into()),
                            authorization_id: None,
                        });
                    }
                    actions.push(HandoffAction {
                        kind: "rebind".into(),
                        run_id: None,
                        authorization_id: None,
                    });
                    let r = &task.current_revision().requirements;
                    task_summary.push(format!(
                        "任务 {}（修订 {}，{}）：{}\n范围：{}\n交付：{}\n验收：{}",
                        task.id().as_str(),
                        task.current_revision().number.get(),
                        status(task.status()),
                        r.goal(),
                        r.work_scope(),
                        r.deliverables().join("；"),
                        r.acceptance_criteria().join("；")
                    ));
                }
                tasks.push(HandoffTaskPreview {
                    task_id: task.id().as_str().into(),
                    title: task.current_revision().requirements.goal().into(),
                    version: view.version.to_string(),
                    revision: task.current_revision().number.get(),
                    status: status(task.status()).into(),
                    transfer,
                    from_instance_id: task.coordinator().map(|c| c.as_str().into()),
                    to_instance_id: if changed {
                        instance.map(Into::into)
                    } else {
                        task.coordinator().map(|c| c.as_str().into())
                    },
                    actions,
                });
            }
            if after.is_none() {
                break;
            }
        }
        let requires_handoff = changed && !blockers.is_empty();
        let mut summary = format!(
            "主控交接：{} → {}。仅转交可证实未开始的工作；后续执行须重新授权，暂停和预算保持不变。\n{}",
            from.as_ref()
                .map(|x| x.label.as_str())
                .unwrap_or("用户直接操作"),
            to.as_ref()
                .map(|x| x.label.as_str())
                .unwrap_or("用户直接操作"),
            task_summary.join("\n\n")
        );
        for prior in &state.handoffs {
            if matches!(prior.status, HandoffContextStatus::Pending) && prior.turn_id.is_none() {
                summary.push_str(&format!(
                    "\n\n尚未投递的前次交接 {}：\n{}\n补充：{}",
                    prior.command_id, prior.summary, prior.note
                ));
            }
        }
        if changed
            && to.is_some()
            && let Some(from) = &from
        {
            summary.push_str("\n\n本对话交接上下文：\n");
            summary.push_str(&self.recovery_digest(&from.instance_id, None)?);
        }
        summary = summary.chars().take(24_000).collect();
        Ok(CoordinatorPreview {
            project_id: state.project_id,
            version: state.version.to_string(),
            from,
            to,
            executor_ids: executors,
            mode,
            requires_handoff,
            blockers,
            tasks,
            summary,
        })
    }

    pub(crate) fn handoff_blockers(&self) -> Result<Vec<HandoffBlocker>, E> {
        let state = self.state()?;
        let mut blockers = vec![];
        for turn in self
            .conversation
            .active_turns()?
            .into_iter()
            .filter(|turn| {
                turn.role == MessageAuthor::Coordinator
                    && turn.task_id.is_none()
                    && matches!(
                        turn.state,
                        TurnState::Writing | TurnState::Accepted | TurnState::Running
                    )
            })
        {
            blockers.push(blocker(
                "active_turn",
                turn.task_id.as_deref(),
                turn.run_id.as_deref(),
                "主控正在响应，响应结束后可切换。",
            ));
        }
        if state.approvals.values().any(|a| {
            let live = state.coordinator.as_ref().is_some_and(|coordinator| {
                a.instance_id == coordinator.instance_id
                    && coordinator.session_id.as_ref().is_some_and(|session| {
                        a.payload["session"] == *session
                            && self
                                .channels
                                .get(session)
                                .is_some_and(|channel| !channel.closed && !channel.failed)
                    })
            });
            live && a.payload["request_id"].is_string()
                && a.decision.is_none()
                && a.payload["resolved"] != true
                && a.payload["invalidated"] != true
        }) {
            blockers.push(blocker(
                "pending_approval",
                None,
                None,
                "主控进程正在等待原生权限答复。",
            ));
        }
        Ok(blockers)
    }

    /// Input the coordinator has not finished with: queued, being written or
    /// processed, or of unknown delivery. Final deliveries and progress-only
    /// feedback (see `wake`) are not pending work.
    fn coordinator_input_blockers(&self, state: &LabState) -> Result<Vec<HandoffBlocker>, E> {
        let mut blockers = vec![];
        if let Some(coordinator) = &state.coordinator
            && self.coordinator_inputs_open(&coordinator.instance_id)?
        {
            blockers.push(blocker(
                "pending_input",
                None,
                None,
                "原主控仍有尚未处理的用户输入或反馈。",
            ));
        }
        if self.conversation.unfinished_input_decisions()? {
            blockers.push(blocker(
                "pending_input",
                None,
                None,
                "已保存的输入决定尚未完成持久投递，请重试原输入命令。",
            ));
        }
        Ok(blockers)
    }

    /// Deliveries in flight or of unknown result, and coordinator feedback
    /// not yet delivered that needs its handling.
    fn outbox_blockers(&self) -> Result<Vec<HandoffBlocker>, E> {
        let mut blockers = vec![];
        for delivery in [
            DeliveryState::Queued,
            DeliveryState::Claimed,
            DeliveryState::Writing,
            DeliveryState::Written,
            DeliveryState::Reconcile,
        ] {
            let mut after = None;
            loop {
                let page = self
                    .application
                    .outbox_page(delivery, after, 256)
                    .map_err(app_error)?;
                after = page.next_after;
                for record in page.items {
                    let unknown = matches!(
                        delivery,
                        DeliveryState::Writing | DeliveryState::Written | DeliveryState::Reconcile
                    );
                    let feedback = record.message.kind
                        == prismlab_application::MessageKind::Feedback
                        && matches!(
                            record.message.recipient,
                            prismlab_application::Recipient::Instance(_)
                        );
                    // Undelivered progress waits for the next actionable
                    // input; it does not await the coordinator's handling.
                    if unknown
                        || feedback
                            && (delivery != DeliveryState::Queued
                                || self.progress_record(&record.message)?.is_none())
                    {
                        blockers.push(blocker(
                            "pending_input",
                            Some(&record.message.task),
                            Some(&record.message.run),
                            "仍有未处理的反馈或结果未知的投递。",
                        ));
                    }
                }
                if after.is_none() {
                    break;
                }
            }
        }
        Ok(blockers)
    }

    /// Why the executor roster cannot change now, if anything prevents it.
    /// Keeping the same coordinator and mode is not a coordinator change:
    /// tasks in progress, questions and approvals stay with that coordinator,
    /// so only a pending handoff and input it has not finished with block.
    pub fn roster_lock_reason(&self) -> Result<Option<String>, E> {
        let state = self.state()?;
        if state.pending_handoff.is_some() {
            return Ok(Some("主控交接尚未完成，请重试原确认请求。".into()));
        }
        let mut blockers = self.coordinator_input_blockers(&state)?;
        blockers.extend(self.outbox_blockers()?);
        Ok(blockers.into_iter().next().map(|b| b.detail))
    }

    pub fn confirm_coordinator_handoff(
        &mut self,
        command: &str,
        expected: u64,
        instance: Option<String>,
        executors: Vec<String>,
        mode: ControlMode,
        confirmation: HandoffConfirmation,
    ) -> Result<(), E> {
        let result = self.confirm_coordinator_handoff_inner(
            command,
            expected,
            instance,
            executors,
            mode,
            confirmation,
        );
        if result.is_err()
            && self
                .state()?
                .pending_handoff
                .as_ref()
                .is_some_and(|pending| pending.command_id == command)
        {
            self.conversation
                .decide(&fresh_id("handoff-unfence-")?, None, &command, |state| {
                    state.pending_handoff = None;
                    Ok(())
                })?;
        }
        self.handoff_fence.store(false, Ordering::SeqCst);
        result
    }

    fn confirm_coordinator_handoff_inner(
        &mut self,
        command: &str,
        expected: u64,
        instance: Option<String>,
        executors: Vec<String>,
        mode: ControlMode,
        confirmation: HandoffConfirmation,
    ) -> Result<(), E> {
        valid_id(command)?;
        if confirmation.note.len() > 16 * 1024 {
            return Err(E::InvalidInput);
        }
        let request = (&instance, &executors, mode, expected, &confirmation);
        let key = format!("handoff-{command}");
        let continuing = self
            .conversation
            .tool_request::<serde_json::Value>(&key)?
            .is_some();
        if self.conversation.tool_result(&key, &request)?.is_some() {
            self.publish_handoff_withdrawals(&key, &confirmation.expected_preview.tasks)?;
            return Ok(());
        }
        let current = self.state()?;
        if current.handoffs.iter().any(|h| h.command_id == command) {
            self.conversation.begin_tool(&key, &request)?;
            self.publish_handoff_withdrawals(&key, &confirmation.expected_preview.tasks)?;
            self.conversation
                .finish_tool(&key, &serde_json::json!(true))?;
            return Ok(());
        }
        if let Some(pending) = &current.pending_handoff {
            if pending.command_id != command || pending.confirmation != confirmation {
                return Err(E::CoordinatorLocked);
            }
        } else {
            if let Some(instance) = &instance {
                self.ensure_coordinator_capable(instance)?;
            }
            let preview = self.coordinator_preview(instance.as_deref(), executors.clone(), mode)?;
            if !continuing
                && (preview != confirmation.expected_preview || current.version != expected)
            {
                return Err(E::VersionConflict);
            }
            if continuing && preview.from != confirmation.expected_preview.from {
                return Err(E::VersionConflict);
            }
            if !preview.blockers.is_empty() {
                return Err(E::CoordinatorLocked);
            }
        }
        let preview = &confirmation.expected_preview;
        if preview.to.as_ref().map(|c| &c.instance_id) != instance.as_ref()
            || preview.executor_ids != executors
            || preview.mode != mode
            || preview.version != expected.to_string()
        {
            return Err(E::IdempotencyConflict);
        }
        self.conversation.begin_tool(&key, &request)?;
        self.conversation
            .decide(&format!("{key}-fence"), None, &confirmation, |state| {
                state.pending_handoff = Some(PendingHandoff {
                    command_id: command.into(),
                    confirmation: confirmation.clone(),
                });
                Ok(())
            })?;
        self.handoff_fence.store(true, Ordering::SeqCst);
        if let Some(session) = current
            .coordinator
            .as_ref()
            .and_then(|c| c.session_id.as_ref())
            && self
                .channels
                .get(session)
                .is_some_and(|c| !c.closed && c.turn.is_none())
        {
            // Closing continues on normal ticks; selection is committed now.
            // A positively observed exit also resolves an already-gone peer.
            if let Err(error) = self.close_channel(session) {
                if self
                    .channels
                    .get(session)
                    .is_some_and(|channel| channel.closed)
                {
                    // The shutdown observation already recorded its closure.
                } else {
                    self.conversation.decide(
                        &format!("{key}-unfence"),
                        None,
                        &command,
                        |state| {
                            state.pending_handoff = None;
                            Ok(())
                        },
                    )?;
                    self.handoff_fence.store(false, Ordering::SeqCst);
                    return Err(error);
                }
            }
        }
        if !self.handoff_blockers()?.is_empty() {
            return Err(E::CoordinatorLocked);
        }
        let credential = "handoff-user";
        self.add_principal(credential.into(), prismlab_application::Role::User)?;
        let tasks = preview
            .tasks
            .iter()
            .map(|t| {
                Ok(HandoffTask {
                    task_id: t.task_id.clone(),
                    version: t.version.parse().map_err(|_| E::InvalidInput)?,
                    transfer: t.transfer,
                })
            })
            .collect::<Result<Vec<_>, E>>()?;
        self.application
            .seamless_handoff_tasks(credential, &key, &tasks, instance.clone())
            .map_err(app_error)?;
        // Persist delta sources before clearing the cross-store handoff intent.
        // A retry reuses the application receipt and each original marker ID.
        self.publish_handoff_withdrawals(&key, &preview.tasks)?;
        let old = current.coordinator.as_ref().map(|c| c.instance_id.clone());
        if let (Some(from), Some(to)) = (old.as_deref(), instance.as_deref()) {
            self.conversation.retarget_coordinator_queue(from, to)?;
        }
        self.conversation.decide_with_visible_text_message(
            &format!("{key}-commit"),
            None,
            &confirmation,
            |state| {
                let Some(to) = instance.as_deref() else {
                    return Ok(None);
                };
                if state
                    .coordinator
                    .as_ref()
                    .is_some_and(|coordinator| coordinator.instance_id == to)
                {
                    return Ok(None);
                }
                let Some(new_instance) = state.instances.get(to) else {
                    return Ok(None);
                };
                let text = new_instance.model.as_deref().map_or_else(
                    || format!("已将主控切换为 {}", new_instance.label),
                    |model| format!("已将主控切换为 {} · {model}", new_instance.label),
                );
                Ok(Some(ChatMessage {
                    id: format!("{command}-coordinator-switch"),
                    sequence: 0,
                    author: MessageAuthor::Lab,
                    instance_id: Some(new_instance.instance_id.clone()),
                    task_id: None,
                    run_id: None,
                    kind: MessageKind::Status,
                    text,
                    delivery: MessageDelivery::Processed,
                    turn_id: None,
                    recipient: None,
                    source_outbox: None,
                    target_run: None,
                }))
            },
            |state| {
                for prior in &mut state.handoffs {
                    if prior.status == HandoffContextStatus::Pending && prior.turn_id.is_none() {
                        prior.status = HandoffContextStatus::Superseded;
                    }
                }
                state.handoffs.push(HandoffContext {
                    command_id: command.into(),
                    from_instance_id: old.clone(),
                    to_instance_id: instance.clone(),
                    task_ids: preview
                        .tasks
                        .iter()
                        .filter(|t| t.from_instance_id != t.to_instance_id)
                        .map(|t| t.task_id.clone())
                        .collect(),
                    summary: preview.summary.clone(),
                    note: confirmation.note.clone(),
                    status: HandoffContextStatus::Pending,
                    turn_id: None,
                });
                state.coordinator = instance.clone().map(|id| Coordinator {
                    instance_id: id,
                    session_id: None,
                });
                state.executor_ids = executors.clone();
                state.mode = mode;
                state.authorization.complete_initial_setup();
                state.pending_handoff = None;
                Ok(())
            },
        )?;
        self.handoff_fence.store(false, Ordering::SeqCst);
        self.conversation
            .finish_tool(&key, &serde_json::json!(true))?;
        Ok(())
    }

    fn publish_handoff_withdrawals(
        &mut self,
        command: &str,
        tasks: &[HandoffTaskPreview],
    ) -> Result<(), E> {
        for (task_index, expected) in tasks.iter().enumerate() {
            if !expected.transfer
                || !expected
                    .actions
                    .iter()
                    .any(|action| action.kind == "withdraw_dispatch")
            {
                continue;
            }
            let task_id = TaskId::new(&expected.task_id).map_err(|_| E::CorruptStore)?;
            let view = self.application.task(&task_id).map_err(app_error)?;
            let source = self
                .application
                .task_audit_command(&task_id, &format!("{command}-task-{task_index}"))
                .map_err(app_error)?;
            if source.operation != "coordinator_handoff" {
                return Err(E::CorruptStore);
            }
            for (action_index, action) in expected.actions.iter().enumerate() {
                if action.kind != "withdraw_dispatch" {
                    continue;
                }
                let run_id = action.run_id.as_deref().ok_or(E::CorruptStore)?;
                let run = view
                    .task
                    .runs()
                    .iter()
                    .find(|run| run.id.as_str() == run_id)
                    .ok_or(E::CorruptStore)?;
                if run.exit.is_some()
                    || run
                        .withdrawal
                        .as_ref()
                        .is_none_or(|withdrawal| withdrawal.command_id != command)
                {
                    return Err(E::CorruptStore);
                }
                self.conversation.append(ChatMessage {
                    id: format!(
                        "{HANDOFF_WITHDRAWAL_PREFIX}{}-{action_index}",
                        source.sequence
                    ),
                    sequence: 0,
                    author: MessageAuthor::Lab,
                    instance_id: Some(run.instance_id.as_str().into()),
                    task_id: Some(task_id.as_str().into()),
                    run_id: Some(run.id.as_str().into()),
                    kind: MessageKind::Status,
                    text: "主控交接已撤回此 Run 的未开始派发。".into(),
                    delivery: MessageDelivery::Processed,
                    turn_id: None,
                    recipient: None,
                    source_outbox: None,
                    target_run: None,
                })?;
            }
        }
        Ok(())
    }
}

impl ConversationStore {
    /// Only not-yet-admitted coordinator input moves. Task-targeted executor
    /// messages and previously delivered turns retain their original target.
    pub(crate) fn retarget_coordinator_queue(&mut self, from: &str, to: &str) -> Result<(), E> {
        let transaction = self.connection.transaction()?;
        let messages = {
            let mut query = transaction.prepare(
                "SELECT id,record FROM messages WHERE recipient=?1 AND delivery='queued'",
            )?;
            query
                .query_map([from], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        for (id, text) in messages {
            let mut message: ChatMessage = crate::store::decode(&text)?;
            if message.target_run.is_some() {
                continue;
            }
            message.recipient = Some(to.into());
            let rev = crate::activity_store::next_value(&transaction, "rev")?;
            transaction.execute(
                "UPDATE messages SET recipient=?1,record=?2,rev=?3 WHERE id=?4",
                rusqlite::params![to, crate::store::encode(&message)?, rev, id],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }
}

fn status(value: TaskStatus) -> &'static str {
    match value {
        TaskStatus::AwaitingAuthorization => "awaiting_authorization",
        TaskStatus::PendingExecution => "pending_execution",
        TaskStatus::Running => "running",
        TaskStatus::AwaitingReview => "awaiting_review",
        TaskStatus::Completed => "completed",
        TaskStatus::NeedsAttention => "needs_attention",
        TaskStatus::Paused => "paused",
        TaskStatus::Cancelled => "cancelled",
    }
}
