//! What the Lab tells a Run's coordinator, unasked, when its executor stops
//! making observable progress: a process that could not be launched, a turn
//! the process never answered, a turn that has gone silent, or one that ended
//! without a submission, a question or a message. For a running process the
//! Lab only reports. Waiting, reminding or stopping stays the coordinator's
//! or the user's decision, and nothing here stops or restarts a process.
//!
//! Two different signals are used. Whether a turn was answered at all is read
//! from what the adapter recognises as an acknowledgement, output or a tool
//! call: an Agent whose model service does not answer may still write state
//! frames. Once a turn is answered, silence is measured on the process's
//! protocol stream instead: an Agent generating a long file streams fragments
//! for minutes without completing a message or a tool call, and is working.
//!
//! A stream that keeps flowing can still carry no work. When the native side
//! has announced that it is retrying a failed model request and nothing
//! recognisable followed, that is reported after the short limit; a stream
//! with no announced retry and nothing recognisable is reported only after a
//! long one, because a very long generation looks the same.

use std::time::Duration;

use prismlab_application::{Exit, FactKind, SessionCommand};

use crate::{CollaborationError as E, engine::LaunchRefusal, *};

/// A turn whose input was neither acknowledged nor followed by any output or
/// tool call is reported this long after the input was sent, once.
pub(crate) const UNANSWERED_NOTICE: Duration = Duration::from_secs(3 * 60);
/// A turn that was answered and whose process then wrote nothing at all for
/// this long is reported, once.
pub(crate) const QUIET_NOTICE: Duration = Duration::from_secs(5 * 60);
/// A turn whose process announced a retry of its model request and then
/// produced no output or tool call for this long is reported, once.
pub(crate) const RETRYING_NOTICE: Duration = Duration::from_secs(3 * 60);
/// A turn whose process keeps writing but has produced no output or tool call
/// for this long, with no retry announced, is reported, once.
pub(crate) const NO_PROGRESS_NOTICE: Duration = Duration::from_secs(15 * 60);

/// Why an executor turn is reported to its coordinator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stall {
    /// The input was never acknowledged and nothing followed it.
    Unanswered,
    /// The process answered and then wrote nothing at all.
    Silent,
    /// The process is retrying its model request and nothing came of it yet.
    Retrying,
    /// The process keeps writing, yet no output or tool call completes.
    NoProgress,
}

impl ActiveChannel {
    /// How long the current executor turn has gone without progress, when
    /// that is long enough to report, and in which way.
    fn reportable_silence(&self) -> Option<(Duration, Stall)> {
        if self.worker.is_none()
            || self.turn.is_none()
            || self.closed
            || self.failed
            || self.stopping()
            || self.quiet_noticed
        {
            return None;
        }
        if !self.answered {
            let waited = self.turn_began.elapsed();
            return (waited >= UNANSWERED_NOTICE).then_some((waited, Stall::Unanswered));
        }
        let silent = self.last_event.elapsed();
        if silent >= QUIET_NOTICE {
            return Some((silent, Stall::Silent));
        }
        let idle = self.progressed.elapsed();
        let retry_progress = self.channel.retry_progress();
        let retry_started = self.channel.last_retry().filter(|at| {
            *at > self.progressed && retry_progress.is_some()
        });
        // In the Lab's own continuation after a passing upstream failure, a
        // native retry loop usually ends in a reported failure first; only
        // the long limit applies there.
        let retry_limit = if self.lab_continuation {
            NO_PROGRESS_NOTICE
        } else {
            RETRYING_NOTICE
        };
        if let Some(retry_started) = retry_started
            && retry_started.elapsed() >= retry_limit
        {
            Some((retry_started.elapsed(), Stall::Retrying))
        } else if idle >= NO_PROGRESS_NOTICE {
            Some((idle, Stall::NoProgress))
        } else {
            None
        }
    }
}

