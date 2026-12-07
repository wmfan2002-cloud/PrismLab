//! Why a native turn failed, as the feed, the page and the coordinator see
//! it. The host already replaced the launch environment values, removed
//! control characters and unwrapped JSON error bodies; this module applies the
//! activity redaction exit line by line and then the display bound. The
//! classification is display and policy data only: the turn stays failed.

use std::{collections::BTreeMap, time::Duration};

use prismlab_domain::{TaskControl, TaskId};
use prismlab_host::NativeTurnError;
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{
    ChatMessage, ChatTurn, CollaborationError as E, ConversationStore, LabControl, LabState,
    MessageAuthor, MessageDelivery, MessageKind, ProjectController, TurnState, WorkerAssignment,
    activity::{Redactor, boundary},
    activity_store::next_value,
    app_error,
    store::{decode, encode},
    valid_id,
};

/// v8: one failure reason per native turn, beside the turn record like usage.
pub(crate) const MIGRATE_V8: &str =
    "CREATE TABLE turn_errors(turn TEXT PRIMARY KEY REFERENCES turns(id),record TEXT NOT NULL);";
pub(crate) const V8_COLUMNS: &str = "SELECT turn,record FROM turn_errors LIMIT 0";
/// Display bound of the redacted reason, in UTF-8 bytes.
pub const TURN_ERROR_MESSAGE_MAX: usize = 2 * 1024;

/// A failed turn's reason: a stable `code` naming the failure path, a
/// `category` (`auth_required`, `model_unavailable`, `quota_exceeded`,
/// `rate_limited`, `upstream_transient` or `other`), the `source` of the text
/// (`native`, `stderr`, `local` for Lab diagnostics, or `none`), the redacted
/// and bounded `message` (`None` when no usable text was reported) and whether
/// a bound dropped part of it. No raw native frame or raw stderr is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnError {
    pub code: String,
    pub category: String,
    pub source: String,
    pub message: Option<String>,
    pub truncated: bool,
}

impl TurnError {
    pub(crate) fn from_native(error: &NativeTurnError) -> Self {
        let mut truncated = error.truncated;
        let message = error.message.as_deref().and_then(|text| {
            let mut redactor = Redactor::default();
            let text = text
                .lines()
                .map(|line| redactor.line(line))
                .collect::<Vec<_>>()
                .join("\n");
            let end = boundary(&text, TURN_ERROR_MESSAGE_MAX);
            truncated |= end < text.len();
            let text = text[..end].trim();
            (!text.is_empty()).then(|| text.to_owned())
        });
        Self {
            code: error.code.into(),
            category: error.category.as_str().into(),
            source: error.source.as_str().into(),
            message,
            truncated,
        }
    }

    fn category_label(&self) -> &'static str {
        category_label(&self.category)
    }

    /// The failure fact as the coordinator receives it, with what the Lab
    /// already did about it (`note`).
    pub(crate) fn feedback(&self, executor: &str, note: Option<&str>) -> String {
        let reason = match &self.message {
            Some(message) => format!(
                "原生原因（{}，已脱敏{}）：\n{message}",
                if self.source == "stderr" {
                    "来自进程错误输出"
                } else {
                    "来自原生终态"
                },
                if self.truncated { "、已截断" } else { "" }
            ),
            None if self.code == "acp_turn_without_output" => {
                "原生返回了结束信号，但这一轮没有答复、推理或工具活动。Lab 已记录为失败，请核对该助手的连接和模型状态。".into()
            }
            None => "原生未提供原因，只有错误码。".into(),
        };
        let note = note.map(|note| format!("\n{note}")).unwrap_or_default();
        format!(
            "执行者 {executor} 的本轮原生请求失败（错误码 {}，分类 {} / {}）。\n{reason}{note}\n按用户规则与已有授权处理失败原因，再决定继续或改派。",
            self.code,
            self.category,
            self.category_label()
        )
    }
}

pub(crate) fn category_label(category: &str) -> &'static str {
    match category {
        "auth_required" => "需要登录或认证",
        "model_unavailable" => "模型不可用",
        "quota_exceeded" => "额度不足",
        "rate_limited" => "请求过于频繁",
        "upstream_transient" => "上游暂时不可用",
        _ => "其他",
    }
}

