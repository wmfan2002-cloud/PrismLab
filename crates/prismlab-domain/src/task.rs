use std::{error::Error, fmt};

use crate::{
    AuthorizationId, InstanceId, ProjectId, ReviewId, RevisionNumber, RunId, SubmissionId, TaskId,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextField {
    Goal,
    WorkScope,
    Deliverable,
    Criterion,
    RevisionReason,
    SubmissionSummary,
    ArtifactReference,
    CheckRecord,
    RemainingWork,
    RetryReason,
    ReviewRationale,
    Evidence,
    ReopenReason,
    ControlReason,
}

/// Stable error categories intentionally contain no external text or native output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskError {
    BlankText(TextField),
    MissingDeliverables,
    MissingCriteria,
    StaleRevision,
    RevisionExhausted,
    Paused,
    Cancelled,
    Completed,
    AlreadyPaused,
    NotPaused,
    DuplicateAuthorization,
    AuthorizationPending,
    UnknownAuthorization,
    AuthorizationAlreadyUsed,
    AuthorizationTargetMismatch,
    InstanceMismatch,
    DuplicateRun,
    UnknownRun,
    RunInProgress,
    RunNotStarted,
    RunEnded,
    RunClosedForReview,
    InvalidRetry,
    ConflictingObservation,
    RevisionAlreadyAdopted,
    RevisionNotAdopted,
    DuplicateSubmission,
    UnknownSubmission,
    SubmissionNotCurrent,
    ReviewRequired,
    DuplicateReview,
    ActorNotAllowed,
    UnknownCriterion,
    DuplicateCriterion,
    MissingEvidence,
    IncompleteAcceptance,
    NotCompleted,
}

impl fmt::Display for TaskError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::BlankText(_) => "required text must not be blank",
            Self::MissingDeliverables => "at least one deliverable is required",
            Self::MissingCriteria => "at least one acceptance criterion is required",
            Self::StaleRevision => "operation does not target the current revision",
            Self::RevisionExhausted => "revision number range is exhausted",
            Self::Paused => "task is paused",
            Self::Cancelled => "task is cancelled",
            Self::Completed => "completed task must be explicitly reopened",
            Self::AlreadyPaused => "task is already paused",
            Self::NotPaused => "task is not paused",
            Self::DuplicateAuthorization => "authorization identity already exists",
            Self::AuthorizationPending => "an unused authorization already exists for this target",
            Self::UnknownAuthorization => "authorization does not belong to this task",
            Self::AuthorizationAlreadyUsed => "authorization has already been used",
            Self::AuthorizationTargetMismatch => {
                "authorization targets a different execution action"
            }
            Self::InstanceMismatch => "authorization does not match the execution instance",
            Self::DuplicateRun => "run identity already exists",
            Self::UnknownRun => "run does not belong to this task",
            Self::RunInProgress => "an earlier execution attempt has not ended",
            Self::RunNotStarted => "native execution start has not been observed",
            Self::RunEnded => "execution attempt has ended",
            Self::RunClosedForReview => "rework requires a new execution attempt",
            Self::InvalidRetry => "retry must identify the preceding ended attempt and a reason",
            Self::ConflictingObservation => "observation conflicts with an already recorded fact",
            Self::RevisionAlreadyAdopted => {
                "execution has already adopted this or a later revision"
            }
            Self::RevisionNotAdopted => {
                "submission revision has not been observed as adopted by this run"
            }
            Self::DuplicateSubmission => "submission identity already exists",
            Self::UnknownSubmission => "submission does not belong to this task",
            Self::SubmissionNotCurrent => "submission is not the current review candidate",
            Self::ReviewRequired => {
                "current submission requires a decision before another dispatch"
            }
            Self::DuplicateReview => "review identity already exists",
            Self::ActorNotAllowed => "decision actor is not the user or bound coordinator",
            Self::UnknownCriterion => "assessment references an unknown acceptance criterion",
            Self::DuplicateCriterion => "criterion is assessed more than once",
            Self::MissingEvidence => "assessment must identify its evidence and source",
            Self::IncompleteAcceptance => {
                "acceptance requires every current criterion to be satisfied"
            }
            Self::NotCompleted => "only a completed task can be reopened",
        })
    }
}

impl Error for TaskError {}

fn require_text(value: &str, field: TextField) -> Result<(), TaskError> {
    if value.trim().is_empty() {
        return Err(TaskError::BlankText(field));
    }
    Ok(())
}

fn require_entries(values: &[String], field: TextField) -> Result<(), TaskError> {
    values
        .iter()
        .try_for_each(|value| require_text(value, field))
}

/// Immutable requirements. Scope text is an agreement, not a filesystem sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRequirements {
    goal: String,
    work_scope: String,
    deliverables: Vec<String>,
    acceptance_criteria: Vec<String>,
}

