//! Coordinator input consumption and recovery. A failed turn is history;
//! exact replay requires positive native non-receipt. Missing review/answer
//! decisions return as new bounded notes, not as repeated execution input.

use prismlab_application::{Command, FactKind, FeedbackTarget, ReviewPolicy};
use prismlab_domain::{TaskControl, TaskId, TaskStatus};
use rusqlite::{TransactionBehavior, params};
use serde_json::json;

use crate::{
    CollaborationError as E,
    activity_store::next_value,
    store::{decode, encode},
    *,
};

pub(crate) const RETURN_FOLLOW_UPS: u8 = 2;

pub(crate) fn proves_not_received(error: &TurnError) -> bool {
    matches!(
        error.code.as_str(),
        "pi_prompt_rejected" | "codex_turn_start_rejected"
    ) && !(error.code == "codex_turn_start_rejected"
        && error
            .message
            .as_deref()
            .is_some_and(|text| text.contains("agent acceptance")))
}

impl ConversationStore {
    pub fn turn_redeliverable(&self, turn: &ChatTurn) -> Result<bool, E> {
        if turn.role != MessageAuthor::Coordinator
            || turn.state != TurnState::Failed
            || !turn.redelivered.is_empty()
            || turn.messages.is_empty()
            || self
                .turn_error(&turn.id)?
                .as_ref()
                .is_none_or(|error| !proves_not_received(error))
        {
            return Ok(false);
        }
        for id in &turn.messages {
            let message = self.message(id)?;
            if message.delivery != MessageDelivery::Failed
                || message.turn_id.as_deref() != Some(&turn.id)
                || message.recipient.as_deref() != Some(&turn.instance_id)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn finish_input_redelivery(&mut self, turn_id: &str) -> Result<Vec<String>, E> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut turn: ChatTurn = decode(&tx.query_row(
            "SELECT record FROM turns WHERE id=?1",
            [turn_id],
            |row| row.get::<_, String>(0),
        )?)?;
        let mut state: LabState = decode(&tx.query_row(
            "SELECT state FROM lab_state WHERE singleton=1",
            [],
            |row| row.get::<_, String>(0),
        )?)?;
        if !state.input_redeliveries.contains(turn_id) {
            return Ok(turn.redelivered);
        }
        if turn.state != TurnState::Failed
            || turn.role != MessageAuthor::Coordinator
            || !turn.redelivered.is_empty()
        {
            return Err(E::InvalidTransition);
        }
        for id in &turn.messages {
            let mut message: ChatMessage = decode(&tx.query_row(
                "SELECT record FROM messages WHERE id=?1",
                [id],
                |row| row.get::<_, String>(0),
            )?)?;
            if message.delivery != MessageDelivery::Failed
                || message.turn_id.as_deref() != Some(turn_id)
                || message.recipient.as_deref() != Some(&turn.instance_id)
            {
                return Err(E::InvalidTransition);
            }
            message.delivery = MessageDelivery::Queued;
            message.turn_id = None;
            tx.execute(
                "UPDATE messages SET delivery='queued',record=?1,rev=?2 WHERE id=?3",
                params![encode(&message)?, next_value(&tx, "rev")?, id],
            )?;
        }
        turn.redelivered = turn.messages.clone();
        tx.execute(
            "UPDATE turns SET record=?1,rev=?2 WHERE id=?3",
            params![encode(&turn)?, next_value(&tx, "rev")?, turn_id],
        )?;
        state.input_redeliveries.remove(turn_id);
        state.version = state.version.checked_add(1).ok_or(E::CorruptStore)?;
        tx.execute(
            "UPDATE lab_state SET state=?1 WHERE singleton=1",
            [encode(&state)?],
        )?;
        tx.commit()?;
        Ok(turn.redelivered)
    }
}

impl ProjectController {
    /// User-requested exact redelivery after proven non-receipt. Paused input
    /// remains queued, and Fine returned material still uses a tool-free turn.
    pub fn redeliver_turn(&mut self, command: &str, expected: u64, turn_id: &str) -> Result<(), E> {
        if self
            .conversation
            .decision_replay(command, Some(expected), &("redeliver", turn_id))?
        {
            return self.reconcile_input_redeliveries();
        }
        let state = self.state()?;
        let turn = self.conversation.turn(turn_id)?;
        if state.pending_handoff.is_some()
            || state
                .coordinator
                .as_ref()
                .is_none_or(|lead| lead.instance_id != turn.instance_id)
            || !self.conversation.turn_redeliverable(&turn)?
        {
            return Err(E::InvalidTransition);
        }
        self.conversation
            .decide(command, Some(expected), &("redeliver", turn_id), |state| {
                state.input_redeliveries.insert(turn_id.into());
                state.coordinator_retry = None;
                Ok(())
            })?;
        self.conversation.retire_coordinator_retry_notes()?;
        self.reconcile_input_redeliveries()
    }