impl ConversationStore {
    pub fn turn_error(&self, turn: &str) -> Result<Option<TurnError>, E> {
        valid_id(turn)?;
        self.turn(turn)?;
        self.connection
            .query_row(
                "SELECT record FROM turn_errors WHERE turn=?1",
                [turn],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .map(|text| decode(&text))
            .transpose()
    }

    /// The first reason of a still-active turn is kept; repeats change nothing.
    pub(crate) fn save_turn_error(&mut self, turn: &str, error: &TurnError) -> Result<bool, E> {
        valid_id(turn)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let active: bool = transaction
            .query_row("SELECT active=1 FROM turns WHERE id=?1", [turn], |row| {
                row.get(0)
            })
            .optional()?
            .ok_or(E::NotFound)?;
        if !active {
            return Ok(false);
        }
        let inserted = transaction.execute(
            "INSERT INTO turn_errors(turn,record) VALUES(?1,?2) ON CONFLICT(turn) DO NOTHING",
            params![turn, encode(error)?],
        )? == 1;
        if inserted {
            let turn: ChatTurn = decode(&transaction.query_row(
                "SELECT record FROM turns WHERE id=?1",
                [turn],
                |row| row.get::<_, String>(0),
            )?)?;
            crate::coordinator_retry::arm(&transaction, &turn, error)?;
            let rev = next_value(&transaction, "rev")?;
            transaction.execute("UPDATE turns SET rev=?1 WHERE id=?2", params![rev, turn.id])?;
            if crate::input_recovery::proves_not_received(error) {
                crate::pricing::release(
                    &transaction,
                    &turn.id,
                    crate::CostReservationRelease::NativeRefused,
                )?;
            }
        }
        transaction.commit()?;
        Ok(inserted)
    }

    /// Whether the latest turn of the Run ended with a native error whose
    /// reason was queued for its coordinator (`receive_turn_error`).
    pub(crate) fn run_failure_reported(&self, task: &str, run: &str) -> Result<bool, E> {
        failure_reported(&self.connection, task, run)
    }

    /// An explicit failed terminal state is enough, even without an error detail frame.
    pub(crate) fn latest_turn_failed(&self, session: &str) -> Result<bool, E> {
        Ok(self
            .connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM turns t WHERE t.id=(SELECT id FROM turns WHERE session=?1 ORDER BY ord DESC LIMIT 1) AND (json_extract(t.record,'$.state')='failed' OR EXISTS(SELECT 1 FROM turn_errors WHERE turn=t.id)))",
                [session],
                |row| row.get(0),
            )?)
    }
}

pub(crate) fn failure_reported(
    connection: &rusqlite::Connection,
    task: &str,
    run: &str,
) -> Result<bool, E> {
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM turns t JOIN turn_errors e ON e.turn=t.id JOIN messages m ON m.id='turn-error-'||t.id WHERE t.id=(SELECT id FROM turns WHERE task=?1 AND run=?2 ORDER BY ord DESC LIMIT 1))",
        [task, run], |row| row.get(0),
    )?)
}

impl ProjectController {
    /// Stores the reason and returns an executor failure, with it, to the
    /// Run's coordinator as a queued Lab fact. Nothing else changes: the
    /// turn end, Run facts and business state follow their own events.
    pub(crate) fn receive_turn_error(
        &mut self,
        session: &str,
        turn_id: &str,
        native: &NativeTurnError,
    ) -> Result<(), E> {
        let turn = match self.conversation.turn(turn_id) {
            Ok(turn) => turn,
            Err(E::NotFound) => return Ok(()),
            Err(error) => return Err(error),
        };
        let error = TurnError::from_native(native);
        if !self.conversation.save_turn_error(turn_id, &error)? {
            return Ok(());
        }
        let Some(worker) = self.channels.get(session).and_then(|c| c.worker.clone()) else {
            return Ok(());
        };
        if turn.role != MessageAuthor::Executor || turn.run_id.as_deref() != Some(&worker.run_id) {
            return Ok(());
        }
        // A failure about the member itself, not the task, is remembered for
        // the roster so that the next choice does not walk into it again.
        if error.category != "other" {
            self.recent_failures
                .note(&worker.instance_id, error.category_label());
        }
        // A passing upstream failure is continued by the Lab in this same
        // session; the coordinator hears of it when that row of continuations
        // ends, with how many were used.
        if self.arm_executor_retry(session, turn_id, &worker, &error)? {
            return Ok(());
        }
        let note = self.end_executor_retry_row(&worker.run_id, &error)?;
        self.report_turn_error(
            &worker.task_id,
            &worker.run_id,
            &worker.instance_id,
            turn_id,
            &error,
            note.as_deref(),
        )
    }

