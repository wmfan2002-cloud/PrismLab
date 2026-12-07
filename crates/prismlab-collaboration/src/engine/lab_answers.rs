//! Delivery records are a recoverable projection of the durable answer
//! decision. Repairing them does not authorize or start another native turn.

use super::*;

impl ProjectController {
    pub(super) fn reconcile_lab_answers(&mut self) -> Result<(), E> {
        let state = self.state()?;
        if state.pending_handoff.is_some() {
            return Ok(());
        }
        for question in state.questions.values().filter(|q| q.native.is_none()) {
            if !question.answers.iter().any(|answer| answer.effective)
                && let (Some(text), Some(author)) = (&question.answer, &question.answered_by)
            {
                // Before answer audit entries existed, the original command
                // still recorded the exact answer and actor. Reuse its ID;
                // do not invent a new delivery or a historical timestamp.
                let coordinator = if author == "user" {
                    None
                } else {
                    Some(author.strip_prefix("coordinator:").ok_or(E::CorruptStore)?)
                };
                if let Some(command) =
                    self.conversation
                        .legacy_answer_command(&question.id, text, coordinator)?
                {
                    self.repair_lab_answer(question, &command, text, coordinator, true)?;
                }
            }
            for answer in &question.answers {
                let coordinator = if answer.answered_by == "user" {
                    None
                } else {
                    Some(
                        answer
                            .answered_by
                            .strip_prefix("coordinator:")
                            .ok_or(E::CorruptStore)?,
                    )
                };
                self.repair_lab_answer(
                    question,
                    &answer.command_id,
                    &answer.text,
                    coordinator,
                    answer.effective,
                )?;
            }
        }
        Ok(())
    }

    fn repair_lab_answer(
        &mut self,
        question: &Question,
        command: &str,
        text: &str,
        coordinator: Option<&str>,
        effective: bool,
    ) -> Result<(), E> {
        match self.project_lab_answer(question, command, text, coordinator, effective) {
            Err(E::IdempotencyConflict) => {
                // A conflicting old message must not be overwritten or make
                // this entire conversation impossible to open. Preserve the
                // original answer and expose the repair boundary to the user.
                let sequence = self.conversation.message(command)?.sequence;
                let conflict = format!("answer-conflict-{sequence}");
                self.conversation.decide(
                    &conflict,
                    None,
                    &("answer_delivery_conflict", &question.id),
                    |state| {
                        state.control = LabControl::Paused;
                        Ok(())
                    },
                )?;
                self.conversation.append(ChatMessage {
                    id: conflict, sequence: 0, author: MessageAuthor::Lab,
                    instance_id: None, task_id: question.task_id.clone(), run_id: question.run_id.clone(),
                    kind: MessageKind::Status,
                    text: format!("问题 {} 的答复投递记录存在冲突；已暂停，原答案保留于问题记录，请核对后恢复。", question.id),
                    delivery: MessageDelivery::Failed, turn_id: None, recipient: None,
                    source_outbox: None, target_run: None,
                })?;
                Ok(())
            }
            result => result,
        }
    }

    pub(super) fn project_lab_answer(
        &mut self,
        question: &Question,
        command: &str,
        text: &str,
        coordinator: Option<&str>,
        effective: bool,
    ) -> Result<(), E> {
        self.conversation
            .inherit_member_answer_source(command, &question.id)?;
        let primary_sequence = self.append_answer_message(ChatMessage {
            id: command.into(),
            sequence: 0,
            author: if coordinator.is_some() {
                MessageAuthor::Coordinator
            } else {
                MessageAuthor::User
            },
            instance_id: coordinator.map(str::to_owned),
            task_id: question.task_id.clone(),
            target_run: question.run_id.clone(),
            run_id: question.run_id.clone(),
            kind: if effective {
                MessageKind::Text
            } else {
                MessageKind::Status
            },
            text: if effective {
                format!("问题答复：{text}")
            } else {
                format!("迟到或任务取消后的答复（仅保留记录，未覆盖已生效答案）：{text}")
            },
            delivery: if effective {
                MessageDelivery::Queued
            } else {
                MessageDelivery::Processed
            },
            turn_id: None,
            recipient: effective.then_some(question.instance_id.clone()),
            source_outbox: None,
        })?;
        if coordinator.is_none()
            && effective
            && let Some(task_id) = &question.task_id
        {
            let task = self
                .application
                .task(&TaskId::new(task_id).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?
                .task;
            let receiver = if let Some(run) = &question.run_id {
                task.runs()
                    .iter()
                    .find(|r| r.id.as_str() == run)
                    .ok_or(E::CorruptStore)?
                    .coordinator
                    .as_ref()
            } else {
                task.coordinator()
            };
            if let Some(receiver) = receiver {
                let legacy_id = format!("{command}-coordinator");
                let copy_id = if valid_id(&legacy_id).is_ok() {
                    legacy_id
                } else {
                    // A valid command can already use the full ID allowance.
                    // The persisted primary's sequence is unique and stable
                    // across retries, including old partially saved answers.
                    format!("answer-coordinator-{primary_sequence}")
                };
                self.conversation
                    .inherit_member_answer_source(&copy_id, &question.id)?;
                self.append_answer_message(ChatMessage {
                    id: copy_id, sequence: 0, author: MessageAuthor::User,
                    instance_id: None, task_id: question.task_id.clone(), run_id: question.run_id.clone(),
                    kind: MessageKind::Text,
                    text: format!("用户已代答问题 {}，这是生效答案；执行者答复单独投递。\n问题：{}\n答复：{text}", question.id, question.question),
                    delivery: MessageDelivery::Queued, turn_id: None,
                    recipient: Some(receiver.as_str().into()), source_outbox: None, target_run: None,
                })?;
            }
        }
        Ok(())
    }

    fn append_answer_message(&mut self, message: ChatMessage) -> Result<u64, E> {
        match self.conversation.message(&message.id) {
            Ok(mut existing) => {
                // Delivery receipts and feed order belong to the already
                // queued message. Never reset them during reconciliation.
                let sequence = existing.sequence;
                existing.sequence = 0;
                existing.delivery = message.delivery;
                existing.turn_id = message.turn_id.clone();
                if existing != message {
                    return Err(E::IdempotencyConflict);
                }
                Ok(sequence)
            }
            Err(E::NotFound) => self
                .conversation
                .append(message)
                .map(|saved| saved.sequence),
            Err(error) => Err(error),
        }
    }
}
