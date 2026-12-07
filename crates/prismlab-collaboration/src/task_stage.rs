//! One derived stage per Task, read by the coordinator's task board, by
//! `lab_task_status` and by the page's task cards. It is computed from
//! recorded facts on every read, first match wins, and never stored, so a
//! coordinator reads one closed token per task instead of piecing the state
//! together from memory or free text.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    time::{SystemTime, UNIX_EPOCH},
};

use prismlab_application::{
    DeliveryState, ReportedOutcome, ReviewPolicy, SideEffectConclusion, TaskView,
};
use prismlab_domain::{RunExit, TaskControl, TaskStatus};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{CollaborationError as E, *};

/// Open tasks listed in a full board; the rest are counted and listed by
/// `lab_task_status`.
const BOARD_ROWS: usize = 30;
/// Characters of a task goal shown as its board title.
const BOARD_TITLE_CHARS: usize = 60;
/// A full board is sent at least every this many coordinator turns of one
/// session; the turns between carry only what changed.
const BOARD_FULL_EVERY: u8 = 6;
/// Characters of an open question shown with a stage.
const STAGE_QUESTION_CHARS: usize = 120;

/// Where a task stands. The declaration order is the display order: who must
/// act first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStage {
    /// An approval, a recovery, a user-required review or a question to the
    /// user: only the user can move it.
    NeedsUser,
    /// A stop was requested; the native process has not confirmed closure.
    Stopping,
    /// The ended Run's effects were checked and still need reconciling.
    NeedsReconciliation,
    /// An executor asked; the coordinator answers unless the user does first.
    ExecutorQuestion,
    /// A submission awaits the coordinator's review.
    NeedsReview,
    /// The latest Run ended without a submission.
    Failed,
    /// The executor's session is open but between turns without a submission.
    Idle,
    /// Nothing runs and every dependency is accepted.
    Ready,
    /// Dispatched; waiting for a session, a start, or the Lab's continuation.
    Queued,
    /// An executor is in a turn.
    Working,
    /// An upstream task has not been accepted yet.
    WaitingDependency,
    /// The user paused this task.
    Paused,
    /// Completed or cancelled.
    Done,
}

impl TaskStage {
    pub const ALL: [Self; 13] = [
        Self::NeedsUser,
        Self::Stopping,
        Self::NeedsReconciliation,
        Self::ExecutorQuestion,
        Self::NeedsReview,
        Self::Failed,
        Self::Idle,
        Self::Ready,
        Self::Queued,
        Self::Working,
        Self::WaitingDependency,
        Self::Paused,
        Self::Done,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NeedsUser => "needs_user",
            Self::Stopping => "stopping",
            Self::NeedsReconciliation => "needs_reconciliation",
            Self::ExecutorQuestion => "executor_question",
            Self::NeedsReview => "needs_review",
            Self::Failed => "failed",
            Self::Idle => "idle",
            Self::Ready => "ready",
            Self::Queued => "queued",
            Self::Working => "working",
            Self::WaitingDependency => "waiting_dependency",
            Self::Paused => "paused",
            Self::Done => "done",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|stage| stage.as_str() == value)
    }
}

/// Who has to act next for a task to move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WaitingOn {
    User,
    Coordinator,
    Executor,
    Lab,
    Dependency,
    Nobody,
}

/// A task's stage with the facts that explain it.
#[derive(Debug, Clone, Serialize)]
pub struct TaskStageView {
    pub stage: TaskStage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<&'static str>,
    pub waiting_on: WaitingOn,
    /// Runs dispatched for the task so far.
    pub attempts: usize,
    /// Retries the user's task-type rule still allows; only under such a rule.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retries_left: Option<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub open_dependencies: Vec<String>,
    /// The first open question on the task, shortened.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// Latest native activity of the live Run, Unix ms.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_activity_ms: Option<u64>,
}