    /// Queues an executor's failed turn, with its reason, for the Run's
    /// coordinator under `turn-error-{turn}`, the id `run_failure_reported`
    /// and `wake` look for. A Run the user dispatched directly has no
    /// coordinator to tell.
    fn report_turn_error(
        &mut self,
        task_id: &str,
        run_id: &str,
        instance_id: &str,
        turn_id: &str,
        error: &TurnError,
        note: Option<&str>,
    ) -> Result<(), E> {
        let task = self
            .application
            .task(&TaskId::new(task_id).map_err(|_| E::CorruptStore)?)
            .map_err(app_error)?
            .task;
        let Some(coordinator) = task
            .runs()
            .iter()
            .find(|run| run.id.as_str() == run_id)
            .and_then(|run| run.coordinator.as_ref())
            .map(|id| id.as_str().to_owned())
        else {
            return Ok(());
        };
        let id = format!("turn-error-{turn_id}");
        if self.conversation.message(&id).is_ok() {
            return Ok(());
        }
        self.conversation.append(ChatMessage {
            id,
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: Some(instance_id.to_owned()),
            task_id: Some(task_id.to_owned()),
            run_id: Some(run_id.to_owned()),
            kind: MessageKind::Status,
            text: error.feedback(instance_id, note),
            delivery: MessageDelivery::Queued,
            turn_id: None,
            recipient: Some(coordinator),
            source_outbox: None,
            target_run: None,
        })?;
        Ok(())
    }
}

/// The wait before each automatic continuation after a passing upstream
/// failure, of the coordinator's turn and of an executor's alike.
pub(crate) const TRANSIENT_RETRY_WAITS: [Duration; 3] = [
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(60),
];

pub(crate) fn not_stopped(state: &LabState, turn: &ChatTurn) -> bool {
    !state.scoped_controls.values().flatten().any(|binding| {
        binding.session_id == turn.session_id
            && binding.attempt_id == turn.attempt_id
            && binding.turn_id.as_ref().is_none_or(|id| id == &turn.id)
    })
}

/// Called inside the turn's completion transaction, so a service interruption
/// cannot publish Completed without the corresponding prior failure receipts.
pub(crate) fn mark_auto_continuation(
    connection: &rusqlite::Connection,
    completed: &ChatTurn,
) -> Result<(), E> {
    if completed.state != TurnState::Completed
        || completed.role != MessageAuthor::Coordinator
        || completed.summary_only
        || completed.continuation_of.is_none()
    {
        return Ok(());
    }
    let state: LabState = decode(&connection.query_row(
        "SELECT state FROM lab_state WHERE singleton=1",
        [],
        |row| row.get::<_, String>(0),
    )?)?;
    if !not_stopped(&state, completed) {
        return Ok(());
    }
    let mut previous = completed.continuation_of.clone();
    let mut seen = std::collections::BTreeSet::from([completed.id.clone()]);
    for _ in 0..TRANSIENT_RETRY_WAITS.len() {
        let Some(id) = previous else {
            break;
        };
        if !seen.insert(id.clone()) {
            return Err(E::CorruptStore);
        }
        let text = connection
            .query_row("SELECT record FROM turns WHERE id=?1", [&id], |row| {
                row.get::<_, String>(0)
            })
            .optional()?
            .ok_or(E::CorruptStore)?;
        let mut source: ChatTurn = decode(&text)?;
        if source.state != TurnState::Failed
            || source.role != MessageAuthor::Coordinator
            || source.summary_only
            || source.session_id != completed.session_id
            || source.instance_id != completed.instance_id
            || !not_stopped(&state, &source)
        {
            break;
        }
        previous = source.continuation_of.clone();
        if source.auto_continued_by.is_none() {
            source.auto_continued_by = Some(completed.id.clone());
            connection.execute(
                "UPDATE turns SET record=?1,rev=?2 WHERE id=?3",
                params![encode(&source)?, next_value(connection, "rev")?, id],
            )?;
        }
    }
    Ok(())
}
/// Message id prefix of the Lab's continuation note to an executor.
pub(crate) const RETRY_NOTE_PREFIX: &str = "executor-retry-";
/// Message id prefix of the progress note its coordinator gets while a
/// continuation waits (`wake`); it never starts a coordinator turn.
pub(crate) const RETRY_WAIT_PREFIX: &str = "executor-retry-wait-";

/// A failure that passes by itself (`upstream_transient`, `rate_limited`).
/// Login, quota, model and unknown failures never are.
pub(crate) fn transient(category: &str) -> bool {
    matches!(category, "upstream_transient" | "rate_limited")
}

pub(crate) fn transient_turn(error: &TurnError) -> bool {
    if error.code.starts_with("acp_resume_") {
        return error.code == "acp_resume_transient_failure" && transient(&error.category);
    }
    if error.code.starts_with("acp_load_") || error.code == "acp_auth_required" {
        return false;
    }
    transient(&error.category)
}