    pub(crate) fn redeliver_unreceived_turn(&mut self, turn_id: &str) -> Result<Vec<String>, E> {
        let turn = self.conversation.turn(turn_id)?;
        if !self.conversation.turn_redeliverable(&turn)? {
            return Ok(vec![]);
        }
        self.conversation.decide(
            &format!("redeliver-intent-{turn_id}"),
            None,
            &turn_id,
            |state| {
                state.input_redeliveries.insert(turn_id.into());
                Ok(())
            },
        )?;
        self.reconcile_input_redeliveries()?;
        Ok(self.conversation.turn(turn_id)?.redelivered)
    }

    /// Repairs the two stores before scheduling. The intent is durable before
    /// outbox reset; a crash between stores re-enters under the same input IDs.
    pub(crate) fn reconcile_input_redeliveries(&mut self) -> Result<(), E> {
        let credential = self.dispatcher_credential();
        for id in self.state()?.input_redeliveries {
            let turn = self.conversation.turn(&id)?;
            if !self.conversation.turn_redeliverable(&turn)? {
                return Err(E::InvalidTransition);
            }
            let error = self.conversation.turn_error(&id)?.ok_or(E::CorruptStore)?;
            for message_id in &turn.messages {
                let message = self.conversation.message(message_id)?;
                if let Some(source) = message.source_outbox {
                    self.application
                        .requeue_rejected_feedback(
                            &credential,
                            source,
                            &FeedbackTarget {
                                session: turn.session_id.clone(),
                                attempt: turn.attempt_id.clone(),
                                turn: turn.id.clone(),
                            },
                            &error.code,
                        )
                        .map_err(app_error)?;
                }
            }
            self.conversation.finish_input_redelivery(&id)?;
        }
        Ok(())
    }

    fn lost_presentation(&self, message: &ChatMessage) -> Result<bool, E> {
        let Some(turn) = &message.turn_id else {
            return Ok(false);
        };
        Ok(matches!(
            message.delivery,
            MessageDelivery::Processed | MessageDelivery::Failed
        ) && matches!(
            self.conversation.turn(turn)?.state,
            TurnState::Failed | TurnState::Interrupted
        ))
    }

    fn follow_up_return(
        &mut self,
        source: &ChatMessage,
        task: Option<&str>,
        text: impl Fn(u8) -> String,
        user_text: &str,
    ) -> Result<bool, E> {
        let mut previous = source.clone();
        let mut used = 0;
        for count in 1..=RETURN_FOLLOW_UPS {
            let id = format!("return-due-{}-{count}", source.id);
            if !self.conversation.message_exists(&id)? {
                break;
            }
            previous = self.conversation.message(&id)?;
            used = count;
        }
        if !self.lost_presentation(&previous)? {
            return Ok(false);
        }
        if used == RETURN_FOLLOW_UPS {
            let id = format!("return-unhandled-{}", source.id);
            if !self.conversation.message_exists(&id)? {
                self.conversation.append(ChatMessage {
                    id,
                    sequence: 0,
                    author: MessageAuthor::Lab,
                    instance_id: None,
                    task_id: task.map(str::to_owned),
                    run_id: None,
                    kind: MessageKind::Status,
                    text: user_text.into(),
                    delivery: MessageDelivery::Processed,
                    turn_id: None,
                    recipient: None,
                    source_outbox: None,
                    target_run: None,
                })?;
            }
            return Ok(false);
        }
        self.conversation.append(ChatMessage {
            id: format!("return-due-{}-{}", source.id, used + 1),
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: None,
            task_id: task.map(str::to_owned),
            run_id: None,
            kind: MessageKind::Status,
            text: text(used + 1),
            delivery: MessageDelivery::Queued,
            turn_id: None,
            recipient: source.recipient.clone(),
            source_outbox: None,
            target_run: None,
        })?;
        Ok(true)
    }