impl TaskStageView {
    fn done(attempts: usize) -> Self {
        Self {
            stage: TaskStage::Done,
            reason: None,
            waiting_on: WaitingOn::Nobody,
            attempts,
            retries_left: None,
            open_dependencies: vec![],
            question: None,
            last_activity_ms: None,
        }
    }

    /// `stage` or `stage(reason)`, as the board and stage map show it.
    pub fn label(&self) -> String {
        match self.reason {
            Some(reason) => format!("{}({reason})", self.stage.as_str()),
            None => self.stage.as_str().into(),
        }
    }
}

#[derive(Debug, Clone)]
struct OpenQuestion {
    id: String,
    text: String,
    /// Raised from an executor's Run, as opposed to a question to the user.
    executor: bool,
}

/// Conversation-wide facts read once for a board, a list or the task cards.
#[derive(Debug, Clone, Default)]
pub struct StageFacts {
    coordinator: Option<String>,
    /// Tasks with an approval nobody decided yet.
    approvals: BTreeSet<String>,
    /// Tasks whose current dispatch proposal was declined. A new proposal
    /// still takes precedence through `approvals`.
    declined_dispatches: BTreeSet<(String, u32)>,
    /// `(task_id, run_id)` of each recovery item.
    recoveries: Vec<(Option<String>, Option<String>)>,
    questions: BTreeMap<String, Vec<OpenQuestion>>,
    /// By Run, why a dispatched Run has no session yet.
    queue: BTreeMap<String, &'static str>,
    /// Runs assigned and not yet in a session.
    assigned: BTreeSet<String>,
    /// By Run, the Lab's same-session continuation after a passing failure.
    retries: BTreeMap<String, Value>,
    /// By Run, a retained executor session; `true` while its process is
    /// starting, in a turn or closing, `false` while idle or safely parked.
    sessions: BTreeMap<String, bool>,
    stops: BTreeMap<String, RunStopState>,
    reconcile_tasks: BTreeSet<String>,
    now_ms: Option<u64>,
}