impl ProjectController {
    pub(crate) fn coordinator_continuation_of(
        &self,
        session: &str,
        instance: &str,
        messages: &[ChatMessage],
    ) -> Result<Option<String>, E> {
        let state = self.state()?;
        let mut sources = vec![];
        for message in messages {
            if message.author != MessageAuthor::Lab
                || message.kind != MessageKind::Status
                || message.source_outbox.is_some()
                || message.recipient.as_deref() != Some(instance)
            {
                continue;
            }
            let Some(id) = message.id.strip_prefix("lead-retry-") else {
                continue;
            };
            let turn = self.conversation.turn(id)?;
            if turn.state == TurnState::Failed
                && turn.role == MessageAuthor::Coordinator
                && turn.session_id == session
                && turn.instance_id == instance
                && state.coordinator_retry.as_ref().is_some_and(|retry| {
                    retry.failed_turn == id && retry.phase == crate::CoordinatorRetryPhase::Queued
                })
                && not_stopped(&state, &turn)
                && self
                    .saved_turn_error(id)?
                    .is_some_and(|error| transient_turn(&error))
            {
                sources.push((message.sequence, id.to_owned()));
            }
        }
        Ok(sources
            .into_iter()
            .max_by_key(|(sequence, _)| *sequence)
            .map(|(_, id)| id))
    }
}

/// One row of the Lab's continuations of an executor Run after passing
/// upstream failures, kept in `LabState` by Run so that a restart neither
/// resets the count nor loses the failure. Same member, same Run, same native
/// session; the task's retry count is not used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutorRetry {
    pub task_id: String,
    pub instance_id: String,
    pub session_id: String,
    /// The failed turn the armed continuation answers.
    pub failed_turn: String,
    /// `upstream_transient` or `rate_limited`.
    pub category: String,
    /// Continuations armed in this row, the current one included (1..=3).
    pub attempts: u8,
    /// Cumulative native retries (such as Pi's internal `auto_retry`) counted
    /// against this Run's shared transient retry budget.
    #[serde(default)]
    pub native_attempts: u8,
    /// Unix ms from which the continuation may be sent; `None` until the
    /// failed turn has ended, and again once sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_ms: Option<u64>,
    /// The continuation note was queued to the executor.
    #[serde(default)]
    pub sent: bool,
    /// The failed turn showed command, file, web, MCP, Lab or sub-agent
    /// activity. Shown, and named to the executor; not a gate.
    #[serde(default)]
    pub tools_ran: bool,
}

/// Why a due continuation waits, as the page shows it; `None` for a wait the
/// page does not name.
const SHOWN_HOLDS: [&str; 8] = [
    "paused",
    "budget",
    "cost_reservation",
    "parallel_limit",
    "dependencies",
    "global_process_limit",
    "instance_parallel_limit",
    "runtime_parallel_limit",
];

impl ProjectController {
    /// Arms a continuation for the executor's failed turn when the failure
    /// passes by itself, nobody asked the session to stop, and the Run's row
    /// has continuations left in this session.
    fn arm_executor_retry(
        &mut self,
        session: &str,
        turn: &str,
        worker: &WorkerAssignment,
        error: &TurnError,
    ) -> Result<bool, E> {
        if !transient_turn(error)
            || self
                .channels
                .get(session)
                .is_none_or(|channel| channel.stop_requested || channel.interruption_requested())
        {
            return Ok(false);
        }
        let Some(current_native) = crate::coordinator_retry::pi_native_retry_attempts(error) else {
            return Ok(false);
        };
        let (prev_lab, prev_native) = match self.state()?.executor_retries.get(&worker.run_id) {
            None => (0u8, 0u8),
            Some(row) if row.session_id == session => (row.attempts, row.native_attempts),
            Some(_) => return Ok(false),
        };
        let total_native = usize::from(prev_native)
            .saturating_add(usize::try_from(current_native).unwrap_or(usize::MAX));
        let consumed = usize::from(prev_lab).saturating_add(total_native);
        if consumed >= TRANSIENT_RETRY_WAITS.len() {
            return Ok(false);
        }
        let attempts = prev_lab + 1;
        let native_attempts = u8::try_from(total_native).unwrap_or(u8::MAX);
        let row = ExecutorRetry {
            task_id: worker.task_id.clone(),
            instance_id: worker.instance_id.clone(),
            session_id: session.into(),
            failed_turn: turn.into(),
            category: error.category.clone(),
            attempts,
            native_attempts,
            due_ms: None,
            sent: false,
            tools_ran: false,
        };
        self.conversation.decide(
            &format!("executor-retry-{turn}-armed"),
            None,
            &(&worker.run_id, &row),
            |state| {
                state
                    .executor_retries
                    .insert(worker.run_id.clone(), row.clone());
                Ok(())
            },
        )?;
        Ok(true)
    }