impl TaskRequirements {
    pub fn new(
        goal: impl Into<String>,
        work_scope: impl Into<String>,
        deliverables: Vec<String>,
        acceptance_criteria: Vec<String>,
    ) -> Result<Self, TaskError> {
        let goal = goal.into();
        let work_scope = work_scope.into();
        require_text(&goal, TextField::Goal)?;
        require_text(&work_scope, TextField::WorkScope)?;
        if deliverables.is_empty() {
            return Err(TaskError::MissingDeliverables);
        }
        if acceptance_criteria.is_empty() {
            return Err(TaskError::MissingCriteria);
        }
        require_entries(&deliverables, TextField::Deliverable)?;
        require_entries(&acceptance_criteria, TextField::Criterion)?;
        Ok(Self {
            goal,
            work_scope,
            deliverables,
            acceptance_criteria,
        })
    }

    pub fn goal(&self) -> &str {
        &self.goal
    }
    pub fn work_scope(&self) -> &str {
        &self.work_scope
    }
    pub fn deliverables(&self) -> &[String] {
        &self.deliverables
    }
    pub fn acceptance_criteria(&self) -> &[String] {
        &self.acceptance_criteria
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskRevision {
    pub number: RevisionNumber,
    pub requirements: TaskRequirements,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutionTarget {
    NewRun,
    ExistingRun(RunId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionAuthorization {
    pub id: AuthorizationId,
    pub revision: RevisionNumber,
    pub instance_id: InstanceId,
    pub target: ExecutionTarget,
    pub used_by: Option<RunId>,
    pub revoked: Option<WithdrawalRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WithdrawalRecord {
    pub command_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunWithdrawalRecord {
    pub run_id: RunId,
    pub command_id: String,
    pub reason: String,
    pub at_ms: u64,
    pub triggered_by: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoordinatorBindingRecord {
    pub command_id: String,
    pub from: Option<InstanceId>,
    pub to: Option<InstanceId>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunReason {
    Initial,
    Retry { after: RunId, reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunExit {
    Succeeded,
    Failed,
    Interrupted,
}

/// Observed execution facts, independent of task acceptance and control state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRecord {
    pub id: RunId,
    pub authorization_id: AuthorizationId,
    pub instance_id: InstanceId,
    pub reason: RunReason,
    pub dispatched_revision: RevisionNumber,
    /// Explicitly confirmed adoptions in receipt order; native start alone adds none.
    pub adopted_revisions: Vec<RevisionNumber>,
    pub delivered: bool,
    pub started: bool,
    pub exit: Option<RunExit>,
    /// A rework decision keeps later output as history, not a new review candidate.
    pub review_closed: bool,
    /// Fixed at dispatch. Later Task reassignment never changes historical routing.
    pub coordinator: Option<InstanceId>,
    /// A host-certified dispatch withdrawal is not a native exit observation.
    pub withdrawal: Option<WithdrawalRecord>,
}

impl RunRecord {
    pub fn is_live(&self) -> bool {
        self.exit.is_none() && self.withdrawal.is_none()
    }
    /// Highest observed adopted revision, or the dispatched revision when no
    /// adoption has been reported. This read-only projection does not assert
    /// adoption; receipt order may differ from execution order.
    pub fn revision_for_progress(&self) -> RevisionNumber {
        self.adopted_revisions
            .iter()
            .copied()
            .max()
            .unwrap_or(self.dispatched_revision)
    }
}

/// How the executor says the work ended. Like the rest of the report, it is a
/// claim the reviewer weighs, not a state of the Task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SubmissionOutcome {
    /// The work asked for is done.
    #[default]
    Completed,
    /// The work cannot go on until someone else decides or acts; the report
    /// names what.
    Blocked,
    /// Nothing needed changing: already done, not reproduced, not applicable.
    NoChange,
}

/// Formal executor report. Paths and checks are claims until an observer verifies them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmissionContent {
    summary: String,
    artifacts: Vec<String>,
    checks: Vec<String>,
    remaining_work: Vec<String>,
    outcome: SubmissionOutcome,
}

impl SubmissionContent {
    pub fn new(
        summary: impl Into<String>,
        artifacts: Vec<String>,
        checks: Vec<String>,
        remaining_work: Vec<String>,
    ) -> Result<Self, TaskError> {
        let summary = summary.into();
        require_text(&summary, TextField::SubmissionSummary)?;
        require_entries(&artifacts, TextField::ArtifactReference)?;
        require_entries(&checks, TextField::CheckRecord)?;
        require_entries(&remaining_work, TextField::RemainingWork)?;
        Ok(Self {
            summary,
            artifacts,
            checks,
            remaining_work,
            outcome: SubmissionOutcome::Completed,
        })
    }

    /// The same report with the outcome the executor stated.
    pub fn with_outcome(mut self, outcome: SubmissionOutcome) -> Self {
        self.outcome = outcome;
        self
    }

    pub fn outcome(&self) -> SubmissionOutcome {
        self.outcome
    }

    pub fn summary(&self) -> &str {
        &self.summary
    }
    pub fn artifacts(&self) -> &[String] {
        &self.artifacts
    }
    pub fn checks(&self) -> &[String] {
        &self.checks
    }
    pub fn remaining_work(&self) -> &[String] {
        &self.remaining_work
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmissionRecord {
    pub id: SubmissionId,
    pub run_id: RunId,
    pub revision: RevisionNumber,
    pub content: SubmissionContent,
}

/// A role assertion supplied by the authenticated application, not a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecisionActor {
    User,
    Coordinator(InstanceId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceSource {
    ExecutorReport,
    LabObservation,
    UserConfirmation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evidence {
    pub source: EvidenceSource,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CriterionVerdict {
    Satisfied,
    NotSatisfied,
    Uncertain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CriterionAssessment {
    /// Zero-based position in this revision's acceptance criteria.
    pub criterion_index: usize,
    pub verdict: CriterionVerdict,
    pub evidence: Vec<Evidence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewOutcome {
    Accepted,
    NeedsEvidence,
    Rework,
}

/// Proposed decision; `Task::review` validates it before preserving it in history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewDecision {
    pub id: ReviewId,
    pub submission_id: SubmissionId,
    pub revision: RevisionNumber,
    pub actor: DecisionActor,
    pub outcome: ReviewOutcome,
    pub rationale: String,
    pub assessments: Vec<CriterionAssessment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReopenDestination {
    Review,
    Rework,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReopenRecord {
    pub previous_acceptance: ReviewId,
    pub actor: DecisionActor,
    pub destination: ReopenDestination,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskControl {
    Active,
    Paused,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlAction {
    Pause,
    Resume,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlRecord {
    pub action: ControlAction,
    pub reason: Option<String>,
}

/// User-facing projection; the independent histories remain authoritative facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    AwaitingAuthorization,
    PendingExecution,
    Running,
    AwaitingReview,
    Completed,
    NeedsAttention,
    Paused,
    Cancelled,
}

/// Aggregate with failure-atomic local transitions and immutable history access.
///
/// No method performs I/O, starts an Agent or delivers a message. The application
/// must authenticate callers and persist changes together with its outbox/audit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    project_id: ProjectId,
    id: TaskId,
    coordinator: Option<InstanceId>,
    coordinator_history: Vec<CoordinatorBindingRecord>,
    revisions: Vec<TaskRevision>,
    authorizations: Vec<ExecutionAuthorization>,
    runs: Vec<RunRecord>,
    run_withdrawals: Vec<RunWithdrawalRecord>,
    submissions: Vec<SubmissionRecord>,
    reviews: Vec<ReviewDecision>,
    reopenings: Vec<ReopenRecord>,
    control_history: Vec<ControlRecord>,
    control: TaskControl,
    progress: TaskStatus,
    review_candidate: Option<SubmissionId>,
    acceptance: Option<ReviewId>,
}

impl Task {
    pub fn new(
        project_id: ProjectId,
        id: TaskId,
        coordinator: Option<InstanceId>,
        requirements: TaskRequirements,
    ) -> Self {
        Self {
            project_id,
            id,
            coordinator,
            coordinator_history: vec![],
            revisions: vec![TaskRevision {
                number: RevisionNumber::first(),
                requirements,
                reason: None,
            }],
            authorizations: vec![],
            runs: vec![],
            run_withdrawals: vec![],
            submissions: vec![],
            reviews: vec![],
            reopenings: vec![],
            control_history: vec![],
            control: TaskControl::Active,
            progress: TaskStatus::AwaitingAuthorization,
            review_candidate: None,
            acceptance: None,
        }
    }

    pub fn project_id(&self) -> &ProjectId {
        &self.project_id
    }
    pub fn id(&self) -> &TaskId {
        &self.id
    }
    pub fn coordinator(&self) -> Option<&InstanceId> {
        self.coordinator.as_ref()
    }
    pub fn coordinator_history(&self) -> &[CoordinatorBindingRecord] {
        &self.coordinator_history
    }
    pub fn run_withdrawals(&self) -> &[RunWithdrawalRecord] {
        &self.run_withdrawals
    }

    /// The host must additionally prove no native startup/input/write boundary
    /// was crossed. This transition preserves grants/Runs and the control state.
    pub fn handoff_unstarted(
        &mut self,
        command_id: String,
        coordinator: Option<InstanceId>,
        reason: String,
    ) -> Result<(), TaskError> {
        self.ensure_not_cancelled()?;
        self.ensure_not_completed()?;
        require_text(&command_id, TextField::Evidence)?;
        require_text(&reason, TextField::ControlReason)?;
        if !self.submissions.is_empty()
            || !self.reviews.is_empty()
            || self.runs.iter().any(|run| {
                run.started
                    || run.delivered
                    || run.exit.is_some()
                    || !run.adopted_revisions.is_empty()
            })
        {
            return Err(TaskError::RunInProgress);
        }
        let withdrawal = WithdrawalRecord {
            command_id: command_id.clone(),
            reason: reason.clone(),
        };
        for grant in &mut self.authorizations {
            if grant.used_by.is_none() && grant.revoked.is_none() {
                grant.revoked = Some(withdrawal.clone());
            }
        }
        for run in &mut self.runs {
            if run.withdrawal.is_none() {
                run.withdrawal = Some(withdrawal.clone());
            }
        }
        self.bind_coordinator(command_id, coordinator, reason);
        self.progress = TaskStatus::AwaitingAuthorization;
        Ok(())
    }

    /// Withdraws one Run after the application has checked startup and delivery
    /// evidence in the same transaction. This preserves all other Task history.
    pub fn withdraw_unstarted_run(
        &mut self,
        run_id: &RunId,
        command_id: String,
        actor: DecisionActor,
        reason: String,
        at_ms: u64,
    ) -> Result<(), TaskError> {
        self.ensure_not_cancelled()?;
        self.ensure_not_completed()?;
        self.validate_actor(&actor)?;
        require_text(&command_id, TextField::Evidence)?;
        require_text(&reason, TextField::ControlReason)?;
        let triggered_by = match &actor {
            DecisionActor::User => "user".to_owned(),
            DecisionActor::Coordinator(instance) => format!("coordinator:{}", instance.as_str()),
        };
        let index = self.run_index(run_id)?;
        if let Some(existing) = &self.runs[index].withdrawal {
            return if existing.command_id == command_id
                && existing.reason == reason
                && self.run_withdrawals.iter().any(|record| {
                    record.run_id == *run_id
                        && record.at_ms == at_ms
                        && record.triggered_by == triggered_by
                })
            {
                Ok(())
            } else {
                Err(TaskError::RunEnded)
            };
        }
        let run = &self.runs[index];
        if !run.is_live() {
            return Err(TaskError::RunEnded);
        }
        if run.started
            || run.delivered
            || run.exit.is_some()
            || !run.adopted_revisions.is_empty()
        {
            return Err(TaskError::RunInProgress);
        }
        self.runs[index].withdrawal = Some(WithdrawalRecord { command_id, reason });
        let withdrawal = self.runs[index]
            .withdrawal
            .as_ref()
            .ok_or(TaskError::ConflictingObservation)?;
        self.run_withdrawals.push(RunWithdrawalRecord {
            run_id: run_id.clone(),
            command_id: withdrawal.command_id.clone(),
            reason: withdrawal.reason.clone(),
            at_ms,
            triggered_by,
        });
        if self.progress == TaskStatus::PendingExecution
            && !self.runs.iter().any(RunRecord::is_live)
        {
            self.progress = TaskStatus::AwaitingAuthorization;
        }
        Ok(())
    }

    /// Host-owned coordination changes independently of execution history.
    /// Existing grants, Runs, submissions and task control remain unchanged.
    pub fn rebind_coordinator(
        &mut self,
        command_id: String,
        coordinator: Option<InstanceId>,
        reason: String,
    ) -> Result<(), TaskError> {
        require_text(&command_id, TextField::Evidence)?;
        require_text(&reason, TextField::ControlReason)?;
        self.bind_coordinator(command_id, coordinator, reason);
        Ok(())
    }

    fn bind_coordinator(
        &mut self,
        command_id: String,
        coordinator: Option<InstanceId>,
        reason: String,
    ) {
        if self.coordinator != coordinator {
            self.coordinator_history.push(CoordinatorBindingRecord {
                command_id,
                from: self.coordinator.clone(),
                to: coordinator.clone(),
                reason,
            });
            self.coordinator = coordinator;
        }
    }

    /// Trusted user reopen and current-Project binding form one aggregate step.
    pub fn reopen_bound(
        &mut self,
        actor: DecisionActor,
        destination: ReopenDestination,
        reason: String,
        command_id: String,
        coordinator: Option<InstanceId>,
    ) -> Result<(), TaskError> {
        self.reopen(actor, destination, reason.clone())?;
        self.bind_coordinator(command_id, coordinator, reason);
        Ok(())
    }
    pub fn current_revision(&self) -> &TaskRevision {
        self.revisions
            .last()
            .expect("a task has an initial revision")
    }
    pub fn revisions(&self) -> &[TaskRevision] {
        &self.revisions
    }
    pub fn authorizations(&self) -> &[ExecutionAuthorization] {
        &self.authorizations
    }
    pub fn runs(&self) -> &[RunRecord] {
        &self.runs
    }
    pub fn submissions(&self) -> &[SubmissionRecord] {
        &self.submissions
    }
    pub fn reviews(&self) -> &[ReviewDecision] {
        &self.reviews
    }
    pub fn reopenings(&self) -> &[ReopenRecord] {
        &self.reopenings
    }
    pub fn control_history(&self) -> &[ControlRecord] {
        &self.control_history
    }
    pub fn control(&self) -> TaskControl {
        self.control
    }

    /// Selected review material. `status` still determines whether review may run.
    pub fn current_review_candidate(&self) -> Option<&SubmissionRecord> {
        self.submissions
            .iter()
            .find(|submission| self.review_candidate.as_ref() == Some(&submission.id))
    }

    /// The currently effective acceptance, absent after an explicit reopen.
    pub fn current_acceptance(&self) -> Option<&ReviewDecision> {
        self.reviews
            .iter()
            .find(|review| self.acceptance.as_ref() == Some(&review.id))
    }

    pub fn status(&self) -> TaskStatus {
        match self.control {
            TaskControl::Active => self.progress,
            TaskControl::Paused => TaskStatus::Paused,
            TaskControl::Cancelled => TaskStatus::Cancelled,
        }
    }

    /// Records an already-authorized requirement change, not execution permission.
    pub fn revise(
        &mut self,
        expected_revision: RevisionNumber,
        requirements: TaskRequirements,
        reason: impl Into<String>,
    ) -> Result<RevisionNumber, TaskError> {
        self.ensure_not_cancelled()?;
        self.ensure_not_completed()?;
        self.ensure_current(expected_revision)?;
        let reason = reason.into();
        require_text(&reason, TextField::RevisionReason)?;
        let number = expected_revision
            .next()
            .map_err(|_| TaskError::RevisionExhausted)?;
        self.revisions.push(TaskRevision {
            number,
            requirements,
            reason: Some(reason),
        });
        self.review_candidate = None;
        self.progress = TaskStatus::AwaitingAuthorization;
        Ok(number)
    }

    /// Stores the application's permission decision for exactly one execution action.
    ///
    /// Permission policy, budgets, human gates and capability checks are prerequisites
    /// in the application. This method does not confer them by trusting an identity.
    pub fn authorize_execution(
        &mut self,
        id: AuthorizationId,
        revision: RevisionNumber,
        instance_id: InstanceId,
        target: ExecutionTarget,
    ) -> Result<(), TaskError> {
        self.ensure_active()?;
        self.ensure_not_completed()?;
        self.ensure_current(revision)?;
        if self.authorizations.iter().any(|grant| grant.id == id) {
            return Err(TaskError::DuplicateAuthorization);
        }
        if self.authorizations.iter().any(|grant| {
            grant.revision == revision
                && grant.target == target
                && grant.used_by.is_none()
                && grant.revoked.is_none()
        }) {
            return Err(TaskError::AuthorizationPending);
        }
        match &target {
            ExecutionTarget::NewRun => {
                if self.progress == TaskStatus::AwaitingReview {
                    return Err(TaskError::ReviewRequired);
                }
                if self.runs.iter().any(RunRecord::is_live) {
                    return Err(TaskError::RunInProgress);
                }
            }
            ExecutionTarget::ExistingRun(id) => {
                let run = &self.runs[self.run_index(id)?];
                if run.instance_id != instance_id {
                    return Err(TaskError::InstanceMismatch);
                }
                if !run.is_live() {
                    return Err(TaskError::RunEnded);
                }
                if run.review_closed {
                    return Err(TaskError::RunClosedForReview);
                }
                if revision <= run.revision_for_progress() {
                    return Err(TaskError::RevisionAlreadyAdopted);
                }
            }
        }
        self.authorizations.push(ExecutionAuthorization {
            id,
            revision,
            instance_id,
            target,
            used_by: None,
            revoked: None,
        });
        self.progress = TaskStatus::PendingExecution;
        Ok(())
    }

    /// Withdraws one unused new-Run grant without changing requirements or
    /// pretending an execution was stopped. The application additionally checks
    /// governance ownership and that no dispatch binding was committed.
    pub fn revoke_unused_authorization(
        &mut self,
        authorization_id: &AuthorizationId,
        command_id: String,
        actor: DecisionActor,
        reason: String,
    ) -> Result<(), TaskError> {
        self.validate_actor(&actor)?;
        require_text(&command_id, TextField::Evidence)?;
        require_text(&reason, TextField::ControlReason)?;
        let index = self.authorization_index(authorization_id)?;
        let grant = &self.authorizations[index];
        if grant.target != ExecutionTarget::NewRun {
            return Err(TaskError::AuthorizationTargetMismatch);
        }
        if grant.used_by.is_some()
            || self
                .runs
                .iter()
                .any(|run| &run.authorization_id == authorization_id)
        {
            return Err(TaskError::AuthorizationAlreadyUsed);
        }
        let withdrawal = WithdrawalRecord { command_id, reason };
        if let Some(existing) = &grant.revoked {
            return if existing == &withdrawal {
                Ok(())
            } else {
                Err(TaskError::AuthorizationAlreadyUsed)
            };
        }
        self.authorizations[index].revoked = Some(withdrawal);
        if self.progress == TaskStatus::PendingExecution
            && !self.runs.iter().any(RunRecord::is_live)
            && !self.authorizations.iter().any(|grant| {
                grant.revision == self.current_revision().number
                    && grant.used_by.is_none()
                    && grant.revoked.is_none()
            })
        {
            self.progress = TaskStatus::AwaitingAuthorization;
        }
        Ok(())
    }

    /// Creates an attempt record only. Delivery and native start require observations.
    pub fn dispatch(
        &mut self,
        id: RunId,
        authorization_id: &AuthorizationId,
        reason: RunReason,
    ) -> Result<(), TaskError> {
        self.ensure_active()?;
        self.ensure_not_completed()?;
        if self.runs.iter().any(|run| run.id == id) {
            return Err(TaskError::DuplicateRun);
        }
        let grant_index = self.authorization_index(authorization_id)?;
        let grant = &self.authorizations[grant_index];
        self.ensure_current(grant.revision)?;
        if grant.used_by.is_some() || grant.revoked.is_some() {
            return Err(TaskError::AuthorizationAlreadyUsed);
        }
        if grant.target != ExecutionTarget::NewRun {
            return Err(TaskError::AuthorizationTargetMismatch);
        }
        if self.progress == TaskStatus::AwaitingReview {
            return Err(TaskError::ReviewRequired);
        }
        if self.runs.iter().any(RunRecord::is_live) {
            return Err(TaskError::RunInProgress);
        }
        match (&reason, self.runs.last()) {
            (RunReason::Initial, None) => {}
            (RunReason::Retry { after, reason }, Some(previous)) if after == &previous.id => {
                require_text(reason, TextField::RetryReason)?;
            }
            _ => return Err(TaskError::InvalidRetry),
        }
        let run = RunRecord {
            id: id.clone(),
            authorization_id: authorization_id.clone(),
            instance_id: grant.instance_id.clone(),
            reason,
            dispatched_revision: grant.revision,
            adopted_revisions: vec![],
            delivered: false,
            started: false,
            exit: None,
            review_closed: false,
            coordinator: self.coordinator.clone(),
            withdrawal: None,
        };
        self.authorizations[grant_index].used_by = Some(id);
        self.runs.push(run);
        self.review_candidate = None;
        self.progress = TaskStatus::PendingExecution;
        Ok(())
    }

    /// Records an adapter's confirmed delivery, including delayed acknowledgements.
    pub fn observe_delivery(&mut self, id: &RunId) -> Result<(), TaskError> {
        let index = self.run_index(id)?;
        if self.runs[index].withdrawal.is_some() {
            return Err(TaskError::ConflictingObservation);
        }
        self.runs[index].delivered = true;
        Ok(())
    }

    /// Records native start, including a late signal, without inferring adoption.
    pub fn observe_start(&mut self, id: &RunId) -> Result<(), TaskError> {
        let index = self.run_index(id)?;
        if self.runs[index].withdrawal.is_some() {
            return Err(TaskError::ConflictingObservation);
        }
        if self.runs[index].started {
            return Ok(());
        }
        self.runs[index].started = true;
        self.refresh_run_progress(index);
        Ok(())
    }

    /// Records explicit native/executor adoption evidence for an authorized input.
    ///
    /// Initial and updated inputs use their respective authorization. Start, delivery
    /// and receipt order are not adoption evidence; the application retains the source.
    pub fn observe_revision_adoption(
        &mut self,
        id: &RunId,
        authorization_id: &AuthorizationId,
    ) -> Result<(), TaskError> {
        let run_index = self.run_index(id)?;
        if self.runs[run_index].withdrawal.is_some() {
            return Err(TaskError::ConflictingObservation);
        }
        let grant_index = self.authorization_index(authorization_id)?;
        let grant = &self.authorizations[grant_index];
        if grant.revoked.is_some() {
            return Err(TaskError::AuthorizationAlreadyUsed);
        }
        let target_matches = match &grant.target {
            ExecutionTarget::NewRun => {
                grant.used_by.as_ref() == Some(id)
                    && self.runs[run_index].authorization_id == *authorization_id
            }
            ExecutionTarget::ExistingRun(target) => target == id,
        };
        if !target_matches {
            return Err(TaskError::AuthorizationTargetMismatch);
        }
        if self.runs[run_index]
            .adopted_revisions
            .contains(&grant.revision)
        {
            return Ok(());
        }
        let revision = grant.revision;
        self.authorizations[grant_index].used_by = Some(id.clone());
        self.runs[run_index].adopted_revisions.push(revision);
        self.refresh_run_progress(run_index);
        Ok(())
    }

    /// Exit is an execution fact, never an acceptance decision.
    pub fn observe_exit(&mut self, id: &RunId, exit: RunExit) -> Result<(), TaskError> {
        let index = self.run_index(id)?;
        if self.runs[index].withdrawal.is_some() {
            return Err(TaskError::ConflictingObservation);
        }
        if let Some(previous) = self.runs[index].exit {
            return if previous == exit {
                Ok(())
            } else {
                Err(TaskError::ConflictingObservation)
            };
        }
        self.runs[index].exit = Some(exit);
        self.refresh_run_progress(index);
        Ok(())
    }

    /// Saves formal output against an actually adopted revision, including late output.
    ///
    /// Old revisions/attempts and cancelled or completed tasks retain the report but
    /// cannot be promoted by it. Paused tasks remain paused until explicit resume.
    pub fn submit(
        &mut self,
        id: SubmissionId,
        run_id: &RunId,
        revision: RevisionNumber,
        content: SubmissionContent,
    ) -> Result<(), TaskError> {
        if self
            .submissions
            .iter()
            .any(|submission| submission.id == id)
        {
            return Err(TaskError::DuplicateSubmission);
        }
        let index = self.run_index(run_id)?;
        let run = &self.runs[index];
        if !run.started {
            return Err(TaskError::RunNotStarted);
        }
        if !run.adopted_revisions.contains(&revision) {
            return Err(TaskError::RevisionNotAdopted);
        }
        let promote = self.can_promote(index) && revision == self.current_revision().number;
        self.submissions.push(SubmissionRecord {
            id: id.clone(),
            run_id: run_id.clone(),
            revision,
            content,
        });
        if promote {
            self.review_candidate = Some(id);
            self.progress = TaskStatus::AwaitingReview;
        }
        Ok(())
    }

    /// Records a user/coordinator decision; completion grants no further execution.
    pub fn review(&mut self, decision: ReviewDecision) -> Result<(), TaskError> {
        self.ensure_active()?;
        self.ensure_not_completed()?;
        self.ensure_current(decision.revision)?;
        self.validate_actor(&decision.actor)?;
        if self.reviews.iter().any(|review| review.id == decision.id) {
            return Err(TaskError::DuplicateReview);
        }
        let submission = self
            .submissions
            .iter()
            .find(|submission| submission.id == decision.submission_id)
            .ok_or(TaskError::UnknownSubmission)?;
        if submission.revision != decision.revision {
            return Err(TaskError::StaleRevision);
        }
        if self.review_candidate.as_ref() != Some(&decision.submission_id) {
            return Err(TaskError::SubmissionNotCurrent);
        }
        require_text(&decision.rationale, TextField::ReviewRationale)?;
        self.validate_assessments(&decision)?;
        if decision.outcome == ReviewOutcome::Accepted
            && (submission.content.outcome() == SubmissionOutcome::Blocked
                || !submission.content.remaining_work().is_empty())
        {
            let has_external_evidence = decision.assessments.iter().any(|assessment| {
                assessment.evidence.iter().any(|evidence| {
                    matches!(
                        evidence.source,
                        EvidenceSource::UserConfirmation | EvidenceSource::LabObservation
                    )
                })
            });
            if !has_external_evidence {
                return Err(TaskError::IncompleteAcceptance);
            }
        }
        match decision.outcome {
            ReviewOutcome::Accepted => {
                self.acceptance = Some(decision.id.clone());
                self.progress = TaskStatus::Completed;
            }
            ReviewOutcome::NeedsEvidence => self.progress = TaskStatus::AwaitingReview,
            ReviewOutcome::Rework => {
                self.runs
                    .last_mut()
                    .expect("a reviewed task has a run")
                    .review_closed = true;
                self.review_candidate = None;
                self.progress = TaskStatus::AwaitingAuthorization;
            }
        }
        self.reviews.push(decision);
        Ok(())
    }

    pub fn reopen(
        &mut self,
        actor: DecisionActor,
        destination: ReopenDestination,
        reason: impl Into<String>,
    ) -> Result<(), TaskError> {
        self.ensure_active()?;
        self.validate_actor(&actor)?;
        let acceptance = self.acceptance.as_ref().ok_or(TaskError::NotCompleted)?;
        let reason = reason.into();
        require_text(&reason, TextField::ReopenReason)?;
        let record = ReopenRecord {
            previous_acceptance: acceptance.clone(),
            actor,
            destination,
            reason,
        };
        self.acceptance = None;
        self.progress = match destination {
            ReopenDestination::Review => TaskStatus::AwaitingReview,
            ReopenDestination::Rework => {
                self.runs
                    .last_mut()
                    .expect("an accepted task has a run")
                    .review_closed = true;
                self.review_candidate = None;
                TaskStatus::AwaitingAuthorization
            }
        };
        self.reopenings.push(record);
        Ok(())
    }

    pub fn pause(&mut self, reason: impl Into<String>) -> Result<(), TaskError> {
        self.ensure_not_cancelled()?;
        self.ensure_not_completed()?;
        if self.control == TaskControl::Paused {
            return Err(TaskError::AlreadyPaused);
        }
        let reason = reason.into();
        require_text(&reason, TextField::ControlReason)?;
        self.control = TaskControl::Paused;
        self.control_history.push(ControlRecord {
            action: ControlAction::Pause,
            reason: Some(reason),
        });
        Ok(())
    }

    pub fn resume(&mut self) -> Result<(), TaskError> {
        self.ensure_not_cancelled()?;
        if self.control != TaskControl::Paused {
            return Err(TaskError::NotPaused);
        }
        self.control = TaskControl::Active;
        self.control_history.push(ControlRecord {
            action: ControlAction::Resume,
            reason: None,
        });
        Ok(())
    }

    pub fn cancel(&mut self, reason: impl Into<String>) -> Result<(), TaskError> {
        self.ensure_not_cancelled()?;
        self.ensure_not_completed()?;
        let reason = reason.into();
        require_text(&reason, TextField::ControlReason)?;
        self.control = TaskControl::Cancelled;
        self.control_history.push(ControlRecord {
            action: ControlAction::Cancel,
            reason: Some(reason),
        });
        Ok(())
    }

    fn run_index(&self, id: &RunId) -> Result<usize, TaskError> {
        self.runs
            .iter()
            .position(|run| &run.id == id)
            .ok_or(TaskError::UnknownRun)
    }

    fn authorization_index(&self, id: &AuthorizationId) -> Result<usize, TaskError> {
        self.authorizations
            .iter()
            .position(|grant| &grant.id == id)
            .ok_or(TaskError::UnknownAuthorization)
    }

    fn ensure_current(&self, revision: RevisionNumber) -> Result<(), TaskError> {
        if revision != self.current_revision().number {
            return Err(TaskError::StaleRevision);
        }
        Ok(())
    }

    fn ensure_not_cancelled(&self) -> Result<(), TaskError> {
        if self.control == TaskControl::Cancelled {
            return Err(TaskError::Cancelled);
        }
        Ok(())
    }

    fn ensure_not_completed(&self) -> Result<(), TaskError> {
        if self.acceptance.is_some() {
            return Err(TaskError::Completed);
        }
        Ok(())
    }

    fn ensure_active(&self) -> Result<(), TaskError> {
        self.ensure_not_cancelled()?;
        if self.control == TaskControl::Paused {
            return Err(TaskError::Paused);
        }
        Ok(())
    }

    fn validate_actor(&self, actor: &DecisionActor) -> Result<(), TaskError> {
        match actor {
            DecisionActor::User => Ok(()),
            DecisionActor::Coordinator(instance) if self.coordinator.as_ref() == Some(instance) => {
                Ok(())
            }
            DecisionActor::Coordinator(_) => Err(TaskError::ActorNotAllowed),
        }
    }

    fn can_promote(&self, run_index: usize) -> bool {
        self.control != TaskControl::Cancelled
            && self.acceptance.is_none()
            && run_index + 1 == self.runs.len()
            && !self.runs[run_index].review_closed
            && self.runs[run_index].withdrawal.is_none()
            && self.runs[run_index].revision_for_progress() == self.current_revision().number
    }

    fn refresh_run_progress(&mut self, index: usize) {
        if self.can_promote(index) && self.review_candidate.is_none() {
            let run = &self.runs[index];
            self.progress = if run.exit.is_some() {
                TaskStatus::NeedsAttention
            } else if run.started {
                TaskStatus::Running
            } else {
                TaskStatus::PendingExecution
            };
        }
    }

    fn validate_assessments(&self, decision: &ReviewDecision) -> Result<(), TaskError> {
        let count = self
            .current_revision()
            .requirements
            .acceptance_criteria
            .len();
        let mut seen = vec![false; count];
        for assessment in &decision.assessments {
            let slot = seen
                .get_mut(assessment.criterion_index)
                .ok_or(TaskError::UnknownCriterion)?;
            if *slot {
                return Err(TaskError::DuplicateCriterion);
            }
            *slot = true;
            if assessment.evidence.is_empty() {
                return Err(TaskError::MissingEvidence);
            }
            for evidence in &assessment.evidence {
                require_text(&evidence.detail, TextField::Evidence)?;
            }
        }
        if decision.outcome == ReviewOutcome::Accepted
            && (seen.contains(&false)
                || decision
                    .assessments
                    .iter()
                    .any(|assessment| assessment.verdict != CriterionVerdict::Satisfied))
        {
            return Err(TaskError::IncompleteAcceptance);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "tests/task.rs"]
mod tests;
