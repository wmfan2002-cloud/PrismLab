//! Which returned material starts a coordinator turn by itself.
//!
//! Executor feedback is always saved, shown and eventually delivered. Records
//! that only report progress (input receipt, observed start, revision
//! adoption, a successful exit after a formal submission of the current
//! revision, a failed exit after its native turn failure was already queued
//! for the coordinator with the reason) do not wake the coordinator on their
//! own: they travel, as a
//! compact summary, with the next input that does need its handling. Anything
//! not recognised as progress is treated as needing the coordinator, so
//! unknown material is never parked. A coordinator turn with tools receives
//! each such feedback fact as a bounded return card with a read pointer
//! (`return_card`); the stored message keeps the full fact.

use crate::{CollaborationError as E, *};
use prismlab_application::{Command, Exit, Fact, FactKind, OutboundMessage, ReportedOutcome};
use prismlab_domain::TaskId;

/// Inputs that need the coordinator in one turn, as before.
pub(crate) const ACTIONABLE_BATCH: usize = 16;
/// Progress records attached to one turn. Others stay queued for a later
/// turn; they are never dropped.
pub(crate) const PROGRESS_BATCH: usize = 32;
/// Eligible queued inputs collected for one scheduling decision.
pub(crate) const PENDING_WINDOW: usize = 256;
/// Characters of a returned summary, observation detail or blocked waiting
/// list shown in a coordinator's return card.
pub(crate) const RETURN_CARD_CHARS: usize = 600;

/// Shared classification for live scheduling and closed-Project eligibility.
/// The caller supplies the original Run's current submission/error facts.
pub(crate) fn progress_feedback(
    message: &OutboundMessage,
    submitted_current: bool,
    failure_reported: bool,
) -> Option<&'static str> {
    if message.kind != prismlab_application::MessageKind::Feedback {
        return None;
    }
    let Command::RecordFact(fact) = &message.command else {
        return None;
    };
    match &fact.kind {
        FactKind::Delivery => Some("native input receipt recorded; execution not yet observed"),
        FactKind::Started => Some("native execution start observed"),
        FactKind::Adoption { .. } => Some("executor reported adopting the delivered revision"),
        FactKind::Exited(Exit::Succeeded) if submitted_current => Some(
            "process exited normally after this Run's formal submission of the current revision",
        ),
        FactKind::Exited(Exit::Failed) if failure_reported => Some(
            "process exited after this Run's native turn failure, already reported with its reason",
        ),
        _ => None,
    }
}

fn worker_supplement_mirror_note(message: &ChatMessage) -> Option<String> {
    if message.source_outbox.is_some()
        || message.author != MessageAuthor::User
        || message.kind != MessageKind::Text
        || message.target_run.is_some()
    {
        return None;
    }
    let (Some(task), Some(run)) = (&message.task_id, &message.run_id) else {
        return None;
    };
    if !message.id.starts_with("worker-mirror-") && !message.id.ends_with("-coordinator") {
        return None;
    }
    let rest = message
        .text
        .strip_prefix("用户给执行者的补充信息（不改变任务要求）\n")
        .or_else(|| {
            message
                .text
                .strip_prefix("用户要求将补充送到执行者当前轮（不改变任务要求）\n")
        })?;
    let mut lines = rest.splitn(3, '\n');
    let body = match (lines.next(), lines.next(), lines.next()) {
        (Some(l1), Some(l2), Some(body))
            if l1.starts_with("原消息：") && l2.starts_with("接收运行：") =>
        {
            body.trim()
        }
        _ => rest.trim(),
    };
    let formatted_body = body.replace('\n', "\n  ");
    Some(format!(
        "- message_id={} task={} run={}: 用户在执行期间向执行者补充了信息（不改变任务要求）：{}",
        message.id, task, run, formatted_body
    ))
}