    /// Ends the Run's row when a failure goes to the coordinator after all,
    /// and says how many continuations it already used.
    fn end_executor_retry_row(
        &mut self,
        run: &str,
        error: &TurnError,
    ) -> Result<Option<String>, E> {
        let current_native = crate::coordinator_retry::pi_native_retry_attempts(error);
        let Some(row) = self.state()?.executor_retries.get(run).cloned() else {
            return Ok(match current_native {
                Some(native) if native > 0 && transient(&error.category) => Some(format!(
                    "执行者原生已自动重试 {native} 次，仍然失败；Lab 不再叠加同会话自动继续。"
                )),
                None if error.code.starts_with("pi_") && transient(&error.category) => {
                    Some("执行者原生重试次数未知，Lab 已停止继续自动重试。".into())
                }
                _ => None,
            });
        };
        self.remove_executor_retry(run, &row)?;
        let used = if row.sent {
            row.attempts
        } else {
            row.attempts.saturating_sub(1)
        };
        let native_total = usize::from(row.native_attempts)
            .saturating_add(usize::try_from(current_native.unwrap_or(0)).unwrap_or(0));
        let combined = usize::from(used).saturating_add(native_total);
        Ok(if used == 0 && native_total == 0 {
            None
        } else if transient(&error.category) && combined >= TRANSIENT_RETRY_WAITS.len() {
            if native_total > 0 && used > 0 {
                Some(format!(
                    "执行者原生重试 {native_total} 次且 Lab 同会话自动继续 {used} 次，仍未恢复。"
                ))
            } else if native_total > 0 {
                Some(format!(
                    "执行者原生已自动重试 {native_total} 次，仍然失败；Lab 不再叠加同会话自动继续。"
                ))
            } else {
                let waits = TRANSIENT_RETRY_WAITS
                    .iter()
                    .map(|wait| wait.as_secs().to_string())
                    .collect::<Vec<_>>()
                    .join("、");
                Some(format!(
                    "Lab 已在同一会话中自动继续 {used} 次（分别等待 {waits} 秒），仍然失败。"
                ))
            }
        } else if native_total > 0 && used > 0 {
            Some(format!(
                "此前执行者原生重试 {native_total} 次，Lab 已在同一会话中自动继续 {used} 次。"
            ))
        } else if native_total > 0 {
            Some(format!("此前执行者原生已自动重试 {native_total} 次。"))
        } else {
            Some(format!(
                "此前 Lab 已因上游暂时故障在同一会话中自动继续 {used} 次。"
            ))
        })
    }