impl StageFacts {
    pub(crate) fn queue_reason(&self, run: &str) -> Option<&'static str> {
        self.queue.get(run).copied()
    }
    pub(crate) fn auto_retry(&self, run: &str) -> Option<&Value> {
        self.retries.get(run)
    }
    /// `(question_id, text)` of the task's open questions, oldest first.
    pub(crate) fn open_questions(&self, task: &str) -> Vec<(&str, &str)> {
        self.questions
            .get(task)
            .map(|items| {
                items
                    .iter()
                    .map(|q| (q.id.as_str(), q.text.as_str()))
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// One coordinated task with its stage, in board order.
pub(crate) struct StagedTask {
    pub(crate) view: TaskView,
    pub(crate) stage: TaskStageView,
}

/// What the coordinator saw of one open task on its last board.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BoardRow {
    stage: TaskStage,
    reason: Option<&'static str>,
    executor: Option<String>,
    revision: u32,
}

/// The last board sent to a coordinator session, kept in memory only: a
/// restart or a new session sends the full board again.
#[derive(Debug, Clone, Default)]
pub(crate) struct BoardMark {
    rows: BTreeMap<String, BoardRow>,
    turns_since_full: u8,
}

/// The per-task facts `classify` reads.
#[derive(Debug, Clone, Copy, Default)]
struct StageInput {
    done: bool,
    paused: bool,
    has_lead: bool,
    approval: bool,
    declined_dispatch: bool,
    stopping: bool,
    recovery: bool,
    user_question: bool,
    executor_question: bool,
    awaiting_review: bool,
    user_required: bool,
    outcome: Option<ReportedOutcome>,
    live: bool,
    needs_attention: bool,
    needs_reconciliation: bool,
    last_exit: Option<RunExit>,
    retries_exhausted: bool,
    open_dependencies: bool,
    had_dependencies: bool,
    had_runs: bool,
    queue: Option<&'static str>,
    assigned: bool,
    lab_retry: bool,
    session: Option<bool>,
    submitted: bool,
    /// The live Run's submission was sent back for rework: Lab gives that
    /// session no further input, so the task goes on in a new Run.
    review_closed: bool,
}

/// First match wins.
fn classify(i: &StageInput) -> (TaskStage, Option<&'static str>) {
    use TaskStage::*;
    if i.stopping {
        return (Stopping, None);
    }
    if i.done {
        return (Done, None);
    }
    if i.paused {
        return (Paused, None);
    }
    if i.approval {
        return (NeedsUser, Some("approval"));
    }
    if i.declined_dispatch {
        return (NeedsUser, Some("declined"));
    }
    if i.recovery {
        return (NeedsUser, Some("recovery"));
    }
    if i.user_question {
        return (NeedsUser, Some("user_question"));
    }
    if i.awaiting_review && (i.user_required || !i.has_lead) {
        return (NeedsUser, Some("user_review"));
    }
    if i.needs_reconciliation {
        return (NeedsReconciliation, None);
    }
    if i.executor_question {
        return (ExecutorQuestion, None);
    }
    if i.awaiting_review {
        let reason = match i.outcome {
            Some(outcome @ (ReportedOutcome::Blocked | ReportedOutcome::NoChange)) => {
                Some(outcome.as_str())
            }
            _ => None,
        };
        return (NeedsReview, reason);
    }
    if !i.live
        && (i.needs_attention
            || matches!(i.last_exit, Some(RunExit::Failed | RunExit::Interrupted)))
    {
        let reason = if i.retries_exhausted {
            "retries_exhausted"
        } else {
            match i.last_exit {
                Some(RunExit::Interrupted) => "interrupted",
                Some(RunExit::Succeeded) => "no_submission",
                _ => "failed",
            }
        };
        return (Failed, Some(reason));
    }
    if !i.live && i.open_dependencies {
        return (WaitingDependency, None);
    }
    if !i.live {
        let reason = if i.had_dependencies {
            Some("dependencies_accepted")
        } else if i.had_runs {
            Some("after_rework")
        } else {
            None
        };
        return (Ready, reason);
    }
    if let Some(reason) = i.queue {
        return (Queued, Some(reason));
    }
    if i.assigned {
        return (Queued, Some("starting"));
    }
    if i.lab_retry {
        return (Queued, Some("lab_retry"));
    }
    match i.session {
        Some(true) => (Working, None),
        Some(false) if i.review_closed => (Idle, Some("rework")),
        Some(false) => (Idle, (!i.submitted).then_some("no_submission")),
        None => (Working, None),
    }
}

fn waiting_on(stage: TaskStage, reason: Option<&str>, has_lead: bool) -> WaitingOn {
    use TaskStage::*;
    let lead = if has_lead {
        WaitingOn::Coordinator
    } else {
        WaitingOn::User
    };
    match stage {
        NeedsUser | Paused => WaitingOn::User,
        Queued
            if matches!(
                reason,
                Some("paused" | "budget" | "sessions_unconfirmed" | "member_assignment")
            ) =>
        {
            WaitingOn::User
        }
        Queued if reason == Some("dependencies") => WaitingOn::Dependency,
        Queued if reason == Some("revision_authorization") => lead,
        Queued | Stopping => WaitingOn::Lab,
        NeedsReconciliation | ExecutorQuestion | NeedsReview | Failed | Idle | Ready => lead,
        Working => WaitingOn::Executor,
        WaitingDependency => WaitingOn::Dependency,
        Done => WaitingOn::Nobody,
    }
}

fn shorten(text: &str, limit: usize) -> String {
    let mut short = text
        .chars()
        .take(limit)
        .map(|c| {
            if matches!(c, '\n' | '\r' | '|') {
                ' '
            } else {
                c
            }
        })
        .collect::<String>();
    if text.chars().nth(limit).is_some() {
        short.push('…');
    }
    short
}

/// A task goal as a one-line board title.
pub(crate) fn board_title(goal: &str) -> String {
    shorten(goal, BOARD_TITLE_CHARS)
}

impl ProjectController {
    fn reconcile_outbox_tasks(&self) -> Result<BTreeSet<String>, E> {
        let mut tasks = BTreeSet::new();
        let mut after = None;
        loop {
            let page = self
                .application
                .outbox_page(DeliveryState::Reconcile, after, 256)
                .map_err(app_error)?;
            after = page.next_after;
            for record in page.items {
                tasks.insert(record.message.task);
            }
            if after.is_none() {
                break;
            }
        }
        Ok(tasks)
    }

    /// Reads the conversation-wide facts every task stage needs.
    pub fn stage_facts(&self) -> Result<StageFacts, E> {
        let state = self.state()?;
        let approvals = state
            .approvals
            .values()
            .filter(|approval| approval_requires_user(approval))
            .filter_map(|approval| approval.task_id.clone())
            .collect();
        let declined_dispatches = state
            .approvals
            .values()
            .filter(|approval| approval.kind == "dispatch" && approval.decision == Some(false))
            .filter_map(|approval| {
                Some((
                    approval.task_id.clone()?,
                    u32::try_from(approval.payload["revision"].as_u64().unwrap_or(1)).ok()?,
                ))
            })
            .collect();
        let recoveries = self
            .recovery_items()?
            .into_iter()
            .map(|item| (item.task_id, item.run_id))
            .collect();
        let mut questions: BTreeMap<String, Vec<OpenQuestion>> = BTreeMap::new();
        for question in self.pending_questions()? {
            if let Some(task) = question.task_id {
                questions.entry(task).or_default().push(OpenQuestion {
                    id: question.id,
                    text: question.question,
                    executor: question.run_id.is_some(),
                });
            }
        }
        let assigned = self
            .worker_assignments()?
            .into_iter()
            .filter(|assignment| assignment.session_id.is_none())
            .map(|assignment| assignment.run_id)
            .collect();
        let mut sessions = BTreeMap::new();
        for channel in self.channels.values() {
            if channel.closed || channel.failed {
                continue;
            }
            if let Some(worker) = &channel.worker {
                let busy = channel.occupies_slot() || channel.stopping();
                *sessions.entry(worker.run_id.clone()).or_insert(false) |= busy;
            }
        }
        for (session, marker) in &state.parked_sessions {
            let record = self.application.session(session).map_err(app_error)?;
            if record.current_attempt().id == marker.attempt_id
                && record.current_attempt().state
                    == prismlab_application::SessionAttemptState::Closed
            {
                sessions
                    .entry(marker.worker.run_id.clone())
                    .or_insert(false);
            }
        }
        Ok(StageFacts {
            coordinator: state.coordinator.map(|c| c.instance_id),
            approvals,
            declined_dispatches,
            recoveries,
            questions,
            queue: self.queue_reasons()?,
            assigned,
            retries: self.executor_retry_views()?,
            sessions,
            stops: self.run_stop_states(),
            reconcile_tasks: self.reconcile_outbox_tasks()?,
            now_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .ok()
                .and_then(|d| u64::try_from(d.as_millis()).ok()),
        })
    }

    /// The stage of one task. An open task costs a few reads of its own
    /// records; a finished one none.
    pub fn task_stage(&self, facts: &StageFacts, view: &TaskView) -> Result<TaskStageView, E> {
        let task = &view.task;
        let attempts = task.runs().len();
        let done = matches!(task.status(), TaskStatus::Completed | TaskStatus::Cancelled)
            || task.control() == TaskControl::Cancelled;
        if done {
            if task.runs().iter().any(|run| {
                facts
                    .stops
                    .get(run.id.as_str())
                    .is_some_and(|state| state.state == "reconcile")
            }) {
                let mut stage = TaskStageView::done(attempts);
                stage.stage = TaskStage::NeedsUser;
                stage.reason = Some("recovery");
                stage.waiting_on = WaitingOn::User;
                return Ok(stage);
            }
            if task.runs().iter().any(|run| {
                facts
                    .stops
                    .get(run.id.as_str())
                    .is_some_and(|state| state.state == "stopping")
            }) {
                let mut stage = TaskStageView::done(attempts);
                stage.stage = TaskStage::Stopping;
                stage.waiting_on = WaitingOn::Lab;
                return Ok(stage);
            }
            return Ok(TaskStageView::done(attempts));
        }
        let id = task.id().as_str();
        let customization = self
            .application
            .task_customization(task.id())
            .map_err(app_error)?;
        let dependencies = customization
            .as_ref()
            .map(|c| c.dependencies.as_slice())
            .unwrap_or_default();
        let open_dependencies = dependencies
            .iter()
            .filter(|dependency| !dependency.satisfied)
            .map(|dependency| dependency.task_id.clone())
            .collect::<Vec<_>>();
        let live_run = task.runs().iter().rev().find(|run| run.is_live());
        let last = task.runs().last();
        let needs_reconciliation = facts.reconcile_tasks.contains(id)
            || match (live_run, last) {
                (None, Some(run)) if run.exit.is_some() => self
                    .application
                    .run_side_effect_checks(task.id(), run.id.as_str())
                    .map_err(app_error)?
                    .last()
                    .is_some_and(|check| {
                        check.conclusion == SideEffectConclusion::NeedsReconciliation
                    }),
                _ => false,
            };
        let policy = self
            .application
            .task_execution_policy(task.id())
            .map_err(app_error)?;
        let retries_left = policy.policy.as_ref().map(|_| policy.remaining_retries);
        let last_activity_ms = match live_run {
            Some(run) => self
                .conversation
                .latest_run_turn(id, run.id.as_str())?
                .and_then(|turn| turn.last_activity_at_ms),
            None => None,
        };
        let questions = facts
            .questions
            .get(id)
            .map(Vec::as_slice)
            .unwrap_or_default();
        let has_lead = facts.coordinator.is_some() && task.coordinator().is_some();
        let live_id = live_run.map(|run| run.id.as_str());
        let input = StageInput {
            done,
            paused: task.control() == TaskControl::Paused,
            has_lead,
            approval: facts.approvals.contains(id),
            declined_dispatch: task.status() == TaskStatus::AwaitingAuthorization
                && live_run.is_none()
                && facts
                    .declined_dispatches
                    .contains(&(id.to_owned(), task.current_revision().number.get())),
            stopping: task.runs().iter().any(|run| {
                facts
                    .stops
                    .get(run.id.as_str())
                    .is_some_and(|state| state.state == "stopping")
            }),
            recovery: facts.recoveries.iter().any(|(task_id, run_id)| {
                task_id.as_deref() == Some(id)
                    && (run_id.is_none() || run_id.as_deref() == last.map(|run| run.id.as_str()))
            }),
            user_question: questions.iter().any(|q| !q.executor),
            executor_question: questions.iter().any(|q| q.executor),
            awaiting_review: task.status() == TaskStatus::AwaitingReview,
            user_required: customization
                .as_ref()
                .is_some_and(|c| c.review_policy == ReviewPolicy::UserRequired),
            outcome: task
                .current_review_candidate()
                .map(|submission| ReportedOutcome::of(submission.content.outcome())),
            live: live_run.is_some(),
            needs_attention: task.status() == TaskStatus::NeedsAttention,
            needs_reconciliation,
            last_exit: last.and_then(|run| run.exit),
            retries_exhausted: retries_left == Some(0),
            open_dependencies: !open_dependencies.is_empty(),
            had_dependencies: !dependencies.is_empty(),
            had_runs: attempts > 0,
            queue: live_id.and_then(|run| facts.queue_reason(run)),
            assigned: live_id.is_some_and(|run| facts.assigned.contains(run)),
            lab_retry: live_id.is_some_and(|run| {
                facts.retries.get(run).is_some_and(|retry| {
                    retry["sent"] != true || retry["scope"] == "session_resume"
                })
            }),
            session: live_id.and_then(|run| facts.sessions.get(run).copied()),
            submitted: task.current_review_candidate().is_some(),
            review_closed: live_run.is_some_and(|run| run.review_closed),
        };
        let (stage, reason) = classify(&input);
        Ok(TaskStageView {
            stage,
            reason,
            waiting_on: waiting_on(stage, reason, has_lead),
            attempts,
            retries_left,
            open_dependencies,
            question: questions
                .first()
                .map(|q| shorten(&q.text, STAGE_QUESTION_CHARS)),
            last_activity_ms,
        })
    }

    /// The tasks `instance` coordinates with their stages, in board order
    /// (stage, then page order).
    pub(crate) fn coordinated_stages(
        &self,
        facts: &StageFacts,
        instance: &str,
    ) -> Result<Vec<StagedTask>, E> {
        let mut tasks = vec![];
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
                    .is_none_or(|id| id.as_str() != instance)
                {
                    continue;
                }
                let stage = self.task_stage(facts, &view)?;
                tasks.push(StagedTask { view, stage });
            }
            if after.is_none() {
                break;
            }
        }
        // Stable: page order is kept within a stage.
        tasks.sort_by_key(|task| task.stage.stage);
        Ok(tasks)
    }

    /// The task board for one coordinator turn, and the mark to compare the
    /// next turn of the same session with. A full board on a session's first
    /// turn and every few turns; otherwise only the rows that changed.
    pub(crate) fn board_context(
        &self,
        coordinator: &str,
        inputs: &[ChatMessage],
        previous: Option<&BoardMark>,
    ) -> Result<(String, BoardMark), E> {
        let facts = self.stage_facts()?;
        let tasks = self.coordinated_stages(&facts, coordinator)?;
        let state = self.state()?;
        let open = tasks
            .iter()
            .filter(|task| task.stage.stage != TaskStage::Done)
            .collect::<Vec<_>>();
        let mut rows = BTreeMap::new();
        for task in &open {
            rows.insert(
                task.view.task.id().as_str().to_owned(),
                BoardRow {
                    stage: task.stage.stage,
                    reason: task.stage.reason,
                    executor: task
                        .view
                        .task
                        .runs()
                        .last()
                        .map(|run| run.instance_id.as_str().to_owned()),
                    revision: task.view.task.current_revision().number.get(),
                },
            );
        }
        let changed = open
            .iter()
            .filter(|task| {
                let id = task.view.task.id().as_str();
                previous.is_none_or(|mark| mark.rows.get(id) != rows.get(id))
            })
            .copied()
            .collect::<Vec<_>>();
        let closed = previous
            .map(|mark| {
                mark.rows
                    .keys()
                    .filter(|id| !rows.contains_key(*id))
                    .map(String::as_str)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let full = previous.is_none_or(|mark| {
            mark.rows.is_empty()
                || mark.turns_since_full.saturating_add(1) >= BOARD_FULL_EVERY
                || changed.len() > BOARD_ROWS
        });
        let mut counts = BTreeMap::<TaskStage, usize>::new();
        for task in &open {
            *counts.entry(task.stage.stage).or_default() += 1;
        }
        let counts = counts
            .iter()
            .map(|(stage, count)| format!("{} {count}", stage.as_str()))
            .collect::<Vec<_>>()
            .join(" · ");
        let row = |task: &StagedTask| board_row(task, facts.now_ms);
        let mut text = String::new();
        let empty = open.is_empty() && previous.is_none_or(|mark| mark.rows.is_empty());
        let turns_since_full = if full {
            0
        } else {
            previous.map_or(0, |mark| mark.turns_since_full.saturating_add(1))
        };
        if empty {
            // No task yet and none before: nothing worth a line.
        } else if full && open.is_empty() {
            text.push_str("\nLab task board: this conversation has no open tasks.\n");
        } else if full {
            let mode = match state.mode {
                ControlMode::Automatic => "automatic",
                ControlMode::Fine => "fine",
            };
            let paused = if state.control == LabControl::Active {
                ""
            } else {
                "; conversation paused by the user, nothing starts until they resume"
            };
            let shown = open.len().min(BOARD_ROWS);
            let _ = writeln!(
                text,
                "\nLab task board: this conversation's open tasks ({shown}/{} shown; {mode} mode{paused}). Derived by Lab from recorded facts. Counts: {}",
                open.len(),
                if counts.is_empty() { "none" } else { &counts }
            );
            if !open.is_empty() {
                text.push_str("task_id | stage(reason) | executor | revision | detail | title\n");
            }
            for task in open.iter().take(BOARD_ROWS) {
                let _ = writeln!(text, "{}", row(task));
            }
            text.push_str("Stages: needs_user=user; executor_question=you; ready=start per mode; failed=check retries; queued(lab_retry)=Lab retry.\nRead: lab_task_status {task_id}; list: {stage, offset}.\n");
        } else if changed.is_empty() && closed.is_empty() {
            let _ = writeln!(
                text,
                "\nLab task board unchanged since your previous turn ({} open; counts: {}).",
                open.len(),
                if counts.is_empty() { "none" } else { &counts }
            );
        } else {
            let _ = writeln!(
                text,
                "\nLab task board changes since your previous turn ({} open; counts: {}):",
                open.len(),
                if counts.is_empty() { "none" } else { &counts }
            );
            for task in &changed {
                let _ = writeln!(text, "{}", row(task));
            }
            if !closed.is_empty() {
                let more = closed.len().saturating_sub(BOARD_ROWS);
                let _ = write!(
                    text,
                    "closed: {}",
                    closed
                        .iter()
                        .take(BOARD_ROWS)
                        .copied()
                        .collect::<Vec<_>>()
                        .join(", ")
                );
                if more > 0 {
                    let _ = write!(text, " (+{more} more)");
                }
                text.push('\n');
            }
        }
        let named = inputs
            .iter()
            .filter_map(|message| message.task_id.as_deref())
            .collect::<BTreeSet<_>>();
        let stages = named
            .into_iter()
            .filter_map(|id| {
                tasks
                    .iter()
                    .find(|task| task.view.task.id().as_str() == id)
                    .map(|task| (id, task.stage.label()))
            })
            .collect::<BTreeMap<_, _>>();
        if !stages.is_empty() {
            let _ = writeln!(
                text,
                "Current stage of the tasks named in these messages: {}",
                json!(stages)
            );
        }
        Ok((
            text,
            BoardMark {
                rows,
                turns_since_full,
            },
        ))
    }
}

/// One board line: `task_id | stage(reason) | executor | rN | detail | title`.
fn board_row(task: &StagedTask, now_ms: Option<u64>) -> String {
    let record = &task.view.task;
    let stage = &task.stage;
    let detail = match stage.stage {
        TaskStage::Working | TaskStage::Idle => match (now_ms, stage.last_activity_ms) {
            (Some(now), Some(at)) => format!("quiet {}m", now.saturating_sub(at) / 60_000),
            _ => "-".into(),
        },
        TaskStage::Failed => match stage.retries_left {
            Some(left) => format!("attempts {}/left {left}", stage.attempts),
            None => format!("attempts {}", stage.attempts),
        },
        TaskStage::WaitingDependency => format!("deps {}", stage.open_dependencies.join(",")),
        _ => "-".into(),
    };
    format!(
        "{} | {} | {} | r{} | {detail} | {}",
        record.id().as_str(),
        stage.label(),
        record
            .runs()
            .last()
            .map_or("-", |run| run.instance_id.as_str()),
        record.current_revision().number.get(),
        board_title(record.current_revision().requirements.goal()),
    )
}