impl ProjectController {
    /// The summary line of a progress-only coordinator input, or `None` when
    /// the input needs the coordinator (or is not executor feedback at all).
    pub(crate) fn progress_note(&self, message: &ChatMessage) -> Result<Option<String>, E> {
        if self
            .state()?
            .dismissed_wakeup_messages
            .contains(&message.id)
        {
            return Ok(Some(format!(
                "- message_id={} 用户已暂缓此次自动回流（原记录已保留）",
                message.id
            )));
        }
        let Some(source) = message.source_outbox else {
            // User-to-executor supplemental messages do not wake the coordinator
            // mid-run; they ride along when the executor returns (or on the next
            // actionable coordinator turn) so the coordinator has full context
            // without spending an extra turn while the worker is still running.
            if let Some(note) = worker_supplement_mirror_note(message) {
                return Ok(Some(note));
            }
            // The Lab's note that it will continue an executor after a
            // passing upstream failure (`turn_errors`) needs nothing yet.
            return Ok((message.author == MessageAuthor::Lab
                && message.kind == MessageKind::Status
                && message
                    .id
                    .starts_with(crate::turn_errors::RETRY_WAIT_PREFIX))
            .then(|| {
                format!(
                    "- message_id={} {}",
                    message.id,
                    message.text.lines().next().unwrap_or("")
                )
            }));
        };
        if message.author != MessageAuthor::Lab || message.kind != MessageKind::Status {
            return Ok(None);
        }
        let record = self.application.outbox(source).map_err(app_error)?;
        Ok(self
            .progress_record(&record.message)?
            .map(|note| format!("- message_id={} {note}", message.id)))
    }

    /// Classifies one outbound feedback record. Submissions, observations,
    /// failed or interrupted exits and any exit without a formal submission
    /// of the current revision by that Run need handling, as does anything
    /// that is not a recorded Run fact.
    pub(crate) fn progress_record(&self, message: &OutboundMessage) -> Result<Option<String>, E> {
        if message.kind != prismlab_application::MessageKind::Feedback {
            return Ok(None);
        }
        let Command::RecordFact(fact) = &message.command else {
            return Ok(None);
        };
        let submitted_current = match &fact.kind {
            FactKind::Exited(Exit::Succeeded) => {
                let task = self
                    .application
                    .task(&TaskId::new(&message.task).map_err(|_| E::CorruptStore)?)
                    .map_err(app_error)?
                    .task;
                let current = task.current_revision().number;
                task.submissions().iter().any(|submission| {
                    submission.run_id.as_str() == message.run && submission.revision == current
                })
            }
            _ => false,
        };
        let failure_reported = matches!(&fact.kind, FactKind::Exited(Exit::Failed))
            && self
                .conversation
                .run_failure_reported(&message.task, &message.run)?;
        let silent_user_exit = matches!(&fact.kind, FactKind::Exited(Exit::Interrupted))
            && self.state()?.silent_run_exits.contains(&message.run);
        if silent_user_exit {
            return Ok(Some(format!(
                "task={} run={} revision={} executor={}: user ended this Run silently without waking the coordinator",
                message.task, message.run, fact.revision, message.executor
            )));
        }
        let Some(note) = progress_feedback(message, submitted_current, failure_reported) else {
            return Ok(None);
        };
        Ok(Some(format!(
            "task={} run={} revision={} executor={}: {note}",
            message.task, message.run, fact.revision, message.executor
        )))
    }

    /// A coordinator input as its native turn receives it: a recorded fact of
    /// the message's own Run and executor becomes a [`return_card`];
    /// everything else, including text that does not parse as such a fact,
    /// stays full, so unknown material is never hidden. The stored message
    /// and its outbox record keep the full fact, so for executor feedback the
    /// outbox delivery state means the card was delivered, not the full
    /// report; the card says what it cut and where the rest is read.
    pub(crate) fn coordinator_input(&self, message: &ChatMessage) -> Result<ChatMessage, E> {
        if message.source_outbox.is_none()
            || message.author != MessageAuthor::Lab
            || message.kind != MessageKind::Status
        {
            return Ok(message.clone());
        }
        let (Some(task), Some(run), Some(executor)) =
            (&message.task_id, &message.run_id, &message.instance_id)
        else {
            return Ok(message.clone());
        };
        let Ok(Command::RecordFact(fact)) = serde_json::from_str::<Command>(&message.text) else {
            return Ok(message.clone());
        };
        if fact.run_id != *run || fact.instance_id != *executor {
            return Ok(message.clone());
        }
        let review_candidate = match &fact.kind {
            FactKind::Submitted(submission) => Some(
                self.application
                    .task(&TaskId::new(task).map_err(|_| E::CorruptStore)?)
                    .map_err(app_error)?
                    .task
                    .current_review_candidate()
                    .is_some_and(|candidate| candidate.id.as_str() == submission.id),
            ),
            _ => None,
        };
        Ok(ChatMessage {
            text: return_card(&message.id, task, run, executor, &fact, review_candidate),
            ..message.clone()
        })
    }