impl ProjectController {
    /// Queues one Lab observation about `worker`'s Run for its coordinator.
    /// It is saved under `id`, so a repeat changes nothing, and it carries no
    /// progress record, so it starts a coordinator turn (`wake`).
    pub(crate) fn notify_run_coordinator(
        &mut self,
        id: String,
        worker: &WorkerAssignment,
        text: String,
    ) -> Result<(), E> {
        match self.conversation.message(&id) {
            Ok(_) => return Ok(()),
            Err(E::NotFound) => {}
            Err(error) => return Err(error),
        }
        let Some(coordinator) = self.run_coordinator(&worker.task_id, &worker.run_id)? else {
            return Ok(());
        };
        self.bind_member_run_message_source(&id, worker)?;
        self.conversation.append(ChatMessage {
            id,
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: Some(worker.instance_id.clone()),
            task_id: Some(worker.task_id.clone()),
            run_id: Some(worker.run_id.clone()),
            kind: MessageKind::Status,
            text,
            delivery: MessageDelivery::Queued,
            turn_id: None,
            recipient: Some(coordinator),
            source_outbox: None,
            target_run: None,
        })?;
        Ok(())
    }

    /// The executor's native process could not be launched. Nothing ran and no
    /// input was sent, so there is nothing to reconcile: the attempt is
    /// closed, the Run ends as failed and its coordinator receives the reason
    /// and decides who continues. The conversation is not paused for one
    /// member; the coordinator's own launch still fails the tick.
    pub(crate) fn end_unlaunched_run(
        &mut self,
        worker: &WorkerAssignment,
        refusal: LaunchRefusal,
    ) -> Result<(), E> {
        let LaunchRefusal {
            session,
            attempt,
            error,
        } = refusal;
        if matches!(error, E::StartupClosureUnconfirmed(_)) {
            self.named_startup_unconfirmed(&attempt, worker)?;
            return self.notify_run_coordinator(format!("launch-unconfirmed-{attempt}"),worker,format!(
                "执行者 {} 的原生启动失败，原受管理进程关闭尚未确认（task_id={}，run_id={}，session_id={session}）。Lab 正在继续关闭该进程；任务输入已保存，待确认关闭或用户按恢复入口核对后再继续同一任务。",worker.instance_id,worker.task_id,worker.run_id
            ));
        }
        self.session_command(
            format!("{attempt}-unlaunched"),
            &session,
            SessionCommand::CloseAttempt {
                attempt: attempt.clone(),
                evidence: "Native launch failed; the factory confirmed no remaining owned process and no Lab task input was sent.".into(),
            },
            false,
        )?;
        self.record_worker_fact(
            worker,
            &format!("{attempt}-unlaunched"),
            FactKind::Exited(Exit::Failed),
        )?;
        self.recent_failures.note(&worker.instance_id, "无法启动");
        let observed = format!(
            "执行者 {} 的原生启动失败，这次运行已按失败结束（task_id={}，run_id={}）。\n原因：{error}\n受管理进程已关闭，任务输入没有投递。",
            worker.instance_id, worker.task_id, worker.run_id
        );
        if self
            .run_coordinator(&worker.task_id, &worker.run_id)?
            .is_some()
        {
            let continuation = if self
                .member_assignment_view(&worker.task_id, worker.revision)?
                .is_some()
            {
                "可以用 lab_continue_task 继续同一任务；先处理原成员的失败原因。需要调整成员时先询问用户，不自行替代。"
            } else {
                "可以用 lab_continue_task 继续同一任务；先处理失败原因，或在获准团队中选择其他成员。"
            };
            return self.notify_run_coordinator(
                format!("launch-refused-{attempt}"),
                worker,
                format!("{observed}{continuation}"),
            );
        }
        // A Run the user dispatched directly has no coordinator to take it
        // over: the reason is shown in the conversation as a failed notice.
        self.conversation.append(ChatMessage {
            id: format!("launch-refused-{attempt}"),
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: Some(worker.instance_id.clone()),
            task_id: Some(worker.task_id.clone()),
            run_id: Some(worker.run_id.clone()),
            kind: MessageKind::Status,
            text: observed,
            delivery: MessageDelivery::Failed,
            turn_id: None,
            recipient: None,
            source_outbox: None,
            target_run: None,
        })?;
        Ok(())
    }

    /// A turn completed and the executor reported nothing through the Lab in
    /// it. Its session stays, idle, and would wait forever.
    pub(crate) fn note_unreported_turn(
        &mut self,
        turn: &str,
        worker: &WorkerAssignment,
    ) -> Result<(), E> {
        self.notify_run_coordinator(
            format!("turn-unreported-{turn}"),
            worker,
            format!(
                "执行者 {} 的本轮已结束，但没有提交结果、没有提问，也没有发来消息（task_id={}，run_id={}）。它的会话仍保留，等待后续输入。\n可以用 lab_send_message 指明 task_id 告诉它还缺什么；若判断这次运行已无法继续，用 lab_stop_run 结束它，再用 lab_continue_task 继续同一任务。",
                worker.instance_id, worker.task_id, worker.run_id
            ),
        )
    }