    fn remove_executor_retry(&mut self, run: &str, row: &ExecutorRetry) -> Result<(), E> {
        self.conversation.decide(
            &format!("executor-retry-{}-end", row.failed_turn),
            None,
            &(run, &row.failed_turn),
            |state| {
                if state
                    .executor_retries
                    .get(run)
                    .is_some_and(|stored| stored.failed_turn == row.failed_turn)
                {
                    state.executor_retries.remove(run);
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    /// An executor turn ended. The failure armed for it starts its wait,
    /// unless the Run can no longer go on; any other end of that turn, or the
    /// end of the continuation turn itself, ends the row. Returns whether the
    /// session stays open for the continuation.
    pub(crate) fn settle_executor_retry(
        &mut self,
        session: &str,
        turn: &str,
        worker: &WorkerAssignment,
        outcome: prismlab_host::ChannelTurnOutcome,
    ) -> Result<bool, E> {
        use prismlab_host::ChannelTurnOutcome as Outcome;
        let Some(row) = self.state()?.executor_retries.get(&worker.run_id).cloned() else {
            return Ok(false);
        };
        if row.session_id != session {
            return Ok(false);
        }
        if row.failed_turn != turn {
            // The continuation turn ended without a new passing failure: the
            // row is over, and that turn's own outcome is reported as usual.
            if row.sent {
                self.remove_executor_retry(&worker.run_id, &row)?;
            }
            return Ok(false);
        }
        if row.sent || row.due_ms.is_some() {
            return Ok(!row.sent);
        }
        let why = match outcome {
            Outcome::Completed => {
                // It completed after all: the reason goes up as it always did.
                if let Some(error) = self.saved_turn_error(turn)? {
                    self.report_turn_error(
                        &row.task_id,
                        &worker.run_id,
                        &row.instance_id,
                        turn,
                        &error,
                        None,
                    )?;
                }
                self.remove_executor_retry(&worker.run_id, &row)?;
                return Ok(false);
            }
            Outcome::Interrupted => Some("运行已被停止"),
            Outcome::Failed => self.executor_retry_blocker(&worker.run_id, &row)?,
        };
        if let Some(why) = why {
            self.abandon_executor_retry(&worker.run_id, why)?;
            return Ok(false);
        }
        let tools_ran = self.conversation.turn_ran_tools(turn)?;
        let total_step = usize::from(row.attempts)
            .saturating_add(usize::from(row.native_attempts))
            .clamp(1, TRANSIENT_RETRY_WAITS.len());
        let wait = TRANSIENT_RETRY_WAITS[total_step - 1];
        let due = crate::materials::now_ms()?.saturating_add(wait.as_millis() as u64);
        self.conversation.decide(
            &format!("executor-retry-{turn}-due"),
            None,
            &(&worker.run_id, turn),
            |state| {
                if let Some(stored) = state.executor_retries.get_mut(&worker.run_id)
                    && stored.failed_turn == turn
                {
                    stored.due_ms = Some(due);
                    stored.tools_ran = tools_ran;
                }
                Ok(())
            },
        )?;
        let id = format!("{RETRY_WAIT_PREFIX}{turn}");
        if self.conversation.message(&id).is_ok() {
            return Ok(true);
        }
        let mut text = format!(
            "执行者 {} 本轮因“{}”失败（task_id={}，run_id={}）。Lab 将在 {} 秒后在同一会话中自动继续（第 {}/{} 次），不计入任务的重试次数；继续后的结果或最终失败会再告知，此前无需处理。",
            row.instance_id,
            category_label(&row.category),
            row.task_id,
            worker.run_id,
            wait.as_secs(),
            row.attempts,
            TRANSIENT_RETRY_WAITS.len()
        );
        if tools_ran {
            text.push_str("这一轮已有命令、文件或外部工具调用，继续时由执行者先核对已完成的部分。");
        }
        // A Run the user dispatched directly has nobody to tell: the note is
        // only shown, like other Lab notices of such a Run.
        let coordinator = self.run_coordinator(&row.task_id, &worker.run_id)?;
        self.conversation.append(ChatMessage {
            id,
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: Some(row.instance_id.clone()),
            task_id: Some(row.task_id.clone()),
            run_id: Some(worker.run_id.clone()),
            kind: MessageKind::Status,
            text,
            delivery: if coordinator.is_some() {
                MessageDelivery::Queued
            } else {
                MessageDelivery::Processed
            },
            turn_id: None,
            recipient: coordinator,
            source_outbox: None,
            target_run: None,
        })?;
        Ok(true)
    }

    fn saved_turn_error(&self, turn: &str) -> Result<Option<TurnError>, E> {
        match self.conversation.turn_error(turn) {
            Err(E::NotFound) => Ok(None),
            other => other,
        }
    }

    /// Why the Run's armed continuation can no longer be sent, if so.
    fn executor_retry_blocker(
        &self,
        run: &str,
        row: &ExecutorRetry,
    ) -> Result<Option<&'static str>, E> {
        let Some(channel) = self.channels.get(&row.session_id) else {
            return Ok(Some("Lab 服务已重启，原会话不在运行"));
        };
        let Some(worker) = channel.worker.as_ref().filter(|w| w.run_id == run) else {
            return Ok(Some("会话已不可用"));
        };
        if channel.stop_requested {
            return Ok(Some("运行已被停止"));
        }
        if channel.closed
            || channel.closing
            || channel.failed
            || channel.stopping()
            || !channel.channel.ready()
        {
            return Ok(Some("会话已不可用"));
        }
        let task = self
            .application
            .task(&TaskId::new(&row.task_id).map_err(|_| E::CorruptStore)?)
            .map_err(app_error)?
            .task;
        if self
            .application
            .run_customization(task.id(), run)
            .map_err(app_error)?
            .turn_budget_exhausted
        {
            return Ok(Some("本运行的轮次上限已用完"));
        }
        Ok(if task.control() == TaskControl::Cancelled {
            Some("任务已取消")
        } else if task.current_revision().number.get() != worker.revision {
            Some("任务要求已修订")
        } else if task
            .runs()
            .iter()
            .find(|r| r.id.as_str() == run)
            .is_none_or(|r| !r.is_live() || r.review_closed)
        {
            Some("运行已结束")
        } else if task
            .submissions()
            .iter()
            .any(|s| s.run_id.as_str() == run && s.revision.get() == worker.revision)
        {
            Some("执行者已提交结果")
        } else {
            None
        })
    }

    /// Why a due continuation waits now, or `None` when it can be sent. A
    /// hold is not a failure and writes nothing.
    fn executor_retry_hold(
        &self,
        run: &str,
        row: &ExecutorRetry,
    ) -> Result<Option<&'static str>, E> {
        let state = self.state()?;
        if state.control != LabControl::Active || self.shutdown_requested {
            return Ok(Some("paused"));
        }
        if !self.execution_permitted()? {
            return Ok(Some("budget"));
        }
        let task = self
            .application
            .task(&TaskId::new(&row.task_id).map_err(|_| E::CorruptStore)?)
            .map_err(app_error)?
            .task;
        if task.control() == TaskControl::Paused {
            return Ok(Some("paused"));
        }
        if let Some(worker) = self
            .channels
            .get(&row.session_id)
            .and_then(|channel| channel.worker.as_ref())
            .filter(|worker| worker.run_id == run)
        {
            if let Some(reason) = self.worker_input_hold(worker)? {
                return Ok(Some(reason));
            }
        }
        if state.approvals.values().any(|approval| {
            approval.decision.is_none()
                && approval.payload["session"] == row.session_id.as_str()
                && approval.payload["invalidated"] != true
        }) {
            return Ok(Some("approval"));
        }
        let occupied = self
            .channels
            .values()
            .filter(|channel| channel.worker.is_some() && channel.occupies_slot())
            .count();
        if occupied >= self.parallel_limit()? {
            return Ok(Some("parallel_limit"));
        }
        let instance = if let Some(channel) = self.channels.get(&row.session_id) {
            channel.context.instance.clone()
        } else {
            let record = self
                .application
                .session(&row.session_id)
                .map_err(app_error)?;
            let worker = self.recovery_worker(&record)?.ok_or(E::CorruptStore)?;
            self.worker_admission_instance(&row.instance_id, Some(&worker))?
        };
        self.admission_reason(&instance, false, true)
    }

    /// Ends the row without the continuation and reports the failed turn to
    /// the coordinator, saying why the Lab did not go on.
    fn abandon_executor_retry(&mut self, run: &str, why: &str) -> Result<(), E> {
        let Some(row) = self.state()?.executor_retries.get(run).cloned() else {
            return Ok(());
        };
        if !row.sent
            && let Some(error) = self.saved_turn_error(&row.failed_turn)?
        {
            let note = format!(
                "Lab 原定在同一会话中自动继续（第 {}/{} 次），但{why}，未再继续。",
                row.attempts,
                TRANSIENT_RETRY_WAITS.len()
            );
            self.report_turn_error(
                &row.task_id,
                run,
                &row.instance_id,
                &row.failed_turn,
                &error,
                Some(&note),
            )?;
        }
        self.remove_executor_retry(run, &row)
    }

    /// The executor's process exited. A continuation still waiting cannot
    /// reach it: the failure is reported before the exit is recorded, so that
    /// the exit is folded into it (`wake`) instead of calling a second time.
    pub(crate) fn executor_retry_exited(&mut self, session: &str, run: &str) -> Result<(), E> {
        let Some(row) = self.state()?.executor_retries.get(run).cloned() else {
            return Ok(());
        };
        if row.session_id != session {
            return Ok(());
        }
        if row.sent {
            // Its continuation turn ran; that turn and this exit report themselves.
            return self.remove_executor_retry(run, &row);
        }
        let why = if self
            .channels
            .get(session)
            .is_some_and(|channel| channel.stop_requested)
        {
            "运行已被停止"
        } else {
            "原生进程已退出"
        };
        self.abandon_executor_retry(run, why)
    }

    /// Whether the Run waits for a continuation not yet sent. Other input for
    /// it waits too and goes along with the continuation, so the wait is kept.
    pub(crate) fn executor_retry_waiting(&self, run: &str) -> Result<bool, E> {
        Ok(self
            .state()?
            .executor_retries
            .get(run)
            .is_some_and(|row| !row.sent))
    }

    /// Sends each due continuation as one Lab note to its executor's session,
    /// which `schedule` then starts like any other input, spending one Run
    /// turn and one conversation turn. A Run that can no longer go on ends its
    /// row and reports the failure; an exhausted Run turn budget ends the
    /// continuation. Conversation pause/budget, approvals and parallel limits
    /// hold it without losing the failure.
    pub(crate) fn retry_executor_turns(&mut self) -> Result<(), E> {
        let retries = self.state()?.executor_retries;
        if retries.is_empty() {
            return Ok(());
        }
        let now = crate::materials::now_ms()?;
        for (run, row) in retries {
            if row.sent {
                // In or after its continuation turn: the count is kept while
                // the Run lives, so a resumed session cannot start it afresh.
                if !self.run_live(&row.task_id, &run)? {
                    self.remove_executor_retry(&run, &row)?;
                }
                continue;
            }
            // A live session settles the row itself: the failed turn's end
            // starts the wait (`settle_executor_retry`), and a close in
            // progress reports on its process exit, with its reason.
            if self.channels.get(&row.session_id).is_some_and(|channel| {
                !channel.closed
                    && !channel.failed
                    && (row.due_ms.is_none() || channel.closing || channel.stopping())
            }) {
                continue;
            }
            if let Some(why) = self.executor_retry_blocker(&run, &row)? {
                self.abandon_executor_retry(&run, why)?;
                // Without its continuation the session ends, as after any
                // failed turn; a failed channel waits for the user's recovery.
                if let Some(channel) = self.channels.get_mut(&row.session_id)
                    && !channel.closed
                    && !channel.failed
                    && channel.turn.is_none()
                {
                    channel.closing = true;
                }
                continue;
            }
            let Some(due) = row.due_ms else {
                continue;
            };
            if now < due || self.executor_retry_hold(&run, &row)?.is_some() {
                continue;
            }
            let id = format!("{RETRY_NOTE_PREFIX}{}", row.failed_turn);
            if matches!(self.conversation.message(&id), Err(E::NotFound)) {
                self.conversation.append(ChatMessage {
                    id,
                    sequence: 0,
                    author: MessageAuthor::Lab,
                    instance_id: None,
                    task_id: Some(row.task_id.clone()),
                    run_id: Some(run.clone()),
                    kind: MessageKind::Status,
                    text: format!(
                        "你上一轮因“{}”中断，没有完成。这是 Lab 在同一会话中的第 {}/{} 次自动继续：先核对上一轮已经执行的命令、改动的文件和已发出的消息，已完成的不要重做，再从中断处继续本任务，完成后照常用 lab_submit 提交。",
                        category_label(&row.category),
                        row.attempts,
                        TRANSIENT_RETRY_WAITS.len()
                    ),
                    delivery: MessageDelivery::Queued,
                    turn_id: None,
                    recipient: Some(row.instance_id.clone()),
                    source_outbox: None,
                    target_run: Some(run.clone()),
                })?;
            }
            self.conversation.decide(
                &format!("executor-retry-{}-sent", row.failed_turn),
                None,
                &(&run, &row.failed_turn),
                |state| {
                    if let Some(stored) = state.executor_retries.get_mut(&run)
                        && stored.failed_turn == row.failed_turn
                    {
                        stored.sent = true;
                        stored.due_ms = None;
                    }
                    Ok(())
                },
            )?;
        }
        Ok(())
    }

    fn run_live(&self, task: &str, run: &str) -> Result<bool, E> {
        Ok(self
            .application
            .task(&TaskId::new(task).map_err(|_| E::CorruptStore)?)
            .map_err(app_error)?
            .task
            .runs()
            .iter()
            .any(|r| r.id.as_str() == run && r.is_live()))
    }

    /// Per Run, the Lab's continuation in progress as the page and the
    /// coordinator see it. Why it waits is read now and never stored; a sent
    /// one whose session is gone is not shown as working.
    pub fn executor_retry_views(&self) -> Result<BTreeMap<String, serde_json::Value>, E> {
        let mut views = BTreeMap::new();
        for (run, row) in self.state()?.executor_retries {
            let open = self
                .channels
                .get(&row.session_id)
                .is_some_and(|channel| !channel.closed && !channel.failed);
            if !open {
                continue;
            }
            let held = match row.due_ms {
                Some(_) if !row.sent => self
                    .executor_retry_hold(&run, &row)?
                    .filter(|hold| SHOWN_HOLDS.contains(hold)),
                _ => None,
            };
            views.insert(
                run,
                serde_json::json!({
                    "attempt": row.attempts,
                    "max": TRANSIENT_RETRY_WAITS.len(),
                    "category": row.category,
                    "due_ms": row.due_ms,
                    "sent": row.sent,
                    "tools_ran": row.tools_ran,
                    "held": held,
                }),
            );
        }
        for (_, value) in self.session_resume_retry_views()? {
            if let Some(run) = value["run_id"].as_str() {
                views.insert(run.into(), value);
            }
        }
        Ok(views)
    }
}

#[cfg(test)]
#[path = "tests/turn_errors.rs"]
mod tests;