    pub(crate) fn follow_up_lost_returns(&mut self, instance: &str) -> Result<(), E> {
        let state = self.state()?;
        if state.pending_handoff.is_some()
            || state
                .coordinator
                .as_ref()
                .is_none_or(|c| c.instance_id != instance)
        {
            return Ok(());
        }
        let mut added = 0usize;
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
                    || view.task.control() != TaskControl::Active
                    || view.task.status() != TaskStatus::AwaitingReview
                    || self
                        .application
                        .task_customization(view.task.id())
                        .map_err(app_error)?
                        .is_some_and(|c| c.review_policy == ReviewPolicy::UserRequired)
                {
                    continue;
                }
                let Some(submission) = view.task.current_review_candidate() else {
                    continue;
                };
                let task = view.task.id().as_str();
                let mut query = self.conversation.connection.prepare("SELECT seq,record FROM messages WHERE task=?1 AND json_extract(record,'$.source_outbox') IS NOT NULL ORDER BY seq DESC")?;
                let messages = query
                    .query_map([task], |row| {
                        Ok((row.get::<_, u64>(0)?, row.get::<_, String>(1)?))
                    })?
                    .map(|row| {
                        let (sequence, text) = row?;
                        let mut message: ChatMessage = decode(&text)?;
                        message.sequence = sequence;
                        Ok(message)
                    })
                    .collect::<Result<Vec<_>, E>>()?;
                drop(query);
                let source = messages.into_iter().find(|message| {
                    message.recipient.as_deref() == Some(instance)
                        && serde_json::from_str::<Command>(&message.text).is_ok_and(|command| matches!(command, Command::RecordFact(fact) if matches!(fact.kind, FactKind::Submitted(ref report) if report.id == submission.id.as_str())))
                });
                let Some(source) = source else {
                    continue;
                };
                let title = view
                    .task
                    .current_revision()
                    .requirements
                    .goal()
                    .chars()
                    .take(160)
                    .collect::<String>();
                added += usize::from(self.follow_up_return(&source, Some(task), |n| format!(
                    "Lab 提醒（第 {n}/{RETURN_FOLLOW_UPS} 次）：任务 {task} 的提交 {}（r{}，{title}）仍待验收，先前携带它的轮次失败或被停止。请读取 lab_task_status {{\"task_id\":{}}}，按当前验收标准判断；需要暂缓时说明等待对象。",
                    submission.id.as_str(), submission.revision.get(), json!(task)
                ), &format!("任务 {task} 的提交 {} 已两次提醒项目助手，相关轮次仍未完成。请在任务卡片验收，或直接请主控处理。", submission.id.as_str()))?);
                if added >= crate::wake::ACTIONABLE_BATCH {
                    return Ok(());
                }
            }
            if after.is_none() {
                break;
            }
        }
        for question in state
            .questions
            .values()
            .filter(|q| q.answer.is_none() && q.closed_reason.is_none())
        {
            let source = self.conversation.message(&question.id)?;
            if source.recipient.as_deref() != Some(instance) {
                continue;
            }
            if let Some(task) = &question.task_id {
                let view = self
                    .application
                    .task(&TaskId::new(task).map_err(|_| E::CorruptStore)?)
                    .map_err(app_error)?;
                if view.task.control() != TaskControl::Active
                    || question
                        .revision
                        .is_some_and(|r| r != view.task.current_revision().number.get())
                {
                    continue;
                }
            }
            let text = question.question.chars().take(400).collect::<String>();
            added += usize::from(self.follow_up_return(&source, question.task_id.as_deref(), |n| format!(
                "Lab 提醒（第 {n}/{RETURN_FOLLOW_UPS} 次）：问题 {} 仍待答复，先前携带它的轮次失败或被停止。问题：{text}。能决定则 lab_answer；用户可能已先答复，以记录为准。",
                question.id
            ), &format!("问题 {} 已两次提醒项目助手，相关轮次仍未完成。你可以在任务卡片直接答复。", question.id))?);
            if added >= crate::wake::ACTIONABLE_BATCH {
                break;
            }
        }
        Ok(())
    }
}
