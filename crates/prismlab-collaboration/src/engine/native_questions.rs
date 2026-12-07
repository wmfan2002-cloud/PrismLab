//! Native dialog answers resume their original request, not a new model turn.
//! The decision journal and first-answer rule are shared with Lab questions;
//! process/attempt/turn bindings and write receipts remain explicit.
use super::*;
use crate::NativeQuestionDelivery as Delivery;
use prismlab_host::{ChannelQuestionAnswer, ChannelQuestionInput};

fn safe(text: &str) -> String {
    let mut redactor = crate::activity::Redactor::default();
    text.split('\n')
        .map(|line| redactor.line(line))
        .collect::<Vec<_>>()
        .join("\n")
}

impl ProjectController {
    pub(super) fn native_question_live(&self, question: &Question) -> Result<bool, E> {
        let native = question.native.as_ref().ok_or(E::InvalidInput)?;
        let Some(channel) = self.channels.get(&native.binding.session_id) else {
            return Ok(false);
        };
        if channel.failed
            || channel.closed
            || channel.closing
            || channel.stopping()
            || channel.context.attempt_id != native.binding.attempt_id
            || channel.turn != native.binding.turn_id
            || channel.turn.is_none()
            || channel.interruption_requested()
        {
            return Ok(false);
        }
        let state = self.state()?;
        if state
            .scoped_controls
            .values()
            .flatten()
            .any(|binding| binding == &native.binding)
        {
            return Ok(false);
        }
        if let Some(worker) = &channel.worker {
            let task = self
                .application
                .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?
                .task;
            if task.control() != TaskControl::Active
                || question.revision != Some(worker.revision)
                || question.run_id.as_deref() != Some(&worker.run_id)
                || task
                    .runs()
                    .iter()
                    .find(|run| run.id.as_str() == worker.run_id)
                    .is_none_or(|run| !run.is_live() || run.review_closed)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn observe_native_question(
        &mut self,
        session: &str,
        turn_id: &str,
        request: &str,
        text: &str,
        input: ChannelQuestionInput,
    ) -> Result<(), E> {
        let turn = self.conversation.turn(turn_id)?;
        let channel = self.channels.get(session).ok_or(E::NotFound)?;
        if turn.session_id != session
            || turn.attempt_id != channel.context.attempt_id
            || channel.turn.as_deref() != Some(turn_id)
            || turn.summary_only
        {
            return Err(E::InvalidTransition);
        }
        // Never offer a choice whose meaning had to be hidden. The driver
        // already strips launch credentials; this is the shared line exit.
        let visible = safe(text) == text
            && match &input {
                ChannelQuestionInput::Select { options } => {
                    options.iter().all(|text| safe(text) == *text)
                }
                ChannelQuestionInput::Input { placeholder } => {
                    placeholder.as_ref().is_none_or(|text| safe(text) == *text)
                }
                ChannelQuestionInput::Form { questions } => questions.iter().all(|field| {
                    safe(&field.id) == field.id
                        && safe(&field.header) == field.header
                        && safe(&field.question) == field.question
                        && field.options.as_ref().is_none_or(|options| {
                            options.iter().all(|option| {
                                safe(&option.label) == option.label
                                    && safe(&option.description) == option.description
                            })
                        })
                }),
            };
        if !visible {
            self.channels.get_mut(session).ok_or(E::NotFound)?.closing = true;
            self.native_question_problem(session, "原生提问包含无法安全展示的内容；未代替用户作答。正在关闭本轮进程，请核对后重新提问。")?;
            return Ok(());
        }
        let id = format!("{turn_id}:question:{request}");
        let mut question = Question {
            id: id.clone(),
            instance_id: turn.instance_id.clone(),
            task_id: turn.task_id.clone(),
            run_id: turn.run_id.clone(),
            revision: turn.revision,
            question: text.into(),
            native: Some(NativeQuestion {
                binding: ControlBinding {
                    session_id: session.into(),
                    attempt_id: turn.attempt_id.clone(),
                    turn_id: Some(turn_id.into()),
                },
                request_id: request.into(),
                input: input.clone(),
                response_delivery: Delivery::Pending,
                cancelled: false,
            }),
            ..Question::default()
        };
        if !self.native_question_live(&question)? {
            question.closed_reason = Some("停止或取消已生效，此原生请求不再接受答复。".into());
        }
        self.conversation
            .inherit_member_message_source(&id, turn_id)?;
        self.conversation
            .decide(&format!("{id}-observed"), None, &question, |state| {
                state.questions.insert(id.clone(), question.clone());
                Ok(())
            })?;
        let recipient = if question.closed_reason.is_none() {
            match (&question.task_id, &question.run_id) {
                (Some(task), Some(run)) => self.run_coordinator(task, run)?,
                _ => None,
            }
        } else {
            None
        };
        self.conversation.append(ChatMessage {
            id: id.clone(), sequence: 0, author: turn.role, instance_id: Some(turn.instance_id),
            task_id: turn.task_id, run_id: turn.run_id, kind: MessageKind::Question,
            text: json!({"question_id":id,"question":text,"input":input,
                "answer_format": if matches!(input, ChannelQuestionInput::Form { .. }) {
                    "Use lab_answer text as a JSON object mapping every question id to a one-element answer array. Preserve option labels; free text is allowed only for input questions or allow_other. This resumes the entire blocked request; it is not permission approval."
                } else {
                    "Use lab_answer with the exact offered option text, or the requested free text. This resumes the blocked native request; it is not permission approval."
                }}).to_string(),
            delivery: if recipient.is_some() { MessageDelivery::Queued } else { MessageDelivery::Processed },
            turn_id: Some(turn_id.into()), recipient, source_outbox: None, target_run: None,
        })?;
        Ok(())
    }

    /// Explicit user cancellation is distinct from closing the Lab dialog.
    pub fn cancel_question(&mut self, command: &str, id: &str) -> Result<(), E> {
        self.answer_native_question(command, id, None, None)
    }

    pub(super) fn answer_native_question(
        &mut self,
        command: &str,
        id: &str,
        text: Option<&str>,
        coordinator: Option<&str>,
    ) -> Result<(), E> {
        let question = self.state()?.questions.remove(id).ok_or(E::NotFound)?;
        let native = question.native.as_ref().ok_or(E::InvalidInput)?;
        if let Some(sender) = coordinator {
            let (Some(task), Some(run)) = (&question.task_id, &question.run_id) else {
                return Err(E::Forbidden);
            };
            if self.run_coordinator(task, run)?.as_deref() != Some(sender) {
                return Err(E::Forbidden);
            }
        }
        if let Some(text) = text {
            native.input.answer(text).map_err(|_| E::InvalidInput)?;
        }
        let request = ("native-answer", id, text, coordinator);
        if !self.conversation.decision_replay(command, None, &request)? {
            self.ensure_handoff_idle()?;
        }
        let live = self.native_question_live(&question)?;
        let answered_by = coordinator
            .map(|id| format!("coordinator:{id}"))
            .unwrap_or_else(|| "user".into());
        let answer_text = text.unwrap_or("用户选择不回答");
        let now = now_millis()?;
        self.conversation.decide(command, None, &request, |state| {
            let question = state.questions.get_mut(id).ok_or(E::NotFound)?;
            let effective = live && question.closed_reason.is_none() && question.answer.is_none();
            if effective {
                question.answer = Some(answer_text.into());
                question.answered_by = Some(answered_by.clone());
                let native = question.native.as_mut().ok_or(E::CorruptStore)?;
                native.cancelled = text.is_none();
                native.response_delivery = Delivery::Saved;
            }
            question.answers.push(QuestionAnswer {
                command_id: command.into(),
                text: answer_text.into(),
                answered_by: answered_by.clone(),
                answered_at_ms: now,
                effective,
            });
            Ok(())
        })?;
        let question = self.state()?.questions.remove(id).ok_or(E::NotFound)?;
        let effective = question
            .answers
            .iter()
            .find(|answer| answer.command_id == command)
            .is_some_and(|answer| answer.effective);
        self.conversation
            .inherit_member_answer_source(command, id)?;
        self.conversation.append(ChatMessage {
            id: command.into(),
            sequence: 0,
            author: if coordinator.is_some() {
                MessageAuthor::Coordinator
            } else {
                MessageAuthor::User
            },
            instance_id: coordinator.map(str::to_owned),
            task_id: question.task_id.clone(),
            run_id: question.run_id.clone(),
            kind: if effective {
                MessageKind::Text
            } else {
                MessageKind::Status
            },
            text: if effective {
                format!("原生问题答复已保存：{answer_text}")
            } else {
                format!("迟到或已停止请求的答复（仅记录，未覆盖生效答案）：{answer_text}")
            },
            // This message is an audit/display record, never an extra prompt.
            delivery: MessageDelivery::Processed,
            turn_id: native.binding.turn_id.clone(),
            recipient: None,
            source_outbox: None,
            target_run: None,
        })?;
        if effective
            && coordinator.is_none()
            && let (Some(task), Some(run)) = (&question.task_id, &question.run_id)
            && let Some(receiver) = self.run_coordinator(task, run)?
        {
            let copy_id = format!("{command}-coordinator");
            self.conversation
                .inherit_member_answer_source(&copy_id, id)?;
            self.conversation.append(ChatMessage {
                id: copy_id, sequence: 0, author: MessageAuthor::User, instance_id: None,
                task_id: Some(task.clone()), run_id: Some(run.clone()), kind: MessageKind::Text,
                text: format!("用户已代答原生问题 {id}，此答案已保存，不会被迟到答复覆盖。\n问题：{}\n答复：{answer_text}", question.question),
                delivery: MessageDelivery::Queued, turn_id: None, recipient: Some(receiver), source_outbox: None, target_run: None,
            })?;
        }
        // A retry never adopts its newer text: it retries only the first
        // persisted answer and only after a positively unqueued response.
        self.deliver_native_answer(id)
    }

    fn deliver_native_answer(&mut self, id: &str) -> Result<(), E> {
        let state = self.state()?;
        let question = state.questions.get(id).ok_or(E::NotFound)?;
        let native = question.native.as_ref().ok_or(E::InvalidInput)?;
        if question.closed_reason.is_some()
            || question.answer.is_none()
            || !matches!(
                native.response_delivery,
                Delivery::Saved | Delivery::NotQueued
            )
            || !self.native_question_live(question)?
            || state.control != LabControl::Active
            || self.shutdown_requested
            || !state.authorization.native_config
            || !state.authorization.model_calls
        {
            return Ok(());
        }
        let answer = if native.cancelled {
            ChannelQuestionAnswer::Cancel
        } else {
            let text = question.answer.as_deref().ok_or(E::CorruptStore)?;
            native.input.answer(text).map_err(|_| E::CorruptStore)?
        };
        let attempt = fresh_id("question-response-")?;
        self.set_native_delivery(&attempt, id, Delivery::Reconcile)?;
        let queued = self
            .channels
            .get_mut(&native.binding.session_id)
            .ok_or(E::InvalidTransition)?
            .channel
            .question(&native.request_id, answer);
        match queued {
            Ok(write) => {
                self.channels
                    .get_mut(&native.binding.session_id)
                    .ok_or(E::NotFound)?
                    .question_writes
                    .insert(write, id.into());
                self.set_native_delivery(&format!("{attempt}-queued"), id, Delivery::Queued)
            }
            Err(error) => {
                self.set_native_delivery(
                    &format!("{attempt}-not-queued"),
                    id,
                    Delivery::NotQueued,
                )?;
                Err(error)
            }
        }
    }

    pub(super) fn deliver_saved_native_answers(&mut self) -> Result<(), E> {
        // Resume paused answers automatically; explicit enqueue failures stay
        // visible for a retry instead of spinning on each background tick.
        let ids = self
            .state()?
            .questions
            .into_values()
            .filter(|q| {
                q.native
                    .as_ref()
                    .is_some_and(|n| n.response_delivery == Delivery::Saved)
            })
            .map(|q| q.id)
            .collect::<Vec<_>>();
        for id in ids {
            self.deliver_native_answer(&id)?;
        }
        Ok(())
    }

    fn set_native_delivery(
        &mut self,
        command: &str,
        id: &str,
        delivery: Delivery,
    ) -> Result<(), E> {
        self.conversation
            .decide(command, None, &(id, delivery), |state| {
                state
                    .questions
                    .get_mut(id)
                    .and_then(|q| q.native.as_mut())
                    .ok_or(E::CorruptStore)?
                    .response_delivery = delivery;
                Ok(())
            })
            .map(|_| ())
    }

    pub(super) fn native_answer_written(
        &mut self,
        session: &str,
        write: u64,
        outcome: &WriteOutcome,
    ) -> Result<(), E> {
        let Some(id) = self
            .channels
            .get(session)
            .and_then(|channel| channel.question_writes.get(&write))
            .cloned()
        else {
            return Ok(());
        };
        let written = matches!(outcome, WriteOutcome::Written { .. });
        // A later native tool event may race ahead of the writer receipt.
        if self
            .state()?
            .questions
            .get(&id)
            .and_then(|q| q.native.as_ref())
            .is_some_and(|native| native.response_delivery != Delivery::Resolved)
        {
            self.set_native_delivery(
                &format!("{id}-write-{write}"),
                &id,
                if written {
                    Delivery::Written
                } else {
                    Delivery::Reconcile
                },
            )?;
        }
        if !written {
            self.channels.get_mut(session).ok_or(E::NotFound)?.failed = true;
            self.native_question_problem(
                session,
                "原生问题答复写入结果不确定，已暂停；不会自动重发。请停止并核对原进程后恢复。",
            )?;
        }
        Ok(())
    }

    pub(super) fn native_question_problem(
        &mut self,
        session: &str,
        message: &str,
    ) -> Result<(), E> {
        if self.state()?.control == LabControl::Paused {
            self.status_message(session, message)
        } else {
            self.record_problem(message)
        }
    }

    pub(super) fn close_native_question(&mut self, id: &str) -> Result<(), E> {
        if !self.state()?.questions.contains_key(id) {
            return Ok(());
        }
        self.conversation
            .decide(&format!("{id}-native-closed"), None, &id, |state| {
                let question = state.questions.get_mut(id).ok_or(E::NotFound)?;
                let native = question.native.as_mut().ok_or(E::CorruptStore)?;
                if question.closed_reason.is_none() {
                    question.closed_reason = Some("原生请求已结束。".into());
                    if matches!(
                        native.response_delivery,
                        Delivery::Queued | Delivery::Written
                    ) {
                        native.response_delivery = Delivery::Resolved;
                    }
                }
                Ok(())
            })
            .map(|_| ())
    }

    pub(super) fn expire_native_questions(&mut self) -> Result<(), E> {
        for question in self
            .state()?
            .questions
            .into_values()
            .filter(|q| q.native.is_some() && q.closed_reason.is_none())
        {
            if !self.native_question_live(&question)? {
                self.conversation.decide(
                    &format!("{}-invalidated", question.id),
                    None,
                    &question.id,
                    |state| {
                        state
                            .questions
                            .get_mut(&question.id)
                            .ok_or(E::NotFound)?
                            .closed_reason = Some(
                            "原生请求所属轮次已停止、取消或失效；答复不会投递到其他轮次。".into(),
                        );
                        Ok(())
                    },
                )?;
            }
        }
        Ok(())
    }
}