    /// One coordinator batch, in queue order: no turn unless some input needs
    /// the coordinator; then pending progress records come along with it.
    /// The batch ends at the bound of inputs that need handling. A full
    /// window of progress alone cannot show newer input behind it, so it is
    /// delivered in bounded batches instead of blocking that input.
    pub(crate) fn wake_batch(&self, candidates: Vec<ChatMessage>) -> Result<Vec<ChatMessage>, E> {
        let full = candidates.len() >= PENDING_WINDOW;
        let (mut actionable, mut progress) = (0, 0);
        let mut batch = vec![];
        for message in candidates {
            if actionable == ACTIONABLE_BATCH {
                break;
            }
            if self.progress_note(&message)?.is_none() {
                actionable += 1;
                batch.push(message);
            } else if progress < PROGRESS_BATCH {
                progress += 1;
                batch.push(message);
            }
        }
        Ok(if actionable == 0 && !full {
            vec![]
        } else {
            batch
        })
    }

    /// Whether `instance` still has input that is queued, being written,
    /// being processed or of unknown delivery. A final delivery (processed,
    /// or a delivery that failed and ended with its turn) is history, and
    /// queued progress-only feedback does not await the coordinator.
    pub(crate) fn coordinator_inputs_open(&self, instance: &str) -> Result<bool, E> {
        if !self.state()?.input_redeliveries.is_empty() {
            return Ok(true);
        }
        let open = self.conversation.open_inputs(instance)?;
        if open.len() >= crate::store::OPEN_INPUT_SCAN {
            return Ok(true);
        }
        for message in &open {
            if message.delivery != MessageDelivery::Queued || self.progress_note(message)?.is_none()
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn is_direct_user_message(message: &ChatMessage) -> bool {
        message.author == MessageAuthor::User
            && message.kind == MessageKind::Text
            && message.task_id.is_none()
            && message.run_id.is_none()
            && message.source_outbox.is_none()
    }

    /// True when the conversation is in `Confirm` wakeup mode and the queued
    /// coordinator batch consists only of automatic feedback/system inputs
    /// beyond the user's last explicit wakeup approval. Direct user messages
    /// always pass through without an extra confirmation gate.
    pub(crate) fn needs_coordinator_wakeup_confirmation(
        &self,
        messages: &[ChatMessage],
    ) -> Result<bool, E> {
        let state = self.state()?;
        if state.coordinator_wakeup_mode != CoordinatorWakeupMode::Confirm {
            return Ok(false);
        }
        if messages.iter().any(Self::is_direct_user_message) {
            return Ok(false);
        }
        let mut max_actionable = 0u64;
        for message in messages {
            if self.progress_note(message)?.is_none() {
                max_actionable = max_actionable.max(message.sequence);
            }
        }
        Ok(max_actionable > state.coordinator_wakeup_approved_through)
    }

    /// Snapshot projection of automatic returns currently waiting for user
    /// confirmation before waking the coordinator.
    pub fn pending_coordinator_wakeup(&self) -> Result<Option<PendingCoordinatorWakeup>, E> {
        let state = self.state()?;
        if state.coordinator_wakeup_mode != CoordinatorWakeupMode::Confirm
            || state.control != LabControl::Active
        {
            return Ok(None);
        }
        let Some(coordinator) = state.coordinator else {
            return Ok(None);
        };
        let (_, messages) =
            self.coordinator_batch(&coordinator.instance_id, state.mode, None)?;
        if messages.is_empty() || !self.needs_coordinator_wakeup_confirmation(&messages)? {
            return Ok(None);
        }
        let mut items = Vec::new();
        let mut max_sequence = 0u64;
        for message in &messages {
            if self.progress_note(message)?.is_some()
                || message.sequence <= state.coordinator_wakeup_approved_through
            {
                continue;
            }
            max_sequence = max_sequence.max(message.sequence);
            items.push(pending_wakeup_item(message));
        }
        if items.is_empty() {
            return Ok(None);
        }
        Ok(Some(PendingCoordinatorWakeup {
            max_sequence,
            count: items.len(),
            items,
        }))
    }

    /// Switches how automatic executor/system returns wake the coordinator.
    pub fn set_coordinator_wakeup_mode(
        &mut self,
        command: &str,
        mode: CoordinatorWakeupMode,
    ) -> Result<(), E> {
        valid_id(command)?;
        self.conversation.decide(
            command,
            None,
            &("coordinator_wakeup_mode", mode),
            |state| {
                state.coordinator_wakeup_mode = mode;
                Ok(())
            },
        )?;
        Ok(())
    }

    /// Explicitly allows automatic coordinator wakeup for queued inputs up to
    /// `up_to_sequence` while in `Confirm` mode.
    pub fn approve_coordinator_wakeup(
        &mut self,
        command: &str,
        up_to_sequence: u64,
    ) -> Result<(), E> {
        valid_id(command)?;
        self.conversation.decide(
            command,
            None,
            &("approve_coordinator_wakeup", up_to_sequence),
            |state| {
                state.coordinator_wakeup_approved_through =
                    state.coordinator_wakeup_approved_through.max(up_to_sequence);
                Ok(())
            },
        )?;
        Ok(())
    }

    /// Defers queued automatic returns up to `up_to_sequence` without sending
    /// a coordinator request now. Records remain in history and ride along as
    /// compact progress notes on the next direct coordinator turn.
    pub fn dismiss_coordinator_wakeup(
        &mut self,
        command: &str,
        up_to_sequence: u64,
    ) -> Result<(), E> {
        valid_id(command)?;
        let state = self.state()?;
        let ids: Vec<String> = if let Some(coordinator) = state.coordinator {
            let (_, messages) =
                self.coordinator_batch(&coordinator.instance_id, state.mode, None)?;
            messages
                .into_iter()
                .filter(|message| {
                    !Self::is_direct_user_message(message) && message.sequence <= up_to_sequence
                })
                .filter_map(|message| match self.progress_note(&message) {
                    Ok(None) => Some(Ok(message.id)),
                    Ok(Some(_)) => None,
                    Err(error) => Some(Err(error)),
                })
                .collect::<Result<Vec<_>, _>>()?
        } else {
            Vec::new()
        };
        self.conversation.decide(
            command,
            None,
            &("dismiss_coordinator_wakeup", up_to_sequence),
            |state| {
                for id in ids {
                    state.dismissed_wakeup_messages.insert(id);
                }
                Ok(())
            },
        )?;
        Ok(())
    }
}

fn compact_wakeup_line(text: &str, max_chars: usize) -> String {
    let first = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let total = first.chars().count();
    if total <= max_chars {
        first.to_owned()
    } else {
        let mut out: String = first.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

fn pending_wakeup_item(message: &ChatMessage) -> PendingCoordinatorWakeupItem {
    let (kind, summary) = if message.source_outbox.is_some()
        && let Ok(Command::RecordFact(fact)) = serde_json::from_str::<Command>(&message.text)
    {
        match &fact.kind {
            FactKind::Submitted(submission) => {
                let kind = if submission.outcome == ReportedOutcome::Blocked {
                    "blocked"
                } else {
                    "submitted"
                };
                let text = compact_wakeup_line(&submission.summary, 110);
                let summary = if text.is_empty() {
                    format!("已提交任务结果（修订 {}）", fact.revision)
                } else {
                    text
                };
                (kind.to_owned(), summary)
            }
            FactKind::Exited(Exit::Failed) => (
                "failed".to_owned(),
                format!("执行异常退出（修订 {}）", fact.revision),
            ),
            FactKind::Exited(Exit::Interrupted) => (
                "interrupted".to_owned(),
                format!("运行已中断（修订 {}）", fact.revision),
            ),
            FactKind::Exited(Exit::Succeeded) => (
                "exited".to_owned(),
                format!("运行已退出（未正式提交，修订 {}）", fact.revision),
            ),
            FactKind::Observation { category, detail } => {
                let text = compact_wakeup_line(detail, 110);
                let summary = if text.is_empty() {
                    format!("状态更新：{category}")
                } else {
                    text
                };
                ("observation".to_owned(), summary)
            }
            FactKind::Delivery | FactKind::Started | FactKind::Adoption { .. } => {
                ("notice".to_owned(), "进度更新".to_owned())
            }
        }
    } else if message.kind == MessageKind::Question {
        let text = compact_wakeup_line(&message.text, 110);
        (
            "question".to_owned(),
            if text.is_empty() {
                "执行者提出新问题".to_owned()
            } else {
                text
            },
        )
    } else {
        let text = compact_wakeup_line(&message.text, 110);
        (
            "notice".to_owned(),
            if text.is_empty() {
                "新的协作回流等待主控处理".to_owned()
            } else {
                text
            },
        )
    };
    PendingCoordinatorWakeupItem {
        message_id: message.id.clone(),
        sequence: message.sequence,
        instance_id: message.instance_id.clone(),
        task_id: message.task_id.clone(),
        run_id: message.run_id.clone(),
        kind,
        summary,
    }
}

/// The fixed-shape card a coordinator's native turn receives for one
/// actionable feedback record, in place of the serialized fact: ids, a closed
/// kind, list counts, the start of the summary (and of what a blocked report
/// waits for) with its total length, and where `lab_task_status` reads the
/// rest. Lab keeps the full fact; the card is not a review.
pub(crate) fn return_card(
    message_id: &str,
    task: &str,
    run: &str,
    executor: &str,
    fact: &Fact,
    review_candidate: Option<bool>,
) -> String {
    let ids = format!(
        "message_id={message_id} task={task} run={run} revision={} executor={executor}",
        fact.revision
    );
    let mut lines = vec!["Lab return card:".to_string()];
    let mut read = serde_json::json!({ "task_id": task });
    match &fact.kind {
        FactKind::Submitted(submission) => {
            let kind = match submission.outcome {
                ReportedOutcome::Completed => "submitted",
                outcome => outcome.as_str(),
            };
            let mut head = format!("kind={kind} {ids} submission={}", submission.id);
            if let Some(current) = review_candidate {
                head.push_str(if current {
                    " review_candidate=yes"
                } else {
                    " review_candidate=no"
                });
            }
            lines.push(head);
            lines.push(card_section("summary", &submission.summary));
            lines.push(format!(
                "artifacts={} checks={} remaining_work={}",
                submission.artifacts.len(),
                submission.checks.len(),
                submission.remaining_work.len()
            ));
            if submission.outcome == ReportedOutcome::Blocked {
                let waiting = submission
                    .remaining_work
                    .iter()
                    .map(|item| format!("- {item}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                lines.push(card_section("waiting_for", &waiting));
            }
            if review_candidate == Some(false) {
                lines.push("note: this submission is not the current review candidate; lab_review accepts only the current one.".into());
            }
            read["view"] = "review".into();
            read["submission_id"] = submission.id.clone().into();
        }
        FactKind::Observation { category, detail } => {
            lines.push(format!("kind=observation category={category} {ids}"));
            lines.push(card_section("detail", detail));
            read["view"] = "feedback".into();
            read["message_id"] = message_id.into();
        }
        FactKind::Exited(exit) => {
            let kind = match exit {
                Exit::Failed => "failed_exit",
                Exit::Interrupted => "interrupted",
                Exit::Succeeded => "exited_without_submission",
            };
            lines.push(format!("kind={kind} {ids}"));
        }
        // Classified as progress notes by `progress_record`; kept for exhaustiveness.
        FactKind::Delivery | FactKind::Started | FactKind::Adoption { .. } => {
            lines.push(format!("kind=progress {ids}"));
        }
    }
    lines.push(format!("read: lab_task_status {read}"));
    lines.join("\n")
}

/// `<label> (<shown> of <total> chars shown[, cut]):` followed by the first
/// [`RETURN_CARD_CHARS`] characters of `text`; a cut text ends with `…`.
fn card_section(label: &str, text: &str) -> String {
    let total = text.chars().count();
    let cut = total > RETURN_CARD_CHARS;
    let mut shown: String = text.chars().take(RETURN_CARD_CHARS).collect();
    if cut {
        shown.push('…');
    }
    format!(
        "{label} ({} of {total} chars shown{}):\n{shown}",
        total.min(RETURN_CARD_CHARS),
        if cut { ", cut" } else { "" }
    )
}
