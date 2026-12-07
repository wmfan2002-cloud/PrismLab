//! Bounded, tool-free management reports. Only a successful, associated native
//! final result can populate this journal; streamed text is never interpreted.

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

use prismlab_application::{
    Assessment, Command, CommandRequest, FactKind, Recipient, Review, ReviewPolicy, ReviewResult,
    Source, Verdict,
};
use prismlab_domain::{TaskControl, TaskId, TaskStatus};
use prismlab_host::ChannelTurnOutcome;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    ChatMessage, ChatTurn, CollaborationError as E, LabControl, MessageAuthor, MessageDelivery,
    MessageKind, ProjectController, Question, TurnState, engine::app_error, fresh_id, valid_text,
};

const PROTOCOL: &str = "prismlab.summary.v1";
/// Largest complete native final result accepted as one management report.
const RESULT_LIMIT: usize = 256 * 1024;
/// Previously delivered material re-included in one summary input. Targets
/// whose source cannot be included are left out instead of being trusted.
const MATERIAL_MESSAGES: usize = 32;
const MATERIAL_BYTES: usize = 64 * 1024;
const TURN_ENDED: &str = "原生轮次已结束，但没有可用的最终管理回报；问题和提交仍待处理。";
const TURN_UNFINISHED: &str =
    "原生轮次未正常结束，无法取得最终管理回报；问题和提交仍待处理，旧输入不会重发。";