    /// Reports each executor turn whose process has been silent for too long,
    /// once per turn. A turn waiting for the user (an open approval or
    /// question) is silent for a known reason and is not reported; neither is
    /// anything while the Lab is paused.
    pub(crate) fn notice_quiet_executors(&mut self) -> Result<(), E> {
        if !self
            .channels
            .values()
            .any(|channel| channel.reportable_silence().is_some())
        {
            return Ok(());
        }
        let state = self.state()?;
        if state.control != LabControl::Active {
            return Ok(());
        }
        let mut quiet = vec![];
        for (session, channel) in &mut self.channels {
            let Some((silence, stall)) = channel.reportable_silence() else {
                continue;
            };
            let (Some(turn), Some(worker)) = (&channel.turn, &channel.worker) else {
                continue;
            };
            let awaits_user = state.approvals.values().any(|approval| {
                approval.decision.is_none()
                    && approval.payload["session"] == session.as_str()
                    && approval.payload["invalidated"] != true
            }) || state.questions.values().any(|question| {
                question.run_id.as_deref() == Some(&worker.run_id)
                    && question.answer.is_none()
                    && question.closed_reason.is_none()
            });
            if awaits_user {
                continue;
            }
            channel.quiet_noticed = true;
            let retry = if stall == Stall::Retrying {
                channel.channel.retry_progress()
            } else {
                None
            };
            quiet.push((
                turn.clone(),
                worker.clone(),
                silence.as_secs() / 60,
                stall,
                retry,
            ));
        }
        for (turn, worker, minutes, stall, retry) in quiet {
            // Never answering, or retrying without result, is about the
            // member, not the task: the roster remembers it, so the next
            // choice, in this conversation or another of the Project, does
            // not wait on it again.
            match stall {
                Stall::Unanswered => self.recent_failures.note(&worker.instance_id, "无响应"),
                Stall::Retrying => {}
                Stall::Silent | Stall::NoProgress => {}
            }
            let (name, task, run) = (&worker.instance_id, &worker.task_id, &worker.run_id);
            let observed = match stall {
                Stall::Unanswered => format!(
                    "执行者 {name} 的本轮输入已送出 {minutes} 分钟，它既没有确认收到，也没有任何输出或工具调用（task_id={task}，run_id={run}）。\n常见原因是它使用的模型服务没有应答。可以继续等待；"
                ),
                Stall::Silent => format!(
                    "执行者 {name} 的进程已 {minutes} 分钟没有任何数据传出，本轮尚未结束（task_id={task}，run_id={run}）。\n这不一定是故障：一条长命令可能安静一段时间。可以继续等待；"
                ),
                Stall::Retrying => {
                    let attempt = retry
                        .and_then(|progress| match (progress.attempt, progress.max_attempts) {
                            (Some(attempt), Some(max)) => Some(format!("第 {attempt}/{max} 次")),
                            (Some(attempt), None) => Some(format!("第 {attempt} 次")),
                            _ => None,
                        })
                        .map(|value| format!("（{value}）"))
                        .unwrap_or_default();
                    let wait = retry
                        .filter(|progress| {
                            progress.phase == prismlab_host::NativeRetryPhase::Waiting
                        })
                        .and_then(|progress| progress.wait_ms)
                        .map(|wait_ms| {
                            format!("，下一次尝试还需约 {} 秒", wait_ms.div_ceil(1000))
                        })
                        .unwrap_or_default();
                    format!(
                        "执行者 {name} 正在重试模型请求{attempt}{wait}；本次重试已等待 {minutes} 分钟（task_id={task}，run_id={run}）。上游尚未返回时可继续等待；轮次结束后按实际失败原因继续同一任务。"
                    )
                }
                Stall::NoProgress => format!(
                    "执行者 {name} 的进程一直在传数据，但已 {minutes} 分钟没有完成任何输出或工具调用（task_id={task}，run_id={run}）。\n这不一定是故障：它可能在生成很长的内容，也可能卡在内部循环。可以继续等待；"
                ),
            };
            self.notify_run_coordinator(
                format!("turn-quiet-{turn}"),
                &worker,
                format!(
                    "{observed}若判断它已卡住，用 lab_stop_run 结束这次运行，再用 lab_continue_task 把同一任务交给其他成员。"
                ),
            )?;
        }
        Ok(())
    }
}
