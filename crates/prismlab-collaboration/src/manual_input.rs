//! Explicit human steering has independent durable write and native receipts.
//! It reuses the admitted turn; peer messages remain in the ordinary queue.
use crate::{
    CollaborationError as E,
    activity_store::{next_value, now_ms},
    store::{decode, encode},
    *,
};
use prismlab_domain::{NativeSessionId, TaskControl, TaskId, TaskStatus};
use prismlab_host::{ChannelEvent, ChannelSteeringTarget};
use prismlab_runtime::process::WriteOutcome;
use rusqlite::{TransactionBehavior, params};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageTiming {
    #[default]
    Next,
    Current,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurrentTurnBinding {
    pub session_id: String,
    pub attempt_id: String,
    pub turn_id: String,
    pub instance_id: String,
    pub native_session_id: String,
    pub native_turn_id: String,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
}
impl CurrentTurnBinding {
    fn channel_target(&self) -> Result<ChannelSteeringTarget, E> {
        Ok(ChannelSteeringTarget {
            turn_key: self.turn_id.clone(),
            native_session: NativeSessionId::new(&self.native_session_id)
                .map_err(|_| E::InvalidInput)?,
            native_turn: self.native_turn_id.clone(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurrentInputState {
    Prepared,
    Attempting,
    AwaitingWrite,
    Written,
    Accepted,
    Processed,
    NotWritten,
    Rejected,
    Uncertain,
    NextTurn,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurrentInputWriteReceipt {
    Written,
    NotWritten,
    Uncertain,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurrentInputNativeReceipt {
    Accepted,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrentInputMirrorView {
    pub message_id: String,
    pub delivery: Option<MessageDelivery>,
    pub failure: Option<String>,
    pub observed_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrentInputView {
    pub target: CurrentTurnBinding,
    pub state: CurrentInputState,
    pub write_id: Option<u64>,
    pub write_receipt: Option<CurrentInputWriteReceipt>,
    pub native_receipt: Option<CurrentInputNativeReceipt>,
    pub rejection_code: Option<i64>,
    pub reason: Option<String>,
    pub created_at_ms: Option<u64>,
    pub observed_at_ms: Option<u64>,
    pub can_send_next: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator_mirror: Option<CurrentInputMirrorView>,
}
#[derive(Clone, Serialize, Deserialize)]
struct CurrentInput {
    message_id: String,
    view: CurrentInputView,
    #[serde(default)]
    moved_by: Option<String>,
    #[serde(default)]
    mirrored: bool,
    #[serde(default)]
    attempted: bool,
}

impl ProjectController {
    fn current_input_gate(&self, target: &CurrentTurnBinding) -> Result<(), E> {
        self.ensure_handoff_idle()?;
        let state = self.state()?;
        if self.shutdown_requested || state.control != LabControl::Active {
            return Err(E::CurrentTurnUnavailable);
        }
        if !state.authorization.native_config || !state.authorization.model_calls {
            return Err(E::AuthorizationRequired);
        }
        // The turn count is already admitted. Reported token/cost guards still
        // govern additional input into that same turn.
        if state.authorization.reported_budget.enabled()
            && self.conversation.reported_budget()?.blocked()
        {
            return Err(E::ReportedBudgetExhausted);
        }
        let active = self
            .channels
            .get(&target.session_id)
            .ok_or(E::CurrentTurnUnavailable)?;
        if active.closed
            || active.failed
            || active.closing
            || active.stopping()
            || active.stop_requested
            || active.interruption_requested()
            || active.context.summary_only
            || !active.confirmed
            || active.context.attempt_id != target.attempt_id
            || active.context.instance.instance_id != target.instance_id
            || active.turn.as_deref() != Some(&target.turn_id)
            || active.channel.steering_target().as_ref() != Some(&target.channel_target()?)
        {
            return Err(E::CurrentTurnUnavailable);
        }
        let turn = self.conversation.turn(&target.turn_id)?;
        if turn.session_id != target.session_id
            || turn.attempt_id != target.attempt_id
            || turn.instance_id != target.instance_id
            || turn.task_id != target.task_id
            || turn.run_id != target.run_id
            || turn.native_turn_id.as_deref() != Some(&target.native_turn_id)
            || !matches!(turn.state, TurnState::Accepted | TurnState::Running)
        {
            return Err(E::CurrentTurnUnavailable);
        }
        if let Some(worker) = &active.worker {
            if Some(&worker.task_id) != target.task_id.as_ref()
                || Some(&worker.run_id) != target.run_id.as_ref()
            {
                return Err(E::Forbidden);
            }
            let task = self
                .application
                .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?
                .task;
            let run = task
                .runs()
                .iter()
                .find(|run| run.id.as_str() == worker.run_id)
                .ok_or(E::CorruptStore)?;
            if task.control() != TaskControl::Active
                || matches!(task.status(), TaskStatus::Completed | TaskStatus::Cancelled)
                || !run.is_live()
                || run.review_closed
                || turn.revision != Some(task.current_revision().number.get())
                || turn.revision != Some(run.revision_for_progress().get())
                || turn.revision != Some(worker.revision)
                || self.member_worker_input_hold(worker)?.is_some()
            {
                return Err(E::InvalidTransition);
            }
            // This input reuses the original Run turn and its reservation.
            // The new-turn count/reservation gates do not apply again.
        } else if target.task_id.is_some()
            || target.run_id.is_some()
            || state.coordinator.as_ref().is_none_or(|coordinator| {
                coordinator.session_id.as_ref() != Some(&target.session_id)
                    || coordinator.instance_id != target.instance_id
            })
        {
            return Err(E::Forbidden);
        }
        Ok(())
    }

    /// A concrete native owner supplies this target, not a runtime-name flag.
    pub fn current_turn_target(
        &self,
        task: Option<&str>,
        run: Option<&str>,
    ) -> Result<Option<CurrentTurnBinding>, E> {
        for active in self.channels.values() {
            if active.worker.as_ref().map(|worker| worker.task_id.as_str()) != task
                || active.worker.as_ref().map(|worker| worker.run_id.as_str()) != run
            {
                continue;
            }
            if task.is_none() && active.role != MessageAuthor::Coordinator {
                continue;
            }
            let Some(native) = active.channel.steering_target() else {
                continue;
            };
            let target = CurrentTurnBinding {
                session_id: active.context.session_id.clone(),
                attempt_id: active.context.attempt_id.clone(),
                turn_id: native.turn_key,
                instance_id: active.context.instance.instance_id.clone(),
                native_session_id: native.native_session.as_str().into(),
                native_turn_id: native.native_turn,
                task_id: task.map(str::to_owned),
                run_id: run.map(str::to_owned),
            };
            return match self.current_input_gate(&target) {
                Ok(()) => Ok(Some(target)),
                Err(error @ (E::Storage | E::CorruptStore)) => Err(error),
                Err(_) => Ok(None),
            };
        }
        Ok(None)
    }

    pub fn send_current_message(
        &mut self,
        command: &str,
        expected: u64,
        text: &str,
        references: ResolvedMessageReferences,
        target: CurrentTurnBinding,
    ) -> Result<(), E> {
        if self.conversation.current_send_replay(
            command,
            expected,
            text,
            &references.references,
            &target,
        )? {
            let mut record = self
                .conversation
                .control_record::<CurrentInput>("current_input", command)?
                .ok_or(E::CorruptStore)?;
            return self.mirror_current_worker_input(&mut record, text);
        }
        valid_id(command)?;
        if references.references.is_empty() {
            valid_text(text)?
        } else if text.len() > 16000 || text.contains('\0') {
            return Err(E::InvalidInput);
        }
        references.validate()?;
        self.validate_user_message_references(&references.references)?;
        self.current_input_gate(&target)?;
        let source = self.conversation.current_member_source(
            &target.turn_id,
            command,
            &references.references.member_refs,
        )?;
        let coordinator_mirror = if target.task_id.is_some() {
            Some(CurrentInputMirrorView {
                message_id: self.conversation.worker_mirror_id(command, false)?,
                delivery: None,
                failure: None,
                observed_at_ms: None,
            })
        } else {
            None
        };
        let record = CurrentInput {
            message_id: command.into(),
            view: CurrentInputView {
                target: target.clone(),
                state: CurrentInputState::Prepared,
                write_id: None,
                write_receipt: None,
                native_receipt: None,
                rejection_code: None,
                reason: None,
                created_at_ms: now_ms(),
                observed_at_ms: now_ms(),
                can_send_next: true,
                coordinator_mirror,
            },
            moved_by: None,
            mirrored: target.task_id.is_none(),
            attempted: false,
        };
        self.conversation.prepare_current_input(
            command,
            expected,
            text,
            &references,
            &record,
            &source,
        )?;
        let mut record = record;
        let message = self.conversation.message(command)?;
        let payload = format!(
            "User supplement for the current admitted turn (message {command}; information only, requirements and authorization remain recorded separately):\n{}{}",
            message.text,
            self.conversation
                .message_reference_context(std::slice::from_ref(&message))?
        );
        record.view.state = CurrentInputState::Attempting;
        record.view.can_send_next = false;
        record.attempted = true;
        self.conversation
            .save_current_input(&record, MessageDelivery::Writing)?;
        let result = self
            .channels
            .get_mut(&target.session_id)
            .ok_or(E::CurrentInputUncertain)?
            .channel
            .steer(command, &target.channel_target()?, &payload);
        match result {
            Ok(write) => {
                record.view.write_id = Some(write);
                record.view.state = CurrentInputState::AwaitingWrite;
                self.conversation
                    .save_current_input(&record, MessageDelivery::Writing)?;
            }
            Err(E::CurrentInputUncertain) => {
                record.view.state = CurrentInputState::Uncertain;
                record.view.write_receipt = Some(CurrentInputWriteReceipt::Uncertain);
                record.view.reason = Some("native_receipt_unknown".into());
                self.conversation
                    .save_current_input(&record, MessageDelivery::Reconcile)?;
            }
            Err(error) => {
                record.view.state = CurrentInputState::NotWritten;
                record.view.write_receipt = Some(CurrentInputWriteReceipt::NotWritten);
                record.view.reason = Some(error.code().into());
                record.view.can_send_next = true;
                self.conversation
                    .save_current_input(&record, MessageDelivery::Failed)?;
            }
        }
        self.mirror_current_worker_input(&mut record, text)?;
        Ok(())
    }

    fn mirror_current_worker_input(
        &mut self,
        record: &mut CurrentInput,
        text: &str,
    ) -> Result<(), E> {
        if record.mirrored {
            return Ok(());
        }
        let target = record.view.target.clone();
        let (Some(task), Some(run)) = (target.task_id, target.run_id) else {
            return Ok(());
        };
        let view = self
            .application
            .task(&TaskId::new(&task).map_err(|_| E::CorruptStore)?)
            .map_err(app_error)?;
        let run_record = view
            .task
            .runs()
            .iter()
            .find(|record| record.id.as_str() == run)
            .ok_or(E::CorruptStore)?;
        if let Some(coordinator) = &run_record.coordinator {
            if record.view.coordinator_mirror.is_none() {
                // Older attempted inputs may already have the legacy mirror.
                // Keep its valid identity; an overlong suffix never existed
                // as a message and receives a durable legal identity now.
                record.view.coordinator_mirror = Some(CurrentInputMirrorView {
                    message_id: self
                        .conversation
                        .worker_mirror_id(&record.message_id, true)?,
                    delivery: None,
                    failure: None,
                    observed_at_ms: None,
                });
                self.persist_current_mirror(record)?;
            }
            let mirror_id = record
                .view
                .coordinator_mirror
                .as_ref()
                .ok_or(E::CorruptStore)?
                .message_id
                .clone();
            let result = self.conversation.append(ChatMessage {
                id: mirror_id,
                sequence: 0,
                author: MessageAuthor::User,
                instance_id: None,
                task_id: Some(task),
                run_id: Some(run.clone()),
                kind: MessageKind::Text,
                text: format!("用户要求将补充送到执行者当前轮（不改变任务要求）\n原消息：{}\n接收运行：{run}\n{text}", record.message_id),
                delivery: MessageDelivery::Queued,
                turn_id: None,
                recipient: Some(coordinator.as_str().into()),
                source_outbox: None,
                target_run: None,
            });
            let mirror = record
                .view
                .coordinator_mirror
                .as_mut()
                .ok_or(E::CorruptStore)?;
            mirror.observed_at_ms = now_ms();
            match result {
                Ok(message) => {
                    mirror.delivery = Some(message.delivery);
                    mirror.failure = None;
                }
                Err(error @ (E::InvalidInput | E::IdempotencyConflict)) => {
                    // This local mirror failure does not change the independent
                    // native-write or native-acceptance receipt on the input.
                    mirror.failure = Some(error.code().into());
                    return self.persist_current_mirror(record);
                }
                Err(error) => return Err(error),
            }
        } else {
            record.view.coordinator_mirror = None;
        }
        record.mirrored = true;
        self.persist_current_mirror(record)
    }

    fn persist_current_mirror(&mut self, record: &mut CurrentInput) -> Result<(), E> {
        let mut saved = self
            .conversation
            .control_record::<CurrentInput>("current_input", &record.message_id)?
            .ok_or(E::CorruptStore)?;
        saved.mirrored = record.mirrored;
        saved.view.coordinator_mirror = record.view.coordinator_mirror.clone();
        let delivery = self.conversation.message(&record.message_id)?.delivery;
        self.conversation.save_current_input(&saved, delivery)?;
        *record = saved;
        Ok(())
    }

    pub fn send_current_worker_message(
        &mut self,
        command: &str,
        task: &str,
        run: &str,
        text: &str,
        target: CurrentTurnBinding,
    ) -> Result<(), E> {
        if target.task_id.as_deref() != Some(task) || target.run_id.as_deref() != Some(run) {
            return Err(E::Forbidden);
        }
        let key = format!("user-worker-{command}");
        // This legacy worker entry has no version field. Save its exact first
        // observation, so uncertain retries retain the original command CAS.
        let expected = match self
            .conversation
            .control_record::<u64>("current_worker_version", &key)?
        {
            Some(version) => version,
            None => {
                let version = self.state()?.version;
                self.conversation
                    .save_control_record("current_worker_version", &key, &version)?;
                version
            }
        };
        self.send_current_message(
            &key,
            expected,
            text,
            ResolvedMessageReferences::default(),
            target,
        )
    }

    pub fn queue_current_input_next(
        &mut self,
        command: &str,
        expected: u64,
        message: &str,
    ) -> Result<(), E> {
        if self.conversation.decision_replay(
            command,
            Some(expected),
            &("current_input_next", message),
        )? {
            return Ok(());
        }
        self.ensure_handoff_idle()?;
        let record = self
            .conversation
            .control_record::<CurrentInput>("current_input", message)?
            .ok_or(E::NotFound)?;
        if !record.view.can_send_next
            || record.moved_by.is_some()
            || record.view.native_receipt == Some(CurrentInputNativeReceipt::Accepted)
        {
            return Err(E::CurrentInputUncertain);
        }
        let target = &record.view.target;
        if let (Some(task), Some(run)) = (&target.task_id, &target.run_id) {
            let view = self
                .application
                .task(&TaskId::new(task).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?;
            if view.task.control() == TaskControl::Cancelled
                || view
                    .task
                    .runs()
                    .iter()
                    .find(|record| record.id.as_str() == run)
                    .is_none_or(|record| !record.is_live() || record.review_closed)
            {
                return Err(E::InvalidTransition);
            }
        } else if self
            .state()?
            .coordinator
            .is_none_or(|coordinator| coordinator.instance_id != target.instance_id)
        {
            return Err(E::Forbidden);
        }
        self.conversation
            .queue_current_input_next(command, expected, record)
    }

    pub fn current_input_view(&self, message: &str) -> Result<Option<CurrentInputView>, E> {
        let Some(mut record) = self
            .conversation
            .control_record::<CurrentInput>("current_input", message)?
        else {
            return Ok(None);
        };
        if let Some(mirror) = &mut record.view.coordinator_mirror {
            mirror.delivery = match self.conversation.message(&mirror.message_id) {
                Ok(message) => Some(message.delivery),
                Err(E::NotFound) => None,
                Err(error) => return Err(error),
            };
        }
        Ok(Some(record.view))
    }

    pub(crate) fn current_input_event(
        &mut self,
        session: &str,
        event: ChannelEvent,
    ) -> Result<(), E> {
        let (id, target, write, receipt, native, code) = match event {
            ChannelEvent::SteeringWriteCompleted {
                input_id,
                target,
                write_id,
                outcome,
            } => (
                input_id,
                target,
                Some(write_id),
                Some(match outcome {
                    WriteOutcome::Written { .. } => CurrentInputWriteReceipt::Written,
                    WriteOutcome::NotWritten => CurrentInputWriteReceipt::NotWritten,
                    WriteOutcome::Indeterminate { .. } => CurrentInputWriteReceipt::Uncertain,
                }),
                None,
                None,
            ),
            ChannelEvent::SteeringAccepted { input_id, target } => (
                input_id,
                target,
                None,
                None,
                Some(CurrentInputNativeReceipt::Accepted),
                None,
            ),
            ChannelEvent::SteeringRejected {
                input_id,
                target,
                code,
            } => (
                input_id,
                target,
                None,
                None,
                Some(CurrentInputNativeReceipt::Rejected),
                Some(code),
            ),
            _ => return Err(E::InvalidInput),
        };
        let mut record = self
            .conversation
            .control_record::<CurrentInput>("current_input", &id)?
            .ok_or(E::CorruptStore)?;
        let active = self.channels.get(session).ok_or(E::CorruptStore)?;
        if record.view.target.session_id != session
            || record.view.target.attempt_id != active.context.attempt_id
            || record.view.target.channel_target()? != target
            || !record.attempted
        {
            return Err(E::CorruptStore);
        }
        if let Some(write) = write {
            if record.view.write_id.is_some_and(|saved| saved != write) {
                return Err(E::CorruptStore);
            }
            // The host's independent (input, target, write) receipt also
            // repairs a crash/failure after queueing but before saving the ID.
            record.view.write_id = Some(write);
        }
        if record.view.state == CurrentInputState::NextTurn {
            if native == Some(CurrentInputNativeReceipt::Accepted) {
                return Err(E::CorruptStore);
            }
            if let Some(receipt) = receipt {
                record.view.write_receipt = Some(receipt);
                self.conversation
                    .save_control_record("current_input", &id, &record)?;
            }
            return Ok(());
        }
        if let Some(receipt) = receipt {
            record.view.write_receipt = Some(receipt)
        }
        if let Some(native) = native {
            if record
                .view
                .native_receipt
                .is_some_and(|prior| prior != native)
            {
                return Err(E::CorruptStore);
            }
            record.view.native_receipt = Some(native)
        }
        record.view.rejection_code = code.or(record.view.rejection_code);
        let turn = self.conversation.turn(&record.view.target.turn_id)?;
        let ended = matches!(
            turn.state,
            TurnState::Completed | TurnState::Interrupted | TurnState::Failed
        );
        let needs_reconcile = matches!(turn.state, TurnState::Reconcile | TurnState::Abandoned);
        let delivery = match record.view.native_receipt {
            Some(CurrentInputNativeReceipt::Accepted) => {
                record.view.state = if needs_reconcile {
                    CurrentInputState::Uncertain
                } else if ended {
                    CurrentInputState::Processed
                } else {
                    CurrentInputState::Accepted
                };
                record.view.can_send_next = false;
                record.view.reason = needs_reconcile.then(|| "original_turn_reconcile".into());
                if needs_reconcile {
                    MessageDelivery::Reconcile
                } else if ended {
                    MessageDelivery::Processed
                } else {
                    MessageDelivery::Accepted
                }
            }
            Some(CurrentInputNativeReceipt::Rejected) => {
                record.view.state = CurrentInputState::Rejected;
                record.view.can_send_next = true;
                record.view.reason = Some("native_rejected".into());
                MessageDelivery::Failed
            }
            None => match record.view.write_receipt {
                Some(CurrentInputWriteReceipt::NotWritten) => {
                    record.view.state = CurrentInputState::NotWritten;
                    record.view.can_send_next = true;
                    record.view.reason = Some("not_written".into());
                    MessageDelivery::Failed
                }
                Some(CurrentInputWriteReceipt::Uncertain) => {
                    record.view.state = CurrentInputState::Uncertain;
                    record.view.can_send_next = false;
                    record.view.reason = Some("write_uncertain".into());
                    MessageDelivery::Reconcile
                }
                Some(CurrentInputWriteReceipt::Written) if !ended => {
                    record.view.state = CurrentInputState::Written;
                    record.view.can_send_next = false;
                    MessageDelivery::Writing
                }
                _ => {
                    record.view.state = CurrentInputState::Uncertain;
                    record.view.can_send_next = false;
                    record.view.reason = Some("native_receipt_unknown".into());
                    MessageDelivery::Reconcile
                }
            },
        };
        self.conversation.save_current_input(&record, delivery)
    }

    /// Native writes are never repeated by recovery. Only positively unwritten
    /// preparations can become eligible for the user's explicit next choice.
    pub(crate) fn recover_current_inputs(&mut self) -> Result<(), E> {
        let pending = self.conversation.pending_current_inputs()?;
        for mut record in pending {
            let text = self.conversation.message(&record.message_id)?.text;
            if record
                .view
                .coordinator_mirror
                .as_ref()
                .is_none_or(|mirror| mirror.failure.is_none())
            {
                self.mirror_current_worker_input(&mut record, &text)?;
            }
            let target = &record.view.target;
            let turn = self.conversation.turn(&target.turn_id)?;
            let ended = matches!(
                turn.state,
                TurnState::Completed | TurnState::Interrupted | TurnState::Failed
            );
            let needs_reconcile = matches!(turn.state, TurnState::Reconcile | TurnState::Abandoned);
            let exact = self.channels.get(&target.session_id).is_some_and(|active| {
                !active.closed
                    && !active.failed
                    && !active.stopping()
                    && active.context.attempt_id == target.attempt_id
                    && active.turn.as_deref() == Some(&target.turn_id)
            });
            if record.view.native_receipt == Some(CurrentInputNativeReceipt::Accepted) {
                if ended {
                    record.view.state = CurrentInputState::Processed;
                    record.view.reason = None;
                    self.conversation
                        .save_current_input(&record, MessageDelivery::Processed)?;
                } else if needs_reconcile
                    && (record.view.state != CurrentInputState::Uncertain
                        || record.view.reason.as_deref() != Some("original_turn_reconcile"))
                {
                    record.view.state = CurrentInputState::Uncertain;
                    record.view.reason = Some("original_turn_reconcile".into());
                    record.view.can_send_next = false;
                    self.conversation
                        .save_current_input(&record, MessageDelivery::Reconcile)?;
                }
                continue;
            }
            if exact && !ended && !needs_reconcile {
                continue;
            }
            if !matches!(
                record.view.state,
                CurrentInputState::Prepared
                    | CurrentInputState::Attempting
                    | CurrentInputState::AwaitingWrite
                    | CurrentInputState::Written
                    | CurrentInputState::Accepted
            ) {
                continue;
            }
            let delivery = if record.view.state == CurrentInputState::Prepared {
                record.view.state = CurrentInputState::NotWritten;
                record.view.write_receipt = Some(CurrentInputWriteReceipt::NotWritten);
                record.view.can_send_next = true;
                record.view.reason = Some("not_attempted_before_restart".into());
                MessageDelivery::Failed
            } else {
                record.view.state = CurrentInputState::Uncertain;
                record.view.can_send_next = false;
                record.view.reason = Some("native_receipt_unknown".into());
                MessageDelivery::Reconcile
            };
            self.conversation.save_current_input(&record, delivery)?;
        }
        Ok(())
    }
}

impl ConversationStore {
    pub fn current_send_replay(
        &self,
        command: &str,
        expected: u64,
        text: &str,
        references: &MessageReferences,
        target: &CurrentTurnBinding,
    ) -> Result<bool, E> {
        references.validate()?;
        if !self.decision_replay(
            command,
            Some(expected),
            &("send_current", text, references, target),
        )? {
            return Ok(false);
        }
        let saved = self
            .control_record::<CurrentInput>("current_input", command)?
            .ok_or(E::CorruptStore)?;
        if saved.view.target != *target
            || self.message_references(command)? != *references
            || self.message(command)?.text != text
        {
            return Err(E::IdempotencyConflict);
        }
        Ok(true)
    }

    fn prepare_current_input(
        &mut self,
        command: &str,
        expected: u64,
        text: &str,
        references: &ResolvedMessageReferences,
        record: &CurrentInput,
        source: &crate::mention_dispatch::AssignmentSource,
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
        let target = &record.view.target;
        let message = ChatMessage {
            id: command.into(),
            sequence: 0,
            author: MessageAuthor::User,
            instance_id: None,
            task_id: target.task_id.clone(),
            run_id: target.run_id.clone(),
            kind: MessageKind::Text,
            text: text.into(),
            delivery: MessageDelivery::Writing,
            turn_id: Some(target.turn_id.clone()),
            recipient: Some(target.instance_id.clone()),
            source_outbox: None,
            target_run: target.run_id.clone(),
        };
        tx.execute("INSERT INTO messages(seq,id,task,recipient,delivery,record,rev,observed_ms) VALUES(?1,?2,?3,?4,'writing',?5,?6,?7)",params![next_value(&tx,"order")?,command,message.task_id,message.recipient,encode(&message)?,next_value(&tx,"rev")?,now_ms()])?;
        crate::message_references::write_references(&tx, command, references)?;
        // The explicit next action must retain an omitted @ range inherited
        // from the admitted turn, not reinterpret it as an unrestricted send.
        tx.execute(
            "INSERT INTO member_assignment_sources(kind,id,record) VALUES('message',?1,?2)",
            params![command, encode(source)?],
        )?;
        tx.execute(
            "INSERT INTO execution_control_records(kind,id,record) VALUES('current_input',?1,?2)",
            params![command, encode(record)?],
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
                encode(&(
                    Some(expected),
                    ("send_current", text, &references.references, target)
                ))?
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn save_current_input(
        &mut self,
        record: &CurrentInput,
        delivery: MessageDelivery,
    ) -> Result<(), E> {
        let mut record = record.clone();
        record.view.observed_at_ms = now_ms();
        let source = if record.view.native_receipt == Some(CurrentInputNativeReceipt::Accepted) {
            Some(self.current_member_source(
                &record.view.target.turn_id,
                &record.message_id,
                &self.message_references(&record.message_id)?.member_refs,
            )?)
        } else {
            None
        };
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut message: ChatMessage = decode(&tx.query_row(
            "SELECT record FROM messages WHERE id=?1",
            [&record.message_id],
            |row| row.get::<_, String>(0),
        )?)?;
        message.delivery = delivery;
        tx.execute(
            "UPDATE messages SET delivery=?1,record=?2,rev=?3 WHERE id=?4",
            params![
                crate::store::delivery_name(delivery),
                encode(&message)?,
                next_value(&tx, "rev")?,
                record.message_id
            ],
        )?;
        if let Some(source) = source {
            let mut turn: ChatTurn = decode(&tx.query_row(
                "SELECT record FROM turns WHERE id=?1",
                [&record.view.target.turn_id],
                |row| row.get::<_, String>(0),
            )?)?;
            if !turn.messages.contains(&record.message_id) {
                turn.messages.push(record.message_id.clone());
                tx.execute(
                    "UPDATE turns SET record=?1,rev=?2 WHERE id=?3",
                    params![encode(&turn)?, next_value(&tx, "rev")?, turn.id],
                )?;
            }
            tx.execute("INSERT INTO member_assignment_sources(kind,id,record) VALUES('turn',?1,?2) ON CONFLICT(kind,id) DO UPDATE SET record=excluded.record",params![turn.id,encode(&source)?])?;
        }
        tx.execute(
            "UPDATE execution_control_records SET record=?1 WHERE kind='current_input' AND id=?2",
            params![encode(&record)?, record.message_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    fn pending_current_inputs(&self) -> Result<Vec<CurrentInput>, E> {
        let mut query=self.connection.prepare("SELECT record FROM execution_control_records WHERE kind='current_input' AND (json_extract(record,'$.view.state') IN('prepared','attempting','awaiting_write','written','accepted') OR (json_extract(record,'$.view.native_receipt')='accepted' AND json_extract(record,'$.view.state')='uncertain') OR (COALESCE(json_extract(record,'$.mirrored'),0)=0 AND json_extract(record,'$.view.coordinator_mirror.failure') IS NULL)) ORDER BY id")?;
        query
            .query_map([], |row| row.get::<_, String>(0))?
            .map(|row| decode(&row?))
            .collect()
    }

    fn queue_current_input_next(
        &mut self,
        command: &str,
        expected: u64,
        mut record: CurrentInput,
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
        let mut message: ChatMessage = decode(&tx.query_row(
            "SELECT record FROM messages WHERE id=?1",
            [&record.message_id],
            |row| row.get::<_, String>(0),
        )?)?;
        message.delivery = MessageDelivery::Queued;
        message.turn_id = None;
        record.view.state = CurrentInputState::NextTurn;
        record.view.can_send_next = false;
        record.view.observed_at_ms = now_ms();
        record.moved_by = Some(command.into());
        tx.execute(
            "UPDATE messages SET delivery='queued',record=?1,rev=?2 WHERE id=?3",
            params![
                encode(&message)?,
                next_value(&tx, "rev")?,
                record.message_id
            ],
        )?;
        tx.execute(
            "UPDATE execution_control_records SET record=?1 WHERE kind='current_input' AND id=?2",
            params![encode(&record)?, record.message_id],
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
                encode(&(Some(expected), ("current_input_next", &record.message_id)))?
            ],
        )?;
        tx.commit()?;
        Ok(())
    }
}
