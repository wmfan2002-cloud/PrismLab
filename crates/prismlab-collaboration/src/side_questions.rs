use serde::{Deserialize, Serialize};

use std::time::Instant;

use crate::{CollaborationError as E, *};
use prismlab_application::SessionAttemptState;
use prismlab_host::{ChannelEvent, ChannelPermissionDecision, ChannelTurnOutcome};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SideQuestionStatus {
    Asking,
    Answered,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideQuestionExchange {
    pub id: String,
    pub command_id: String,
    pub question: String,
    pub answer: Option<String>,
    pub status: SideQuestionStatus,
    pub error: Option<String>,
    pub asked_at_ms: Option<u64>,
    pub answered_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) turn_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideQuestionAvailability {
    pub available: bool,
    pub supported: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SideQuestionRequest {
    pub command_id: String,
    pub question: String,
}

impl SideQuestionRequest {
    pub fn normalized(self) -> Result<Self, CollaborationError> {
        let command_id = self.command_id.trim().to_owned();
        crate::valid_id(&command_id)?;
        let question = self.question.trim().to_owned();
        if question.is_empty()
            || question.chars().count() > 2_000
            || question
                .chars()
                .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
        {
            return Err(CollaborationError::InvalidInput);
        }
        Ok(Self {
            command_id,
            question,
        })
    }
}

impl ProjectController {
    pub fn side_question_availability(&self) -> SideQuestionAvailability {
        self.side_question_availability_for(None, None)
    }

    fn side_question_availability_for(
        &self,
        ignored_exchange: Option<&str>,
        ignored_session: Option<&str>,
    ) -> SideQuestionAvailability {
        let state = match self.state() {
            Ok(state) => state,
            Err(_) => return unavailable("无法读取对话状态，暂时不能提问。"),
        };
        let Some(coordinator) = state.coordinator.as_ref() else {
            return unsupported("尚未选择主控，旁路提问暂不可用。");
        };
        let Some(instance) = state.instances.get(&coordinator.instance_id) else {
            return unavailable("主控实例不可用，不能启动旁路提问。");
        };
        if !self.factory.supports_summary_only(instance) {
            return unsupported("该 Agent 不支持无工具分叉，已隐藏旁路提问。");
        }
        if state.control != LabControl::Active {
            return unavailable("对话已暂停，请恢复后再提问。");
        }
        if state.authorization.turns_exhausted() {
            return unavailable("对话轮次预算已用尽，不能启动旁路提问。");
        }
        if state.authorization.reported_budget.enabled()
            && self
                .conversation
                .reported_budget()
                .is_ok_and(|budget| budget.blocked())
        {
            return unavailable("已达到费用预算，不能启动旁路提问。");
        }
        if !state.authorization.native_config || !state.authorization.model_calls {
            return unavailable("尚未授权原生配置与模型调用，不能启动旁路提问。");
        }
        if self.shutdown_requested {
            return unavailable("对话正在关闭，暂时不能提问。");
        }
        let Some(session) = coordinator.session_id.as_deref() else {
            return unavailable("主控尚无已确认的原生会话，不能启动旁路提问。");
        };
        let record = match self.application.session(session) {
            Ok(record) => record,
            Err(_) => return unavailable("主控原生会话未登记，不能启动旁路提问。"),
        };
        if record.intent.instance != coordinator.instance_id
            || record.native_session_id.is_none()
            || !side_question_attempt_can_fork(record.current_attempt().state)
        {
            return unavailable("主控原生会话尚未确认，不能启动旁路提问。");
        }
        if self.unconfirmed_startups.contains_key(session)
            || state.session_resume_retries.contains_key(session)
            || self.recovery().map_or(true, |recovery| recovery.is_some())
            || self.recovery_items().map_or(true, |items| {
                items.iter().any(|item| item.session_id == session)
            })
        {
            return unavailable("主控会话仍有待核对的恢复状态，暂时不能启动旁路提问。");
        }
        let latest_turn = match self.conversation.latest_session_turn(session) {
            Ok(Some(turn_id)) => match self.conversation.turn(&turn_id) {
                Ok(turn) => Some(turn),
                Err(_) => return unavailable("无法核对主控轮次状态，暂时不能启动旁路提问。"),
            },
            Ok(None) => None,
            Err(_) => return unavailable("无法核对主控轮次状态，暂时不能启动旁路提问。"),
        };
        let unconfirmed_turn = latest_turn.is_some_and(|turn| {
            turn.state == TurnState::Reconcile
                || matches!(
                    turn.state,
                    TurnState::Writing | TurnState::Accepted | TurnState::Running
                ) && self.channels.get(session).is_none_or(|channel| {
                    channel.turn.as_deref() != Some(turn.id.as_str()) || !channel.confirmed
                })
        });
        if unconfirmed_turn {
            return unavailable("主控仍有未确认的轮次状态，暂时不能启动旁路提问。");
        }
        let open_sessions = self
            .channels
            .iter()
            .filter(|(id, channel)| !channel.closed && Some(id.as_str()) != ignored_session)
            .count()
            + self.unconfirmed_startups.len();
        if open_sessions >= crate::team::MAX_OPEN_SESSIONS {
            return unavailable("原生会话数量已达上限，请先关闭闲置会话。");
        }
        if state
            .side_questions
            .values()
            .filter(|exchange| {
                exchange.status == SideQuestionStatus::Asking
                    && Some(exchange.id.as_str()) != ignored_exchange
            })
            .count()
            >= 50
        {
            return unavailable("已有 50 个旁路问题正在等待答复，请等待其中的问题完成后再提问。");
        }
        if !self.execution_permitted().unwrap_or(false) {
            return unavailable("当前执行授权或预算不允许启动旁路提问。");
        }
        SideQuestionAvailability {
            available: true,
            supported: true,
            reason: None,
        }
    }

    pub fn ask_side_question(&mut self, request: SideQuestionRequest) -> Result<(), E> {
        let request = request.normalized()?;
        let fingerprint = ("side_question", request.question.clone());
        if self
            .conversation
            .decision_replay(&request.command_id, None, &fingerprint)?
        {
            return Ok(());
        }
        let availability = self.side_question_availability();
        if !availability.available {
            return Err(
                if availability
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.contains("预算"))
                {
                    E::BudgetExhausted
                } else if availability
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.contains("暂停"))
                {
                    E::InvalidTransition
                } else {
                    E::Unsupported
                },
            );
        }
        let state = self.state()?;
        if let Some(existing) = state
            .side_questions
            .values()
            .find(|exchange| exchange.command_id == request.command_id)
        {
            return if existing.question == request.question {
                Ok(())
            } else {
                Err(E::IdempotencyConflict)
            };
        }
        let coordinator = state.coordinator.as_ref().ok_or(E::Unsupported)?;
        let session_id = coordinator.session_id.as_deref().ok_or(E::Unsupported)?;
        let native = self
            .application
            .session(session_id)
            .map_err(app_error)?
            .native_session_id
            .ok_or(E::InvalidTransition)?;
        let id = fresh_id("side-question-")?;
        let exchange = SideQuestionExchange {
            id: id.clone(),
            command_id: request.command_id.clone(),
            question: request.question,
            answer: None,
            status: SideQuestionStatus::Asking,
            error: None,
            asked_at_ms: crate::activity_store::now_ms(),
            answered_at_ms: None,
            session_id: None,
            turn_id: None,
        };
        self.conversation
            .decide(&request.command_id, None, &fingerprint, |state| {
                state.side_questions.insert(id.clone(), exchange.clone());
                prune_side_questions(&mut state.side_questions);
                Ok(())
            })?;
        match self.launch_side_question_channel(&coordinator.instance_id, session_id, &native, &id)
        {
            Ok(Ok(session)) => {
                let command = fresh_id("side-question-session-")?;
                self.conversation
                    .decide(&command, None, &(&id, &session), |state| {
                        let exchange = state.side_questions.get_mut(&id).ok_or(E::NotFound)?;
                        if exchange.status == SideQuestionStatus::Asking {
                            exchange.session_id = Some(session.clone());
                        }
                        Ok(())
                    })?;
            }
            Ok(Err(_)) | Err(_) => {
                self.finish_side_question(
                    &id,
                    SideQuestionStatus::Error,
                    None,
                    Some("无法启动隔离的旁路会话。"),
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn reconcile_side_questions_on_open(&mut self) -> Result<(), E> {
        let pending = self
            .state()?
            .side_questions
            .values()
            .filter(|exchange| exchange.status == SideQuestionStatus::Asking)
            .map(|exchange| exchange.id.clone())
            .collect::<Vec<_>>();
        for id in pending {
            if let Some(turn_id) = self
                .state()?
                .side_questions
                .get(&id)
                .and_then(|exchange| exchange.turn_id.clone())
            {
                let turn = self.conversation.turn(&turn_id)?;
                if !matches!(
                    turn.state,
                    TurnState::Completed
                        | TurnState::Failed
                        | TurnState::Interrupted
                        | TurnState::Abandoned
                ) {
                    self.conversation
                        .update_turn(&turn_id, TurnState::Interrupted, None)?;
                }
            }
            self.finish_side_question(
                &id,
                SideQuestionStatus::Error,
                None,
                Some("服务重启打断了这次旁路提问，请重新提交问题。"),
            )?;
        }
        Ok(())
    }

    fn finish_side_question(
        &mut self,
        id: &str,
        status: SideQuestionStatus,
        answer: Option<&str>,
        error: Option<&str>,
    ) -> Result<(), E> {
        let command = fresh_id("side-question-finish-")?;
        self.conversation
            .decide(&command, None, &(id, status, answer, error), |state| {
                let exchange = state.side_questions.get_mut(id).ok_or(E::NotFound)?;
                if exchange.status != SideQuestionStatus::Asking {
                    return Ok(());
                }
                exchange.status = status;
                if let Some(answer) = answer {
                    exchange.answer = Some(answer.to_owned());
                }
                exchange.error = error.map(str::to_owned);
                exchange.answered_at_ms = crate::activity_store::now_ms();
                prune_side_questions(&mut state.side_questions);
                Ok(())
            })?;
        Ok(())
    }

    pub(crate) fn abort_side_question_turn(
        &mut self,
        session: &str,
        exchange_id: &str,
        terminal_state: TurnState,
        reason: &str,
        release_not_written: bool,
    ) -> Result<(), E> {
        if !matches!(terminal_state, TurnState::Failed | TurnState::Interrupted) {
            return Err(E::InvalidInput);
        }
        let exchange_turn = self
            .state()?
            .side_questions
            .get(exchange_id)
            .and_then(|exchange| exchange.turn_id.clone());
        let Some((turn_id, current)) = self.channels.get(session).and_then(|channel| {
            channel
                .turn
                .clone()
                .or(exchange_turn.clone())
                .map(|turn| (turn.clone(), channel.turn.as_deref() == Some(turn.as_str())))
        }) else {
            self.finish_side_question(exchange_id, SideQuestionStatus::Error, None, Some(reason))?;
            return Ok(());
        };
        if release_not_written {
            self.conversation
                .release_cost_reservation(&turn_id, crate::CostReservationRelease::NotWritten)?;
        }
        let existing = self.conversation.turn(&turn_id)?;
        if !matches!(
            existing.state,
            TurnState::Completed
                | TurnState::Failed
                | TurnState::Interrupted
                | TurnState::Abandoned
        ) {
            self.conversation
                .update_turn(&turn_id, terminal_state, None)?;
        }
        if let Some(active) = self.channels.get_mut(session) {
            if current {
                active.pending.remove(&turn_id);
                active.turn = None;
                active.idle_since = Some(Instant::now());
            }
            if let Some(permit) = &active.admission {
                permit.end_work()?;
            }
        }
        self.finish_side_question(exchange_id, SideQuestionStatus::Error, None, Some(reason))?;
        Ok(())
    }

    pub(crate) fn abort_side_question_on_close(&mut self, session: &str) -> Result<(), E> {
        let Some((exchange_id, interrupted)) = self.channels.get(session).and_then(|channel| {
            channel.side_question_id.as_ref().and_then(|exchange_id| {
                channel.turn.as_ref().map(|_| {
                    (
                        exchange_id.clone(),
                        channel.interruption_requested() || channel.stop_requested,
                    )
                })
            })
        }) else {
            return Ok(());
        };
        self.abort_side_question_turn(
            session,
            &exchange_id,
            if interrupted {
                TurnState::Interrupted
            } else {
                TurnState::Failed
            },
            if interrupted {
                "旁路提问已中断，未收到答复。"
            } else {
                "隔离的旁路会话已关闭，未收到答复。"
            },
            false,
        )
    }

    fn close_side_question_channel(&mut self, session: &str) -> Result<(), E> {
        if !self
            .channels
            .get(session)
            .is_some_and(crate::engine::ActiveChannel::stopping)
        {
            let _ = self.close_channel(session)?;
        }
        Ok(())
    }

    fn side_question_turn_is_current(&self, session: &str, turn_id: &str) -> Result<bool, E> {
        if self
            .channels
            .get(session)
            .is_none_or(|channel| channel.turn.as_deref() != Some(turn_id))
        {
            return Ok(false);
        }
        Ok(!matches!(
            self.conversation.turn(turn_id)?.state,
            TurnState::Completed
                | TurnState::Failed
                | TurnState::Interrupted
                | TurnState::Abandoned
        ))
    }

    fn update_side_question_answer(&mut self, id: &str, text: &str, delta: bool) -> Result<(), E> {
        let command = fresh_id("side-question-text-")?;
        self.conversation
            .decide(&command, None, &(id, text, delta), |state| {
                let exchange = state.side_questions.get_mut(id).ok_or(E::NotFound)?;
                if exchange.status == SideQuestionStatus::Asking {
                    let answer = exchange.answer.get_or_insert_with(String::new);
                    if delta {
                        answer.push_str(text);
                    } else {
                        *answer = text.to_owned();
                    }
                }
                Ok(())
            })?;
        Ok(())
    }

    pub(crate) fn side_question_event(
        &mut self,
        session: &str,
        exchange_id: &str,
        event: ChannelEvent,
    ) -> Result<(), E> {
        match event {
            ChannelEvent::InputReady => {
                self.event(session, ChannelEvent::InputReady)?;
                self.start_side_question_turn(session, exchange_id)?;
            }
            ChannelEvent::Ready { .. }
            | ChannelEvent::StartupFailed { .. }
            | ChannelEvent::ProcessExited(_) => {
                if matches!(
                    &event,
                    ChannelEvent::StartupFailed { .. } | ChannelEvent::ProcessExited(_)
                ) {
                    let interrupted = self.channels.get(session).is_some_and(|channel| {
                        channel.interruption_requested() || channel.stop_requested
                    });
                    self.abort_side_question_turn(
                        session,
                        exchange_id,
                        if interrupted {
                            TurnState::Interrupted
                        } else {
                            TurnState::Failed
                        },
                        "隔离的旁路会话已退出，未收到答复。",
                        false,
                    )?;
                }
                match event {
                    ChannelEvent::Ready { .. } => self.event(session, event)?,
                    ChannelEvent::StartupFailed { .. } => {
                        let already_stopping = {
                            let active = self.channels.get_mut(session).ok_or(E::NotFound)?;
                            active.failed = true;
                            active.closing = true;
                            active.stopping()
                        };
                        if !already_stopping {
                            self.close_side_question_channel(session)?;
                        }
                    }
                    ChannelEvent::ProcessExited(_) => {
                        let already_stopping = {
                            let active = self.channels.get_mut(session).ok_or(E::NotFound)?;
                            active.process_exited = true;
                            active.closing = true;
                            active.stopping()
                        };
                        if !already_stopping {
                            self.close_side_question_channel(session)?;
                        }
                    }
                    _ => {}
                }
            }
            ChannelEvent::AssistantText { text, delta, .. } => {
                self.update_side_question_answer(exchange_id, &text, delta)?
            }
            ChannelEvent::FinalResult {
                outcome, result, ..
            } => {
                if outcome == ChannelTurnOutcome::Completed
                    && let Some(result) = result
                {
                    self.update_side_question_answer(exchange_id, &result, false)?;
                }
            }
            ChannelEvent::UsageUpdated { turn_key, usage } => {
                self.save_priced_usage(session, &turn_key, &usage)?;
            }
            ChannelEvent::TurnStarted {
                turn_key,
                native_turn,
            } => {
                if self.side_question_turn_is_current(session, &turn_key)? {
                    self.conversation
                        .update_turn(&turn_key, TurnState::Running, native_turn)?;
                }
            }
            ChannelEvent::InputAccepted {
                turn_key,
                native_turn,
            } => {
                if !self.side_question_turn_is_current(session, &turn_key)? {
                    return Ok(());
                }
                self.conversation
                    .update_turn(&turn_key, TurnState::Accepted, native_turn)?;
                if self
                    .channels
                    .get(session)
                    .is_some_and(|channel| channel.confirmed)
                {
                    self.ack_frame(session, &turn_key)?;
                }
            }
            ChannelEvent::PermissionRequested { request_id, .. } => {
                let active = self.channels.get_mut(session).ok_or(E::NotFound)?;
                match active
                    .channel
                    .permission(&request_id, ChannelPermissionDecision::Deny)
                {
                    Ok(write) => {
                        active.control_writes.insert(write);
                    }
                    Err(_) => {
                        active.failed = true;
                        let _ = active;
                        let interrupted = self.channels.get(session).is_some_and(|channel| {
                            channel.interruption_requested() || channel.stop_requested
                        });
                        self.abort_side_question_turn(
                            session,
                            exchange_id,
                            if interrupted {
                                TurnState::Interrupted
                            } else {
                                TurnState::Failed
                            },
                            "旁路会话的额外权限请求未能拒绝，已关闭该会话。",
                            false,
                        )?;
                        self.close_side_question_channel(session)?;
                    }
                }
            }
            ChannelEvent::ToolObserved { .. } | ChannelEvent::ToolOutput { .. } => {
                let interrupted = self.channels.get(session).is_some_and(|channel| {
                    channel.interruption_requested() || channel.stop_requested
                });
                self.abort_side_question_turn(
                    session,
                    exchange_id,
                    if interrupted {
                        TurnState::Interrupted
                    } else {
                        TurnState::Failed
                    },
                    "受限旁路会话出现工具事件，已立即关闭。",
                    false,
                )?;
                self.close_side_question_channel(session)?;
            }
            ChannelEvent::TurnEnded {
                turn_key,
                outcome,
                usage,
            } => {
                let was_current_turn = self
                    .channels
                    .get(session)
                    .is_some_and(|channel| channel.turn.as_deref() == Some(turn_key.as_str()));
                if let Some(usage) = usage {
                    self.save_priced_usage(session, &turn_key, &usage)?;
                }
                let turn = self.conversation.turn(&turn_key)?;
                if !matches!(
                    turn.state,
                    TurnState::Completed
                        | TurnState::Failed
                        | TurnState::Interrupted
                        | TurnState::Abandoned
                ) {
                    self.conversation.update_turn(
                        &turn_key,
                        match outcome {
                            ChannelTurnOutcome::Completed => TurnState::Completed,
                            ChannelTurnOutcome::Failed => TurnState::Failed,
                            ChannelTurnOutcome::Interrupted => TurnState::Interrupted,
                        },
                        None,
                    )?;
                }
                let exchange = self
                    .state()?
                    .side_questions
                    .get(exchange_id)
                    .cloned()
                    .ok_or(E::NotFound)?;
                if outcome == ChannelTurnOutcome::Completed
                    && exchange
                        .answer
                        .as_deref()
                        .is_some_and(|answer| !answer.trim().is_empty())
                {
                    self.finish_side_question(
                        exchange_id,
                        SideQuestionStatus::Answered,
                        None,
                        None,
                    )?;
                } else {
                    self.finish_side_question(
                        exchange_id,
                        SideQuestionStatus::Error,
                        None,
                        Some("旁路会话未能生成可用答复。"),
                    )?;
                }
                if was_current_turn {
                    let active = self.channels.get_mut(session).ok_or(E::NotFound)?;
                    active.turn = None;
                    active.pending.remove(&turn_key);
                    active.idle_since = Some(Instant::now());
                    if let Some(permit) = &active.admission {
                        permit.end_work()?;
                    }
                }
                self.close_side_question_channel(session)?;
            }
            ChannelEvent::WriteCompleted {
                write_id,
                turn_key,
                outcome,
            } => {
                let control_write = self
                    .channels
                    .get_mut(session)
                    .ok_or(E::NotFound)?
                    .control_writes
                    .remove(&write_id);
                if control_write {
                    if !matches!(
                        outcome,
                        prismlab_runtime::process::WriteOutcome::Written { .. }
                    ) {
                        self.channels.get_mut(session).ok_or(E::NotFound)?.failed = true;
                        let interrupted = self.channels.get(session).is_some_and(|channel| {
                            channel.interruption_requested() || channel.stop_requested
                        });
                        self.abort_side_question_turn(
                            session,
                            exchange_id,
                            if interrupted {
                                TurnState::Interrupted
                            } else {
                                TurnState::Failed
                            },
                            "旁路会话的额外权限请求未能确认拒绝，已关闭该会话。",
                            false,
                        )?;
                        self.close_side_question_channel(session)?;
                    }
                } else if let Some(turn) = turn_key {
                    if !self.side_question_turn_is_current(session, &turn)? {
                        return Ok(());
                    }
                    let not_written =
                        matches!(outcome, prismlab_runtime::process::WriteOutcome::NotWritten)
                            && self
                                .channels
                                .get(session)
                                .and_then(|active| active.pending.get(&turn))
                                .is_some_and(|frame| !frame.accepted && !frame.written);
                    if !matches!(
                        outcome,
                        prismlab_runtime::process::WriteOutcome::Written { .. }
                    ) {
                        self.channels.get_mut(session).ok_or(E::NotFound)?.failed = true;
                        let interrupted = self.channels.get(session).is_some_and(|channel| {
                            channel.interruption_requested() || channel.stop_requested
                        });
                        self.abort_side_question_turn(
                            session,
                            exchange_id,
                            if interrupted {
                                TurnState::Interrupted
                            } else {
                                TurnState::Failed
                            },
                            "旁路问题未能可靠写入原生会话，已关闭该会话。",
                            not_written,
                        )?;
                        self.close_side_question_channel(session)?;
                    } else {
                        if let Some(frame) = self
                            .channels
                            .get_mut(session)
                            .ok_or(E::NotFound)?
                            .pending
                            .get_mut(&turn)
                        {
                            frame.written = true;
                        }
                        self.ack_frame(session, &turn)?;
                    }
                }
            }
            ChannelEvent::QuestionRequested { .. } | ChannelEvent::QuestionUnsupported { .. } => {
                let interrupted = self.channels.get(session).is_some_and(|channel| {
                    channel.interruption_requested() || channel.stop_requested
                });
                self.abort_side_question_turn(
                    session,
                    exchange_id,
                    if interrupted {
                        TurnState::Interrupted
                    } else {
                        TurnState::Failed
                    },
                    "旁路会话请求了额外交互，已关闭且未提交主对话。",
                    false,
                )?;
                self.close_side_question_channel(session)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn start_side_question_turn(&mut self, session: &str, exchange_id: &str) -> Result<(), E> {
        if self.channels.get(session).is_none_or(|channel| {
            channel.side_question_id.as_deref() != Some(exchange_id)
                || channel.turn.is_some()
                || !channel.ready
        }) {
            return Ok(());
        }
        let availability = self.side_question_availability_for(Some(exchange_id), Some(session));
        if !availability.available {
            self.finish_side_question(
                exchange_id,
                SideQuestionStatus::Error,
                None,
                availability.reason.as_deref(),
            )?;
            self.close_side_question_channel(session)?;
            return Ok(());
        }
        let state = self.state()?;
        let exchange = state
            .side_questions
            .get(exchange_id)
            .cloned()
            .ok_or(E::NotFound)?;
        let coordinator_session = state
            .coordinator
            .as_ref()
            .and_then(|coordinator| coordinator.session_id.as_deref());
        let source = self.channels.get(session).and_then(|channel| {
            channel
                .side_question_source_session_id
                .as_deref()
                .zip(channel.side_question_source_native_session_id.as_deref())
        });
        let source_is_current = source.is_some_and(|(source_session, source_native)| {
            coordinator_session == Some(source_session)
                && self
                    .application
                    .session(source_session)
                    .is_ok_and(|record| record.native_session_id.as_deref() == Some(source_native))
        });
        if !source_is_current {
            self.finish_side_question(
                exchange_id,
                SideQuestionStatus::Error,
                None,
                Some("主控会话已切换，旁路问题未启动。"),
            )?;
            self.close_side_question_channel(session)?;
            return Ok(());
        }
        let (instance_id, attempt_id) = {
            let active = self.channels.get(session).ok_or(E::NotFound)?;
            (
                active.context.instance.instance_id.clone(),
                active.context.attempt_id.clone(),
            )
        };
        let turn_id = fresh_id("side-turn-")?;
        let turn = ChatTurn {
            id: turn_id.clone(),
            instance_id,
            session_id: session.to_owned(),
            attempt_id,
            role: MessageAuthor::SideQuestion,
            task_id: None,
            run_id: None,
            revision: None,
            messages: vec![],
            redelivered: vec![],
            continuation_of: None,
            auto_continued_by: None,
            state: TurnState::Writing,
            native_turn_id: None,
            summary_only: true,
            last_activity_at_ms: None,
            context: None,
        };
        let pricing = match self.usage_admission(session, None) {
            Ok(pricing) => pricing,
            Err(_) => {
                self.finish_side_question(
                    exchange_id,
                    SideQuestionStatus::Error,
                    None,
                    Some("当前授权或预算不允许启动旁路提问。"),
                )?;
                self.close_side_question_channel(session)?;
                return Ok(());
            }
        };
        if let Err(error) = self
            .conversation
            .begin_priced_admitted_turn(&turn, &pricing)
        {
            let reason = match error {
                E::BudgetExhausted | E::ReportedBudgetExhausted | E::BudgetUsageUnknown => {
                    "已达到获准预算，旁路提问未启动。"
                }
                E::InvalidTransition | E::AuthorizationRequired => {
                    "对话已暂停或未授权，旁路提问未启动。"
                }
                _ => "旁路提问未能取得本次执行授权。",
            };
            self.finish_side_question(exchange_id, SideQuestionStatus::Error, None, Some(reason))?;
            self.close_side_question_channel(session)?;
            return Ok(());
        }
        let command = fresh_id("side-question-turn-")?;
        self.conversation
            .decide(&command, None, &(exchange_id, &turn_id), |state| {
                let exchange = state
                    .side_questions
                    .get_mut(exchange_id)
                    .ok_or(E::NotFound)?;
                exchange.session_id = Some(session.into());
                exchange.turn_id = Some(turn_id.clone());
                Ok(())
            })?;
        let prompt = format!(
            "请仅根据当前分支中的对话上下文回答下面的旁路问题。只回答问题，不执行任何工具或操作。\n\n{}",
            exchange.question
        );
        let sent = {
            let active = self.channels.get_mut(session).ok_or(E::NotFound)?;
            active.turn = Some(turn_id.clone());
            active.last_event = Instant::now();
            active.turn_began = active.last_event;
            active.progressed = active.last_event;
            active.answered = false;
            active.pending.insert(
                turn_id.clone(),
                crate::engine::PendingFrame {
                    tickets: vec![],
                    written: false,
                    accepted: false,
                },
            );
            active.channel.send_turn(&turn_id, &prompt)
        };
        match sent {
            Ok(_) => Ok(()),
            Err(error) => {
                // Only release the cost reservation when pre-enqueue rejection is
                // proven; `CurrentInputUncertain` (e.g. `NeedsReconciliation`) may
                // have already enqueued or written to the native process.
                let release_not_written = !matches!(error, E::CurrentInputUncertain);
                self.channels.get_mut(session).ok_or(E::NotFound)?.failed = true;
                self.abort_side_question_turn(
                    session,
                    exchange_id,
                    TurnState::Failed,
                    if release_not_written {
                        "旁路问题未能写入原生会话。"
                    } else {
                        "旁路问题写入结果未能确认。"
                    },
                    release_not_written,
                )?;
                self.close_side_question_channel(session)?;
                Ok(())
            }
        }
    }
}

fn unavailable(reason: &str) -> SideQuestionAvailability {
    SideQuestionAvailability {
        available: false,
        supported: true,
        reason: Some(reason.to_owned()),
    }
}

fn unsupported(reason: &str) -> SideQuestionAvailability {
    SideQuestionAvailability {
        available: false,
        supported: false,
        reason: Some(reason.to_owned()),
    }
}

fn side_question_attempt_can_fork(state: SessionAttemptState) -> bool {
    matches!(
        state,
        SessionAttemptState::Active | SessionAttemptState::Closed | SessionAttemptState::Starting
    )
}

fn prune_side_questions(exchanges: &mut std::collections::BTreeMap<String, SideQuestionExchange>) {
    while exchanges.len() > 50 {
        let oldest = exchanges
            .values()
            .filter(|exchange| exchange.status != SideQuestionStatus::Asking)
            .min_by_key(|exchange| (exchange.asked_at_ms, exchange.id.as_str()))
            .map(|exchange| exchange.id.clone());
        let Some(oldest) = oldest else {
            break;
        };
        exchanges.remove(&oldest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn exchange(
        id: &str,
        status: SideQuestionStatus,
        asked_at_ms: Option<u64>,
    ) -> SideQuestionExchange {
        SideQuestionExchange {
            id: id.into(),
            command_id: format!("command-{id}"),
            question: "问题".into(),
            answer: None,
            status,
            error: None,
            asked_at_ms,
            answered_at_ms: None,
            session_id: None,
            turn_id: None,
        }
    }

    #[test]
    fn request_trims_and_counts_unicode_scalar_values() {
        let request = SideQuestionRequest {
            command_id: "  ask-once  ".into(),
            question: format!("  {}  ", "界".repeat(2_000)),
        }
        .normalized()
        .unwrap();
        assert_eq!(request.command_id, "ask-once");
        assert_eq!(request.question.chars().count(), 2_000);
        assert!(
            SideQuestionRequest {
                command_id: "too-long".into(),
                question: "界".repeat(2_001),
            }
            .normalized()
            .is_err()
        );
    }

    #[test]
    fn request_rejects_empty_control_and_unknown_fields() {
        for question in [" \t\n ".to_owned(), "question\u{0007}".into()] {
            assert!(
                SideQuestionRequest {
                    command_id: "bad-question".into(),
                    question,
                }
                .normalized()
                .is_err()
            );
        }
        assert!(
            serde_json::from_value::<SideQuestionRequest>(serde_json::json!({
                "command_id":"unknown-field",
                "question":"问一下",
                "turn_id":"no"
            }))
            .is_err()
        );
    }

    #[test]
    fn retention_prunes_old_terminal_exchanges_but_never_an_asking_exchange() {
        let mut exchanges = (0..52)
            .map(|index| {
                let id = format!("old-{index:02}");
                (
                    id.clone(),
                    exchange(&id, SideQuestionStatus::Answered, Some(index)),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        exchanges.insert(
            "active".into(),
            exchange("active", SideQuestionStatus::Asking, Some(100)),
        );
        prune_side_questions(&mut exchanges);
        assert_eq!(exchanges.len(), 50);
        assert!(exchanges.contains_key("active"));
        assert!(!exchanges.contains_key("old-00"));
        assert!(exchanges.contains_key("old-50"));
        assert!(exchanges.contains_key("old-51"));
    }

    #[test]
    fn confirmed_coordinator_sessions_can_fork_across_resumable_attempt_states() {
        for state in [
            SessionAttemptState::Active,
            SessionAttemptState::Closed,
            SessionAttemptState::Starting,
        ] {
            assert!(side_question_attempt_can_fork(state));
        }
        assert!(!side_question_attempt_can_fork(
            SessionAttemptState::Reconcile
        ));
    }

    #[test]
    fn not_written_side_question_is_failed_released_and_removed_from_the_live_channel() {
        let root = std::env::temp_dir().join(format!(
            "prismlab-side-question-abort-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("work")).unwrap();
        std::fs::create_dir_all(root.join("private")).unwrap();
        let lease = prismlab_host::WorkspaceLease::acquire(
            &root.join("work"),
            &root.join("private"),
            prismlab_domain::ProjectId::new("project").unwrap(),
        )
        .unwrap();
        let mut owner = ProjectController::open(
            lease,
            "Test".into(),
            "user-token".into(),
            Box::new(SideQuestionTestFactory),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap();
        let session = "side-session";
        let exchange_id = "side-exchange";
        let turn_id = "side-turn";
        let exchange = SideQuestionExchange {
            id: exchange_id.into(),
            command_id: "ask".into(),
            question: "问题".into(),
            answer: None,
            status: SideQuestionStatus::Asking,
            error: None,
            asked_at_ms: Some(1),
            answered_at_ms: None,
            session_id: Some(session.into()),
            turn_id: Some(turn_id.into()),
        };
        owner
            .conversation
            .decide("side-question-create", None, &exchange, |state| {
                state
                    .side_questions
                    .insert(exchange.id.clone(), exchange.clone());
                Ok(())
            })
            .unwrap();
        let turn = ChatTurn {
            id: turn_id.into(),
            instance_id: "coordinator".into(),
            session_id: session.into(),
            attempt_id: "attempt".into(),
            role: MessageAuthor::SideQuestion,
            task_id: None,
            run_id: None,
            revision: None,
            messages: vec![],
            redelivered: vec![],
            continuation_of: None,
            auto_continued_by: None,
            state: TurnState::Writing,
            native_turn_id: None,
            summary_only: true,
            last_activity_at_ms: None,
            context: None,
        };
        owner
            .conversation
            .begin_priced_admitted_turn(
                &turn,
                &crate::pricing::UsageAdmission {
                    runtime: Some(AgentRuntime::Claude),
                    model_id: None,
                    channel_id: None,
                    rule_ref: None,
                },
            )
            .unwrap();
        let mut active = ActiveChannel::new(
            Box::new(SideQuestionTestChannel),
            crate::ChannelContext {
                project: crate::ProjectRegistration {
                    project_id: "project".into(),
                    name: "Test".into(),
                    workspace: root.join("work"),
                    private_state: root.join("private"),
                },
                instance: AgentInstance {
                    instance_id: "coordinator".into(),
                    version: 0,
                    label: "Coordinator".into(),
                    runtime: AgentRuntime::Claude,
                    model: None,
                    role_description: None,
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    profile: None,
                },
                session_id: session.into(),
                attempt_id: "attempt".into(),
                private_state: root.join("private"),
                resume_native: None,
                bridge_url: String::new(),
                bridge_token: String::new(),
                mode: ControlMode::Automatic,
                summary_only: true,
                runtime_version: "test".into(),
                restricted_builtin_tools: None,
                frozen_tools: None,
                launch: LaunchObservation::default(),
            },
            MessageAuthor::Lab,
            None,
        );
        active.side_question_id = Some(exchange_id.into());
        active.turn = Some(turn_id.into());
        active.pending.insert(
            turn_id.into(),
            crate::engine::PendingFrame {
                tickets: vec![],
                written: false,
                accepted: false,
            },
        );
        owner.channels.insert(session.into(), active);

        owner
            .abort_side_question_turn(
                session,
                exchange_id,
                TurnState::Failed,
                "旁路问题未能写入原生会话。",
                true,
            )
            .unwrap();

        assert_eq!(
            owner.conversation.turn(turn_id).unwrap().state,
            TurnState::Failed
        );
        assert_eq!(
            owner
                .conversation
                .cost_reservation(turn_id)
                .unwrap()
                .unwrap()
                .state,
            crate::CostReservationState::Released
        );
        assert!(owner.channels[session].turn.is_none());
        assert!(!owner.channels[session].pending.contains_key(turn_id));
        let state = owner.state().unwrap();
        let saved = &state.side_questions[exchange_id];
        assert_eq!(saved.status, SideQuestionStatus::Error);
        assert_eq!(saved.error.as_deref(), Some("旁路问题未能写入原生会话。"));

        drop(owner);
        std::fs::remove_dir_all(root).unwrap();
    }

    struct SideQuestionTestFactory;

    impl crate::ChannelFactory for SideQuestionTestFactory {
        fn availability(&self, _instance: &AgentInstance) -> crate::Availability {
            crate::Availability {
                availability: "available",
                detail: None,
            }
        }

        fn start(
            &mut self,
            _context: &crate::ChannelContext,
        ) -> Result<Box<dyn crate::NativeChannel>, E> {
            Ok(Box::new(SideQuestionTestChannel))
        }
    }

    struct SideQuestionTestChannel;

    impl crate::NativeChannel for SideQuestionTestChannel {
        fn ready(&self) -> bool {
            true
        }

        fn send_turn(&mut self, _id: &str, _text: &str) -> Result<u64, E> {
            Err(E::Unsupported)
        }

        fn interrupt(&mut self, _id: &str) -> Result<u64, E> {
            Err(E::Unsupported)
        }

        fn permission(
            &mut self,
            _id: &str,
            _decision: ChannelPermissionDecision,
        ) -> Result<u64, E> {
            Err(E::Unsupported)
        }

        fn poll(&mut self, _limit: usize) -> Result<Vec<ChannelEvent>, E> {
            Ok(Vec::new())
        }

        fn shutdown(&mut self) -> Result<prismlab_host::ChannelShutdown, E> {
            Ok(prismlab_host::ChannelShutdown {
                events: Vec::new(),
                leader_exit: None,
                termination_error: None,
                wait_error: None,
                complete: true,
                timed_out: false,
                batch_limit_reached: false,
            })
        }
    }
}