/// The original App review request plus one retry (`{decision}-r1`).
const REVIEW_ATTEMPTS: usize = 2;
const REVIEW_CHANGED: &str = "登记时任务状态再次变化，旧验收判断未应用。";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SummaryReportStatus {
    AwaitingResult,
    Pending,
    Applied,
    Partial,
    Invalid,
    Failed,
    Incomplete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SummaryDecisionState {
    Pending,
    Applied,
    Superseded,
    Stale,
    Rejected,
    Unanswered,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SummaryReport {
    pub turn_id: String,
    pub status: SummaryReportStatus,
    sequence: u64,
    coordinator_id: String,
    summary: String,
    detail: Option<String>,
    context: SummaryContext,
    /// A native final frame of this exact turn was observed. The raw result is
    /// journaled once with that decision and is never projected or replayed.
    #[serde(default)]
    result_observed: bool,
    native_success: bool,
    decisions: Vec<SummaryDecision>,
}

impl std::fmt::Debug for SummaryReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SummaryReport(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SummaryContext {
    id: String,
    session_id: String,
    attempt_id: String,
    input_ids: Vec<String>,
    questions: BTreeMap<String, Question>,
    reviews: BTreeMap<String, ReviewTarget>,
    evidence: BTreeMap<String, EvidenceBinding>,
    /// Previously delivered facts re-included in this input. Only these and the
    /// batch can be cited; an ID seen in another attempt is not evidence.
    #[serde(default)]
    material_ids: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ReviewTarget {
    task_id: String,
    expected_version: u64,
    revision: u32,
    submission_id: String,
    run_id: String,
    goal: String,
    work_scope: String,
    deliverables: Vec<String>,
    acceptance_criteria: Vec<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct EvidenceBinding {
    task_id: String,
    run_id: String,
    revision: u32,
    source: Source,
    submission_id: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SummaryDecision {
    id: String,
    question_id: Option<String>,
    task_id: Option<String>,
    submission_id: Option<String>,
    revision: Option<u32>,
    outcome: Option<Outcome>,
    state: SummaryDecisionState,
    detail: String,
    action: Option<DecisionAction>,
    /// Exact App requests journaled before each execution. Recovery rebuilds
    /// only these; the admission-time Task version stays in the frozen target.
    #[serde(default)]
    attempts: Vec<ReviewAttempt>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ReviewAttempt {
    command_id: String,
    expected_version: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
enum DecisionAction {
    Answer(String),
    Review(Review),
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    protocol: String,
    turn_id: String,
    context_id: String,
    summary: String,
    answers: Vec<AnswerInput>,
    reviews: Vec<ReviewInput>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AnswerInput {
    question_id: String,
    answer: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewInput {
    task_id: String,
    submission_id: String,
    revision: u32,
    outcome: Outcome,
    rationale: String,
    assessments: Vec<AssessmentInput>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Accepted,
    NeedsEvidence,
    Rework,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AssessmentInput {
    criterion_index: usize,
    verdict: AssessmentVerdict,
    evidence: Vec<EvidenceInput>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum AssessmentVerdict {
    Satisfied,
    NotSatisfied,
    Uncertain,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EvidenceInput {
    message_id: String,
    detail: String,
}

/// Whether a frozen review still applies to the Task as it is now.
enum ReviewCheck {
    Wait,
    Settled(SummaryDecisionState, String),
    Ready(u64),
}

/// Preconditions for a decision that has no committed effect yet.
enum Gate {
    Wait,
    Stale(&'static str),
    Open,
}

impl SummaryReport {
    pub fn projection(&self) -> Value {
        json!({
            "turn_id":self.turn_id,"sequence":self.sequence.to_string(),
            "coordinator_id":self.coordinator_id,"status":self.status,
            "summary":self.summary,"detail":self.detail,
            "decisions":self.decisions.iter().map(|d|json!({
                "id":d.id,"kind":if d.question_id.is_some(){"answer"}else{"review"},
                "question_id":d.question_id,"task_id":d.task_id,
                "submission_id":d.submission_id,"revision":d.revision,
                "outcome":d.outcome,"state":d.state,"detail":d.detail,
            })).collect::<Vec<_>>()
        })
    }

    pub(crate) fn pending(&self) -> bool {
        self.status == SummaryReportStatus::Pending
    }

    pub(crate) fn final_observed(&self) -> bool {
        self.status != SummaryReportStatus::AwaitingResult
    }

    /// Only an observed native final frame settles the original input on
    /// reopen; a missing result keeps the ordinary reconciliation path.
    pub(crate) fn recovered_turn_state(&self) -> Option<TurnState> {
        self.result_observed.then_some(if self.native_success {
            TurnState::Completed
        } else {
            TurnState::Failed
        })
    }

    fn prompt(&self, material: &[ChatMessage]) -> String {
        let context = json!({
            "protocol":PROTOCOL,"turn_id":self.turn_id,"context_id":self.context.id,
            "questions":self.context.questions.values().map(|q|json!({
                "question_id":q.id,"task_id":q.task_id,"run_id":q.run_id,"revision":q.revision,
                "from_instance":q.instance_id,"question":q.question,"dependent_work":q.dependent_work,
            })).collect::<Vec<_>>(),
            "reviews":self.context.reviews.values().map(|r|json!({
                "task_id":r.task_id,"submission_id":r.submission_id,"revision":r.revision,
                "run_id":r.run_id,"goal":r.goal,"work_scope":r.work_scope,"deliverables":r.deliverables,
                "acceptance_criteria":r.acceptance_criteria.iter().enumerate()
                    .map(|(index,criterion)|json!({"criterion_index":index,"criterion":criterion}))
                    .collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "evidence":self.context.evidence.iter().map(|(id,e)|json!({
                "message_id":id,"task_id":e.task_id,"run_id":e.run_id,"revision":e.revision,"source":e.source,
            })).collect::<Vec<_>>(),
            "previously_delivered_material":material.iter().map(|m|json!({
                "message_id":m.id,"author":m.author,"sender_instance":m.instance_id,
                "task_id":m.task_id,"run_id":m.run_id,"kind":m.kind,"content":m.text,
            })).collect::<Vec<_>>(),
        });
        format!("\nSummary decision context (fixed Lab scope): {context}\n")
    }

    /// No eligible target is a settled summary, not a failed decision: nothing
    /// was left unapplied, and no Task or question changed.
    fn finish_status(&mut self) {
        if matches!(
            self.status,
            SummaryReportStatus::Invalid | SummaryReportStatus::Failed
        ) {
            return;
        }
        self.status = if self
            .decisions
            .iter()
            .any(|d| d.state == SummaryDecisionState::Pending)
        {
            SummaryReportStatus::Pending
        } else if self
            .decisions
            .iter()
            .all(|d| d.state == SummaryDecisionState::Applied)
        {
            SummaryReportStatus::Applied
        } else if self
            .decisions
            .iter()
            .any(|d| d.state == SummaryDecisionState::Applied)
        {
            SummaryReportStatus::Partial
        } else {
            SummaryReportStatus::Incomplete
        };
    }

    fn validate(&self, text: &str) -> Result<(String, Vec<SummaryDecision>), E> {
        if text.len() > RESULT_LIMIT {
            return Err(E::InvalidInput);
        }
        let candidate = unwrap_json_fence(text);
        let input: Envelope = serde_json::from_str(candidate).map_err(|_| E::InvalidInput)?;
        if input.protocol != PROTOCOL
            || input.turn_id != self.turn_id
            || input.context_id != self.context.id
        {
            return Err(E::InvalidInput);
        }
        valid_text(&input.summary)?;
        let mut decisions = Vec::new();
        let mut answers = BTreeMap::new();
        for answer in input.answers {
            valid_text(&answer.answer)?;
            if !self.context.questions.contains_key(&answer.question_id)
                || answers.insert(answer.question_id, answer.answer).is_some()
            {
                return Err(E::InvalidInput);
            }
        }
        for (index, (id, q)) in self.context.questions.iter().enumerate() {
            let action = answers.remove(id).map(DecisionAction::Answer);
            decisions.push(SummaryDecision {
                id: format!("{}-answer-{index}", self.turn_id),
                question_id: Some(id.clone()),
                task_id: q.task_id.clone(),
                submission_id: None,
                revision: q.revision,
                outcome: None,
                state: if action.is_some() {
                    SummaryDecisionState::Pending
                } else {
                    SummaryDecisionState::Unanswered
                },
                detail: if action.is_some() {
                    "答复已保存，等待登记。"
                } else {
                    "本轮未回答此问题，仍待答复。"
                }
                .into(),
                action,
                attempts: vec![],
            });
        }
        let mut reviews = BTreeMap::new();
        for review in input.reviews {
            if !self.context.reviews.contains_key(&review.task_id)
                || reviews.insert(review.task_id.clone(), review).is_some()
            {
                return Err(E::InvalidInput);
            }
        }
        for (index, (task, target)) in self.context.reviews.iter().enumerate() {
            let id = format!("{}-review-{index}", self.turn_id);
            let input = reviews.remove(task);
            let outcome = input.as_ref().map(|r| r.outcome);
            let action = input
                .map(|r| self.review_action(&id, target, r))
                .transpose()?;
            decisions.push(SummaryDecision {
                id,
                question_id: None,
                task_id: Some(task.clone()),
                submission_id: Some(target.submission_id.clone()),
                revision: Some(target.revision),
                outcome,
                state: if action.is_some() {
                    SummaryDecisionState::Pending
                } else {
                    SummaryDecisionState::Unanswered
                },
                detail: if action.is_some() {
                    "验收判断已保存，等待登记。"
                } else {
                    "本轮未对当前提交作出验收判断。"
                }
                .into(),
                action,
                attempts: vec![],
            });
        }
        Ok((input.summary, decisions))
    }

    fn review_action(
        &self,
        id: &str,
        target: &ReviewTarget,
        input: ReviewInput,
    ) -> Result<DecisionAction, E> {
        if input.submission_id != target.submission_id || input.revision != target.revision {
            return Err(E::InvalidInput);
        }
        valid_text(&input.rationale)?;
        let mut seen = BTreeSet::new();
        let assessments = input
            .assessments
            .into_iter()
            .map(|a| {
                if a.criterion_index >= target.acceptance_criteria.len()
                    || !seen.insert(a.criterion_index)
                {
                    return Err(E::InvalidInput);
                }
                let evidence = a
                    .evidence
                    .into_iter()
                    .map(|e| {
                        valid_text(&e.detail)?;
                        let binding = self
                            .context
                            .evidence
                            .get(&e.message_id)
                            .ok_or(E::InvalidInput)?;
                        if binding.task_id != target.task_id
                            || binding.run_id != target.run_id
                            || binding.revision != target.revision
                        {
                            return Err(E::InvalidInput);
                        }
                        // The source is Lab's frozen binding; the model only
                        // contributes the cited message and its explanation.
                        Ok((binding.source, format!("[{}] {}", e.message_id, e.detail)))
                    })
                    .collect::<Result<Vec<_>, E>>()?;
                Ok(Assessment {
                    criterion_index: a.criterion_index,
                    verdict: match a.verdict {
                        AssessmentVerdict::Satisfied => Verdict::Satisfied,
                        AssessmentVerdict::NotSatisfied => Verdict::NotSatisfied,
                        AssessmentVerdict::Uncertain => Verdict::Uncertain,
                    },
                    evidence,
                })
            })
            .collect::<Result<Vec<_>, E>>()?;
        Ok(DecisionAction::Review(Review {
            id: id.into(),
            submission_id: input.submission_id,
            revision: input.revision,
            outcome: match input.outcome {
                Outcome::Accepted => ReviewResult::Accepted,
                Outcome::NeedsEvidence => ReviewResult::NeedsEvidence,
                Outcome::Rework => ReviewResult::Rework,
            },
            rationale: input.rationale,
            assessments,
        }))
    }
}

impl ProjectController {
    pub fn summary_reports(&self) -> Result<Vec<Value>, E> {
        let mut reports = self
            .state()?
            .summary_reports
            .into_values()
            .collect::<Vec<_>>();
        reports.sort_by_key(|r| (r.sequence, r.turn_id.clone()));
        Ok(reports.iter().map(SummaryReport::projection).collect())
    }

    /// Freezes the eligible targets and renders their fixed decision scope
    /// before admission, so nothing can fail after the turn is committed.
    pub(crate) fn prepare_summary(
        &self,
        turn: &ChatTurn,
        messages: &[ChatMessage],
    ) -> Result<(SummaryReport, String), E> {
        let instance = turn.instance_id.as_str();
        let batch = messages
            .iter()
            .map(|m| m.id.clone())
            .collect::<BTreeSet<_>>();
        let tasks = messages
            .iter()
            .filter_map(|m| m.task_id.clone())
            .collect::<BTreeSet<_>>();
        let delivered = |m: &ChatMessage| {
            m.recipient.as_deref() == Some(instance)
                && m.target_run.is_none()
                && matches!(
                    m.delivery,
                    MessageDelivery::Accepted
                        | MessageDelivery::Processed
                        | MessageDelivery::Failed
                )
        };
        let mut previous = BTreeMap::new();
        let mut required = BTreeSet::new();
        let mut questions = BTreeMap::new();
        for (id, q) in self.state()?.questions {
            if q.answer.is_some() || q.closed_reason.is_some() {
                continue;
            }
            let message = match messages.iter().find(|m| m.id == id) {
                Some(message) => message.clone(),
                None => match self.conversation.message(&id) {
                    Ok(message) if delivered(&message) => message,
                    Ok(_) | Err(E::NotFound) => continue,
                    Err(error) => return Err(error),
                },
            };
            if message.kind != MessageKind::Question
                || message.recipient.as_deref() != Some(instance)
            {
                continue;
            }
            if let Some(task) = &q.task_id {
                let view = self
                    .application
                    .task(&TaskId::new(task).map_err(|_| E::CorruptStore)?)
                    .map_err(app_error)?;
                if view.task.control() != TaskControl::Active
                    || q.revision
                        .is_some_and(|r| r != view.task.current_revision().number.get())
                {
                    continue;
                }
            }
            if !batch.contains(&id) {
                required.insert(id.clone());
                previous.insert(id.clone(), message);
            }
            questions.insert(id, q);
        }
        for task in &tasks {
            let mut after = None;
            loop {
                let page = self.conversation.messages(after, Some(task), 256)?;
                after = page.next_after;
                for message in page.items {
                    if message.source_outbox.is_some()
                        && delivered(&message)
                        && !batch.contains(&message.id)
                    {
                        previous.insert(message.id.clone(), message);
                    }
                }
                if after.is_none() {
                    break;
                }
            }
        }
        let mut evidence = BTreeMap::new();
        for message in messages.iter().chain(previous.values()) {
            if let Some(binding) = self.evidence_binding(instance, message)? {
                evidence.insert(message.id.clone(), binding);
            }
        }
        let mut reviews = BTreeMap::new();
        for task in &tasks {
            let task_id = TaskId::new(task).map_err(|_| E::CorruptStore)?;
            let view = self.application.task(&task_id).map_err(app_error)?;
            if view.task.control() != TaskControl::Active
                || view.task.status() != TaskStatus::AwaitingReview
                || view.task.coordinator().map(|i| i.as_str()) != Some(instance)
                || self
                    .application
                    .task_customization(&task_id)
                    .map_err(app_error)?
                    .is_some_and(|c| c.review_policy == ReviewPolicy::UserRequired)
            {
                continue;
            }
            let Some(submission) = view.task.current_review_candidate() else {
                continue;
            };
            let sources = evidence
                .iter()
                .filter(|(_, e)| {
                    e.task_id == *task && e.submission_id.as_deref() == Some(submission.id.as_str())
                })
                .map(|(id, _)| id.clone())
                .collect::<Vec<_>>();
            if sources.is_empty() {
                continue;
            }
            if !sources.iter().any(|id| batch.contains(id)) {
                required.extend(sources);
            }
            let requirements = &view.task.current_revision().requirements;
            reviews.insert(
                task.clone(),
                ReviewTarget {
                    task_id: task.clone(),
                    expected_version: view.version,
                    revision: submission.revision.get(),
                    submission_id: submission.id.as_str().into(),
                    run_id: submission.run_id.as_str().into(),
                    goal: requirements.goal().into(),
                    work_scope: requirements.work_scope().into(),
                    deliverables: requirements.deliverables().to_vec(),
                    acceptance_criteria: requirements.acceptance_criteria().to_vec(),
                },
            );
        }
        // Bound re-included material: target sources first, then most recent.
        let mut ordered = previous.values().collect::<Vec<_>>();
        ordered.sort_by_key(|m| (!required.contains(&m.id), Reverse(m.sequence)));
        let (mut included, mut bytes) = (BTreeSet::new(), 0usize);
        for message in ordered {
            if included.len() == MATERIAL_MESSAGES {
                break;
            }
            if bytes + message.text.len() > MATERIAL_BYTES {
                continue;
            }
            bytes += message.text.len();
            included.insert(message.id.clone());
        }
        let visible = |id: &String| batch.contains(id) || included.contains(id);
        evidence.retain(|id, _| visible(id));
        questions.retain(|id, _| visible(id));
        reviews.retain(|task, target| {
            evidence.values().any(|e| {
                e.task_id == *task && e.submission_id.as_deref() == Some(&target.submission_id)
            })
        });
        let mut material = previous
            .into_values()
            .filter(|m| included.contains(&m.id))
            .collect::<Vec<_>>();
        material.sort_by_key(|m| m.sequence);
        let report = SummaryReport {
            turn_id: turn.id.clone(),
            status: SummaryReportStatus::AwaitingResult,
            sequence: messages.first().ok_or(E::InvalidInput)?.sequence,
            coordinator_id: turn.instance_id.clone(),
            summary: String::new(),
            detail: None,
            context: SummaryContext {
                id: fresh_id("summary-context-")?,
                session_id: turn.session_id.clone(),
                attempt_id: turn.attempt_id.clone(),
                input_ids: turn.messages.clone(),
                questions,
                reviews,
                evidence,
                material_ids: material.iter().map(|m| m.id.clone()).collect(),
            },
            result_observed: false,
            native_success: false,
            decisions: vec![],
        };
        let prompt = report.prompt(&material);
        Ok((report, prompt))
    }

    /// Lab, not the model, determines an evidence source from delivered facts.
    fn evidence_binding(
        &self,
        instance: &str,
        message: &ChatMessage,
    ) -> Result<Option<EvidenceBinding>, E> {
        let Some(id) = message.source_outbox else {
            return Ok(None);
        };
        let record = self.application.outbox(id).map_err(app_error)?;
        if record.message.kind != prismlab_application::MessageKind::Feedback {
            return Ok(None);
        }
        if record.message.recipient != Recipient::Instance(instance.into())
            || message.task_id.as_deref() != Some(&record.message.task)
            || message.run_id.as_deref() != Some(&record.message.run)
        {
            return Err(E::CorruptStore);
        }
        let Command::RecordFact(fact) = &record.message.command else {
            return Ok(None);
        };
        let (source, submission_id) = match &fact.kind {
            FactKind::Submitted(submission) => {
                (Source::ExecutorReport, Some(submission.id.clone()))
            }
            FactKind::Adoption { .. } => (Source::ExecutorReport, None),
            _ => (Source::LabObservation, None),
        };
        Ok(Some(EvidenceBinding {
            task_id: record.message.task,
            run_id: fact.run_id.clone(),
            revision: fact.revision,
            source,
            submission_id,
        }))
    }

    pub(crate) fn receive_summary_result(
        &mut self,
        session: &str,
        turn_id: &str,
        outcome: ChannelTurnOutcome,
        result: Option<String>,
    ) -> Result<(), E> {
        // A late or unmatched native frame is never a management result. It is
        // ignored without failing the Project's other event processing.
        let turn = match self.conversation.turn(turn_id) {
            Ok(turn) => turn,
            Err(E::NotFound) => return Ok(()),
            Err(error) => return Err(error),
        };
        if !turn.summary_only {
            return Ok(());
        }
        let Some(mut report) = self.state()?.summary_reports.remove(turn_id) else {
            return Ok(());
        };
        if report.final_observed() {
            return Ok(());
        }
        let Some(active) = self.channels.get(session) else {
            return Ok(());
        };
        if active.turn.as_deref() != Some(turn_id)
            || active.context.attempt_id != report.context.attempt_id
            || report.context.session_id != session
            || turn.session_id != session
        {
            return Ok(());
        }
        let delivered = report.context.input_ids.iter().all(|id| {
            self.conversation.message(id).is_ok_and(|m| {
                m.turn_id.as_deref() == Some(turn_id)
                    && matches!(
                        m.delivery,
                        MessageDelivery::Accepted | MessageDelivery::Processed
                    )
            })
        });
        report.result_observed = true;
        report.native_success = outcome == ChannelTurnOutcome::Completed;
        let length = result.as_ref().map(String::len);
        let oversized = length.is_some_and(|len| len > RESULT_LIMIT);
        match result.as_deref() {
            Some(text) if report.native_success && delivered => match report.validate(text) {
                Ok((summary, decisions)) => {
                    report.summary = summary;
                    report.decisions = decisions;
                    report.finish_status();
                }
                Err(_) => {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() && valid_text(trimmed).is_ok() {
                        report.summary = trimmed.to_owned();
                    }
                    report.status = SummaryReportStatus::Invalid;
                    report.detail =
                        Some("主控返回了自然语言汇总（未附带结构化验收决定）；已保留原文，请在任务卡片或主对话中继续处理。".into());
                }
            },
            Some(_) if report.native_success => {
                report.status = SummaryReportStatus::Invalid;
                report.detail = Some("本轮输入的实际送达尚未确认，未登记任何决定。".into());
            }
            _ => {
                report.status = SummaryReportStatus::Failed;
                report.detail = Some("原生汇总未返回成功的最终回报，未登记答复或验收。".into());
            }
        }
        // Journal the complete final result (bounded) and every decision before
        // any App or question mutation. Recovery never sends this input again.
        let journal = (report.native_success, length, result.filter(|_| !oversized));
        self.conversation
            .decide(&format!("{turn_id}-summary-result"), None, &journal, |s| {
                s.summary_reports.insert(turn_id.into(), report.clone());
                Ok(())
            })?;
        self.project_summary_message(&report)
    }

    pub(crate) fn finish_summary_without_result(&mut self, turn_id: &str) -> Result<(), E> {
        self.fail_missing_summary(turn_id, TURN_ENDED)
    }

    fn fail_missing_summary(&mut self, turn_id: &str, detail: &str) -> Result<(), E> {
        let Some(mut report) = self.state()?.summary_reports.remove(turn_id) else {
            return Ok(());
        };
        if report.final_observed() {
            return Ok(());
        }
        report.status = SummaryReportStatus::Failed;
        report.detail = Some(detail.into());
        self.conversation
            .decide(&format!("{turn_id}-summary-missing"), None, &detail, |s| {
                s.summary_reports.insert(turn_id.into(), report.clone());
                Ok(())
            })?;
        self.project_summary_message(&report)
    }

    fn project_summary_message(&mut self, report: &SummaryReport) -> Result<(), E> {
        self.conversation.append(ChatMessage {
            id: format!("{}-summary", report.turn_id),
            sequence: 0,
            author: MessageAuthor::Coordinator,
            instance_id: Some(report.coordinator_id.clone()),
            task_id: None,
            run_id: None,
            kind: if report.summary.is_empty() {
                MessageKind::Status
            } else {
                MessageKind::Text
            },
            text: if report.summary.is_empty() {
                report.detail.clone().unwrap_or_default()
            } else {
                report.summary.clone()
            },
            delivery: MessageDelivery::Processed,
            turn_id: Some(report.turn_id.clone()),
            recipient: None,
            source_outbox: None,
            target_run: None,
        })?;
        self.summary_projected.insert(report.turn_id.clone());
        Ok(())
    }

    /// Settles journaled decisions without a model turn. Projection repair runs
    /// once per process; settled reports need no further per-tick work.
    pub(crate) fn recover_summary_decisions(&mut self) -> Result<(), E> {
        for report in self.state()?.summary_reports.into_values() {
            if !report.final_observed() {
                let turn = self.conversation.turn(&report.turn_id)?;
                if !matches!(
                    turn.state,
                    TurnState::Planned
                        | TurnState::Writing
                        | TurnState::Accepted
                        | TurnState::Running
                ) {
                    self.fail_missing_summary(&report.turn_id, TURN_UNFINISHED)?;
                }
                continue;
            }
            if !self.summary_projected.contains(&report.turn_id) {
                self.project_summary_message(&report)?;
            }
            if !report.pending() {
                continue;
            }
            for decision in &report.decisions {
                if decision.state != SummaryDecisionState::Pending {
                    continue;
                }
                let Some((state, detail)) = self.apply_summary_decision(&report, decision)? else {
                    continue;
                };
                self.conversation.decide(
                    &format!("{}-receipt", decision.id),
                    None,
                    &(state, &detail),
                    |s| {
                        let report = s
                            .summary_reports
                            .get_mut(&report.turn_id)
                            .ok_or(E::CorruptStore)?;
                        let saved = report
                            .decisions
                            .iter_mut()
                            .find(|d| d.id == decision.id)
                            .ok_or(E::CorruptStore)?;
                        saved.state = state;
                        saved.detail = detail.clone();
                        report.finish_status();
                        Ok(())
                    },
                )?;
            }
        }
        Ok(())
    }

    fn apply_summary_decision(
        &mut self,
        report: &SummaryReport,
        decision: &SummaryDecision,
    ) -> Result<Option<(SummaryDecisionState, String)>, E> {
        match decision.action.as_ref().ok_or(E::CorruptStore)? {
            DecisionAction::Answer(text) => self.apply_summary_answer(report, decision, text),
            DecisionAction::Review(review) => self.apply_summary_review(report, decision, review),
        }
    }

    fn summary_gate(&self, report: &SummaryReport, decision: &SummaryDecision) -> Result<Gate, E> {
        let state = self.state()?;
        if state.control != LabControl::Active || self.shutdown_requested {
            return Ok(Gate::Wait);
        }
        if state.coordinator.as_ref().map(|c| c.instance_id.as_str())
            != Some(&report.coordinator_id)
        {
            return Ok(Gate::Stale("主控归属已变化，旧回报未应用。"));
        }
        if let Some(task) = &decision.task_id {
            let view = self
                .application
                .task(&TaskId::new(task).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?;
            match view.task.control() {
                TaskControl::Paused => return Ok(Gate::Wait),
                TaskControl::Cancelled => {
                    return Ok(Gate::Stale("任务已取消，回报仅保留记录。"));
                }
                TaskControl::Active => {}
            }
            if decision
                .revision
                .is_some_and(|r| r != view.task.current_revision().number.get())
            {
                return Ok(Gate::Stale("任务要求已修订，旧回报未应用。"));
            }
        }
        Ok(Gate::Open)
    }

    fn apply_summary_answer(
        &mut self,
        report: &SummaryReport,
        decision: &SummaryDecision,
        text: &str,
    ) -> Result<Option<(SummaryDecisionState, String)>, E> {
        let id = decision.question_id.as_ref().ok_or(E::CorruptStore)?;
        let recorded = self
            .state()?
            .questions
            .get(id)
            .is_some_and(|q| q.answers.iter().any(|a| a.command_id == decision.id));
        // A recorded answer command is only replayed to repair its delivery
        // message, including while paused; it never adds a second answer.
        if !recorded {
            match self.summary_gate(report, decision)? {
                Gate::Wait => return Ok(None),
                Gate::Stale(detail) => {
                    return Ok(Some((SummaryDecisionState::Stale, detail.into())));
                }
                Gate::Open => {}
            }
            let original = report.context.questions.get(id).ok_or(E::CorruptStore)?;
            let Some(current) = self.state()?.questions.remove(id) else {
                return Ok(Some((
                    SummaryDecisionState::Stale,
                    "问题已不存在，未登记答复。".into(),
                )));
            };
            if current.closed_reason.is_some()
                || current.task_id != original.task_id
                || current.run_id != original.run_id
                || current.revision != original.revision
                || current.question != original.question
            {
                return Ok(Some((
                    SummaryDecisionState::Stale,
                    "问题或运行归属已变化，旧答复未应用。".into(),
                )));
            }
        }
        self.answer(&decision.id, id, text, Some(&report.coordinator_id))?;
        let effective = self
            .state()?
            .questions
            .get(id)
            .and_then(|q| q.answers.iter().find(|a| a.command_id == decision.id))
            .ok_or(E::CorruptStore)?
            .effective;
        Ok(Some(if effective {
            (SummaryDecisionState::Applied, "答复已生效。".into())
        } else {
            (
                SummaryDecisionState::Superseded,
                "已有先到答复，未覆盖原答案。".into(),
            )
        }))
    }

    fn apply_summary_review(
        &mut self,
        report: &SummaryReport,
        decision: &SummaryDecision,
        review: &Review,
    ) -> Result<Option<(SummaryDecisionState, String)>, E> {
        let task = decision.task_id.as_ref().ok_or(E::CorruptStore)?;
        let target = report.context.reviews.get(task).ok_or(E::CorruptStore)?;
        let credential = self.task_action_credential(Some(&report.coordinator_id))?;
        // Recover an exact committed receipt first, even while paused or after
        // this command itself advanced the Task version.
        for attempt in &decision.attempts {
            let request = review_request(target, attempt, review)?;
            if self
                .application
                .command_result(&credential, &request)
                .map_err(app_error)?
                .is_some()
            {
                return Ok(Some((
                    SummaryDecisionState::Applied,
                    review_detail(decision.outcome).into(),
                )));
            }
        }
        match self.review_check(report, decision, target)? {
            ReviewCheck::Wait => Ok(None),
            ReviewCheck::Settled(state, detail) => Ok(Some((state, detail))),
            ReviewCheck::Ready(version) => {
                self.execute_summary_review(report, decision, review, &credential, version, true)
            }
        }
    }

    /// A review applies while its revision, candidate submission, review
    /// status, Task control, coordinator and gate are unchanged. Unrelated Task
    /// versions (e.g. a later Run fact) do not make it stale.
    fn review_check(
        &self,
        report: &SummaryReport,
        decision: &SummaryDecision,
        target: &ReviewTarget,
    ) -> Result<ReviewCheck, E> {
        let stale = |detail: &str| ReviewCheck::Settled(SummaryDecisionState::Stale, detail.into());
        match self.summary_gate(report, decision)? {
            Gate::Wait => return Ok(ReviewCheck::Wait),
            Gate::Stale(detail) => return Ok(stale(detail)),
            Gate::Open => {}
        }
        let task_id = TaskId::new(&target.task_id).map_err(|_| E::CorruptStore)?;
        let view = self.application.task(&task_id).map_err(app_error)?;
        if view.task.coordinator().map(|c| c.as_str()) != Some(report.coordinator_id.as_str()) {
            return Ok(stale("主控归属已变化，旧回报未应用。"));
        }
        if view.task.current_review_candidate().is_none_or(|s| {
            s.id.as_str() != target.submission_id || s.revision.get() != target.revision
        }) {
            return Ok(stale("候选提交已变化，旧验收判断未应用。"));
        }
        if view.task.status() != TaskStatus::AwaitingReview {
            return Ok(stale("任务验收状态已变化，旧验收判断未应用。"));
        }
        if self
            .application
            .task_customization(&task_id)
            .map_err(app_error)?
            .is_some_and(|c| c.review_policy == ReviewPolicy::UserRequired)
        {
            return Ok(ReviewCheck::Settled(
                SummaryDecisionState::Rejected,
                "此任务需用户验收，未采用主控判断。".into(),
            ));
        }
        Ok(ReviewCheck::Ready(view.version))
    }

    /// Journals the exact request before executing it at the Task's current
    /// version. A concurrent change gets one re-check and one retry, never more:
    /// across passes and restarts at most `REVIEW_ATTEMPTS` requests exist.
    fn execute_summary_review(
        &mut self,
        report: &SummaryReport,
        decision: &SummaryDecision,
        review: &Review,
        credential: &str,
        version: u64,
        retry: bool,
    ) -> Result<Option<(SummaryDecisionState, String)>, E> {
        let task = decision.task_id.as_ref().ok_or(E::CorruptStore)?;
        let target = report.context.reviews.get(task).ok_or(E::CorruptStore)?;
        let Some((index, attempt)) = self.journal_review_attempt(report, decision, version)? else {
            return Ok(Some((SummaryDecisionState::Stale, REVIEW_CHANGED.into())));
        };
        let request = review_request(target, &attempt, review)?;
        match self
            .application
            .execute(credential, request)
            .map_err(app_error)
        {
            Ok(_) => Ok(Some((
                SummaryDecisionState::Applied,
                review_detail(decision.outcome).into(),
            ))),
            // Only the original request may be followed by the single retry.
            Err(E::VersionConflict) if retry && index + 1 < REVIEW_ATTEMPTS => {
                match self.review_check(report, decision, target)? {
                    ReviewCheck::Wait => Ok(None),
                    ReviewCheck::Settled(state, detail) => Ok(Some((state, detail))),
                    ReviewCheck::Ready(current) => self.execute_summary_review(
                        report, decision, review, credential, current, false,
                    ),
                }
            }
            Err(E::VersionConflict) => {
                Ok(Some((SummaryDecisionState::Stale, REVIEW_CHANGED.into())))
            }
            Err(E::HumanReviewRequired) => Ok(Some((
                SummaryDecisionState::Rejected,
                "此任务需用户验收，未采用主控判断。".into(),
            ))),
            Err(E::InvalidInput | E::InvalidTransition | E::Forbidden) => Ok(Some((
                SummaryDecisionState::Rejected,
                "验收依据或当前状态不满足正式验收要求，未应用。".into(),
            ))),
            Err(error) => Err(error),
        }
    }

    /// The first request uses the decision ID, the retry `{id}-r1`; no third
    /// request is ever journaled (`None`). An uncommitted journaled request for
    /// this exact version (a crash before it ran) is reused with its index.
    fn journal_review_attempt(
        &mut self,
        report: &SummaryReport,
        decision: &SummaryDecision,
        version: u64,
    ) -> Result<Option<(usize, ReviewAttempt)>, E> {
        let journaled = self
            .state()?
            .summary_reports
            .remove(&report.turn_id)
            .and_then(|r| r.decisions.into_iter().find(|d| d.id == decision.id))
            .ok_or(E::CorruptStore)?
            .attempts;
        if let Some(found) = journaled.iter().position(|a| a.expected_version == version) {
            return Ok(Some((found, journaled[found].clone())));
        }
        let index = journaled.len();
        if index >= REVIEW_ATTEMPTS {
            return Ok(None);
        }
        let attempt = ReviewAttempt {
            command_id: if index == 0 {
                decision.id.clone()
            } else {
                format!("{}-r{index}", decision.id)
            },
            expected_version: version,
        };
        self.conversation.decide(
            &format!("{}-journal", attempt.command_id),
            None,
            &attempt,
            |s| {
                s.summary_reports
                    .get_mut(&report.turn_id)
                    .and_then(|r| r.decisions.iter_mut().find(|d| d.id == decision.id))
                    .ok_or(E::CorruptStore)?
                    .attempts
                    .push(attempt.clone());
                Ok(())
            },
        )?;
        Ok(Some((index, attempt)))
    }
}

fn review_request(
    target: &ReviewTarget,
    attempt: &ReviewAttempt,
    review: &Review,
) -> Result<CommandRequest, E> {
    Ok(CommandRequest {
        id: attempt.command_id.clone(),
        task_id: TaskId::new(&target.task_id).map_err(|_| E::CorruptStore)?,
        expected_version: Some(attempt.expected_version),
        command: Command::Review(review.clone()),
    })
}

fn unwrap_json_fence(text: &str) -> &str {
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix("```") else {
        return trimmed;
    };
    let Some(newline) = rest.find('\n') else {
        return trimmed;
    };
    let tag = rest[..newline].trim();
    if !tag.is_empty() && !tag.eq_ignore_ascii_case("json") {
        return trimmed;
    }
    let body = &rest[newline + 1..];
    let Some(stripped) = body.strip_suffix("```") else {
        return trimmed;
    };
    stripped.trim()
}

fn review_detail(outcome: Option<Outcome>) -> &'static str {
    match outcome {
        Some(Outcome::Accepted) => "已登记验收通过。",
        Some(Outcome::NeedsEvidence) => "已登记需要补充证据。",
        Some(Outcome::Rework) => "已登记返工，后续执行仍需原控制流程授权。",
        None => "验收判断已登记。",
    }
}

#[cfg(test)]
#[path = "tests/summary.rs"]
mod tests;
