use std::fmt;

use prismlab_domain::*;
use serde::{Deserialize, Serialize};

use crate::ApplicationError;

/// Storage/input DTO; construction is validated by `TaskRequirements::new`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Requirements {
    pub goal: String,
    pub work_scope: String,
    pub deliverables: Vec<String>,
    pub acceptance_criteria: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fine_rules: Option<crate::FineToolRules>,
}

impl Requirements {
    pub(crate) fn domain(&self) -> Result<TaskRequirements, ApplicationError> {
        if let Some(rules) = &self.fine_rules {
            rules.validate()?;
        }
        Ok(TaskRequirements::new(
            self.goal.clone(),
            self.work_scope.clone(),
            self.deliverables.clone(),
            self.acceptance_criteria.clone(),
        )?)
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Submission {
    pub id: String,
    pub summary: String,
    pub artifacts: Vec<String>,
    pub checks: Vec<String>,
    pub remaining_work: Vec<String>,
    /// Absent in records written before outcomes existed, and when completed.
    #[serde(default, skip_serializing_if = "ReportedOutcome::is_completed")]
    pub outcome: ReportedOutcome,
}

/// Stored form of [`SubmissionOutcome`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportedOutcome {
    #[default]
    Completed,
    Blocked,
    NoChange,
}

impl ReportedOutcome {
    pub fn is_completed(&self) -> bool {
        *self == Self::Completed
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "completed" => Some(Self::Completed),
            "blocked" => Some(Self::Blocked),
            "no_change" => Some(Self::NoChange),
            _ => None,
        }
    }

    pub fn domain(self) -> SubmissionOutcome {
        match self {
            Self::Completed => SubmissionOutcome::Completed,
            Self::Blocked => SubmissionOutcome::Blocked,
            Self::NoChange => SubmissionOutcome::NoChange,
        }
    }

    pub fn of(outcome: SubmissionOutcome) -> Self {
        match outcome {
            SubmissionOutcome::Completed => Self::Completed,
            SubmissionOutcome::Blocked => Self::Blocked,
            SubmissionOutcome::NoChange => Self::NoChange,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Blocked => "blocked",
            Self::NoChange => "no_change",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    NewRun,
    ExistingRun(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Exit {
    Succeeded,
    Failed,
    Interrupted,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FactKind {
    Delivery,
    Started,
    Adoption {
        authorization: String,
    },
    Exited(Exit),
    Submitted(Submission),
    /// A selected native observation (e.g. turn completed), with no implicit
    /// Task transition. Adapters must omit credentials and unneeded raw output.
    Observation {
        category: String,
        detail: String,
    },
}

/// The trusted adapter/instance binding is checked independently of this claim.
/// `revision` is the reported input revision, never the current task pointer.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fact {
    pub run_id: String,
    pub revision: u32,
    pub instance_id: String,
    pub kind: FactKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    Satisfied,
    NotSatisfied,
    Uncertain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    ExecutorReport,
    LabObservation,
    UserConfirmation,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assessment {
    pub criterion_index: usize,
    pub verdict: Verdict,
    pub evidence: Vec<(Source, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReviewResult {
    Accepted,
    NeedsEvidence,
    Rework,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    pub id: String,
    pub submission_id: String,
    pub revision: u32,
    pub outcome: ReviewResult,
    pub rationale: String,
    pub assessments: Vec<Assessment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReopenTo {
    Review,
    Rework,
}

/// In-process command data, not a permanent external JSON schema.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Command {
    Create {
        coordinator: Option<String>,
        requirements: Requirements,
    },
    Authorize {
        authorization: String,
        revision: u32,
        instance: String,
        target: Target,
    },
    Dispatch {
        run: String,
        authorization: String,
        /// `None` is the initial attempt; retries name the preceding ended Run.
        retry: Option<(String, String)>,
    },
    /// Application-validated withdrawal of an unused governed new-Run grant.
    /// command_id must equal its containing CommandRequest identity.
    RevokeAuthorization {
        authorization: String,
        command_id: String,
        reason: String,
    },
    Revise {
        revision: u32,
        requirements: Requirements,
        reason: String,
    },
    Pause {
        reason: String,
    },
    Resume,
    Cancel {
        reason: String,
    },
    Review(Review),
    Reopen {
        destination: ReopenTo,
        reason: String,
    },
    /// Trusted host-generated replay step; unavailable through execute().
    ReopenBound {
        destination: ReopenTo,
        reason: String,
        command_id: String,
        coordinator: Option<String>,
    },
    /// Trusted host-generated replay step after native/write boundary checks.
    Handoff {
        command_id: String,
        coordinator: Option<String>,
        reason: String,
    },
    /// Host-only coordinator change preserving existing execution facts.
    RebindCoordinator {
        command_id: String,
        coordinator: Option<String>,
        reason: String,
    },
    /// Host-checked withdrawal of exactly one never-started Run.
    WithdrawRun {
        run: String,
        command_id: String,
        reason: String,
        at_ms: u64,
    },
    RecordFact(Fact),
    /// Explicitly retry a previously retained fact after its prerequisites arrive.
    ReconcileFact {
        inbox_id: String,
    },
}

impl Command {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Create { .. } => "create",
            Self::Authorize { .. } => "authorize",
            Self::Dispatch { .. } => "dispatch",
            Self::RevokeAuthorization { .. } => "revoke_authorization",
            Self::Revise { .. } => "revise",
            Self::Pause { .. } => "pause",
            Self::Resume => "resume",
            Self::Cancel { .. } => "cancel",
            Self::Review(_) => "review",
            Self::Reopen { .. } => "reopen",
            Self::ReopenBound { .. } => "reopen",
            Self::Handoff { .. } => "coordinator_handoff",
            Self::RebindCoordinator { .. } => "coordinator_rebind",
            Self::WithdrawRun { .. } => "run_withdrawal",
            Self::RecordFact(_) => "fact",
            Self::ReconcileFact { .. } => "reconcile_fact",
        }
    }
}

/// Identity asserted only by the mandatory trusted policy implementation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    User,
    /// Project-level coordinator eligibility established by the trusted host.
    /// This permits creating bound tasks; a plain instance cannot self-assign it.
    Coordinator {
        instance: String,
    },
    Instance {
        instance: String,
    },
    /// Exact authenticated adapter channel; ordinary instances cannot assert it.
    Runtime {
        task: String,
        run: String,
        instance: String,
    },
    /// Exact owned native conversation channel, independent of a source Task/Run.
    /// This role only acknowledges explicitly routed coordinator feedback.
    SessionRuntime {
        session: String,
        attempt: String,
        instance: String,
    },
    Dispatcher,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Principal {
    pub project: String,
    pub subject: String,
    pub role: Role,
}

impl Principal {
    pub(crate) fn actor(&self) -> Result<DecisionActor, ApplicationError> {
        match &self.role {
            Role::User => Ok(DecisionActor::User),
            Role::Instance { instance } | Role::Coordinator { instance } => Ok(
                DecisionActor::Coordinator(InstanceId::new(instance.clone())?),
            ),
            _ => Err(ApplicationError::Forbidden),
        }
    }
}

// User text, result contents and credentials are never emitted by derived Debug.
macro_rules! redacted_debug {
    ($($ty:ty),+ $(,)?) => {$ (
        impl fmt::Debug for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($ty), "(<redacted>)"))
            }
        }
    )+};
}
redacted_debug!(
    Requirements,
    Submission,
    FactKind,
    Fact,
    Assessment,
    Review,
    Command,
    Principal
);

pub(crate) fn revision(value: u32) -> Result<RevisionNumber, ApplicationError> {
    RevisionNumber::new(value).map_err(|_| ApplicationError::InvalidInput)
}

/// Replay deliberately calls the same domain methods as live operations.
pub(crate) fn apply(
    task: &mut Task,
    command: &Command,
    actor: &Principal,
) -> Result<(), ApplicationError> {
    match command {
        Command::Create { .. } | Command::ReconcileFact { .. } => {
            return Err(ApplicationError::CorruptStore);
        }
        Command::Authorize {
            authorization,
            revision: rev,
            instance,
            target,
        } => {
            task.authorize_execution(
                AuthorizationId::new(authorization.clone())?,
                revision(*rev)?,
                InstanceId::new(instance.clone())?,
                match target {
                    Target::NewRun => ExecutionTarget::NewRun,
                    Target::ExistingRun(run) => {
                        ExecutionTarget::ExistingRun(RunId::new(run.clone())?)
                    }
                },
            )?;
        }
        Command::Dispatch {
            run,
            authorization,
            retry,
        } => {
            task.dispatch(
                RunId::new(run.clone())?,
                &AuthorizationId::new(authorization.clone())?,
                match retry {
                    None => RunReason::Initial,
                    Some((after, reason)) => RunReason::Retry {
                        after: RunId::new(after.clone())?,
                        reason: reason.clone(),
                    },
                },
            )?;
        }
        Command::RevokeAuthorization {
            authorization,
            command_id,
            reason,
        } => {
            task.revoke_unused_authorization(
                &AuthorizationId::new(authorization.clone())?,
                command_id.clone(),
                actor.actor()?,
                reason.clone(),
            )?;
        }
        Command::Revise {
            revision: rev,
            requirements,
            reason,
        } => {
            task.revise(revision(*rev)?, requirements.domain()?, reason.clone())?;
        }
        Command::Pause { reason } => task.pause(reason.clone())?,
        Command::Resume => task.resume()?,
        Command::Cancel { reason } => task.cancel(reason.clone())?,
        Command::Review(review) => task.review(ReviewDecision {
            id: ReviewId::new(review.id.clone())?,
            submission_id: SubmissionId::new(review.submission_id.clone())?,
            revision: revision(review.revision)?,
            actor: actor.actor()?,
            outcome: match review.outcome {
                ReviewResult::Accepted => ReviewOutcome::Accepted,
                ReviewResult::NeedsEvidence => ReviewOutcome::NeedsEvidence,
                ReviewResult::Rework => ReviewOutcome::Rework,
            },
            rationale: review.rationale.clone(),
            assessments: review
                .assessments
                .iter()
                .map(|assessment| CriterionAssessment {
                    criterion_index: assessment.criterion_index,
                    verdict: match assessment.verdict {
                        Verdict::Satisfied => CriterionVerdict::Satisfied,
                        Verdict::NotSatisfied => CriterionVerdict::NotSatisfied,
                        Verdict::Uncertain => CriterionVerdict::Uncertain,
                    },
                    evidence: assessment
                        .evidence
                        .iter()
                        .map(|(source, detail)| Evidence {
                            source: match source {
                                Source::ExecutorReport => EvidenceSource::ExecutorReport,
                                Source::LabObservation => EvidenceSource::LabObservation,
                                Source::UserConfirmation => EvidenceSource::UserConfirmation,
                            },
                            detail: detail.clone(),
                        })
                        .collect(),
                })
                .collect(),
        })?,
        Command::Reopen {
            destination,
            reason,
        } => task.reopen(
            actor.actor()?,
            match destination {
                ReopenTo::Review => ReopenDestination::Review,
                ReopenTo::Rework => ReopenDestination::Rework,
            },
            reason.clone(),
        )?,
        Command::ReopenBound {
            destination,
            reason,
            command_id,
            coordinator,
        } => task.reopen_bound(
            actor.actor()?,
            match destination {
                ReopenTo::Review => ReopenDestination::Review,
                ReopenTo::Rework => ReopenDestination::Rework,
            },
            reason.clone(),
            command_id.clone(),
            coordinator.clone().map(InstanceId::new).transpose()?,
        )?,
        Command::Handoff {
            command_id,
            coordinator,
            reason,
        } => task.handoff_unstarted(
            command_id.clone(),
            coordinator.clone().map(InstanceId::new).transpose()?,
            reason.clone(),
        )?,
        Command::RebindCoordinator {
            command_id,
            coordinator,
            reason,
        } => task.rebind_coordinator(
            command_id.clone(),
            coordinator.clone().map(InstanceId::new).transpose()?,
            reason.clone(),
        )?,
        Command::WithdrawRun {
            run,
            command_id,
            reason,
            at_ms,
        } => task.withdraw_unstarted_run(
            &RunId::new(run.clone())?,
            command_id.clone(),
            actor.actor()?,
            reason.clone(),
            *at_ms,
        )?,
        Command::RecordFact(fact) => apply_fact(task, fact)?,
    }
    Ok(())
}

fn apply_fact(task: &mut Task, fact: &Fact) -> Result<(), ApplicationError> {
    let run_id = RunId::new(fact.run_id.clone())?;
    let rev = revision(fact.revision)?;
    let instance = InstanceId::new(fact.instance_id.clone())?;
    let run = task
        .runs()
        .iter()
        .find(|run| run.id == run_id)
        .ok_or(ApplicationError::Domain(TaskError::UnknownRun))?;
    if run.instance_id != instance {
        return Err(ApplicationError::BindingMismatch);
    }
    match &fact.kind {
        FactKind::Adoption { authorization } => {
            let grant = task
                .authorizations()
                .iter()
                .find(|grant| grant.id.as_str() == authorization)
                .ok_or(ApplicationError::Domain(TaskError::UnknownAuthorization))?;
            if grant.revision != rev || grant.instance_id != instance {
                return Err(ApplicationError::BindingMismatch);
            }
            task.observe_revision_adoption(&run_id, &grant.id.clone())?;
        }
        FactKind::Submitted(content) => task.submit(
            SubmissionId::new(content.id.clone())?,
            &run_id,
            rev,
            SubmissionContent::new(
                content.summary.clone(),
                content.artifacts.clone(),
                content.checks.clone(),
                content.remaining_work.clone(),
            )?
            .with_outcome(content.outcome.domain()),
        )?,
        other => {
            if run.dispatched_revision != rev {
                return Err(ApplicationError::BindingMismatch);
            }
            match other {
                FactKind::Delivery => task.observe_delivery(&run_id)?,
                FactKind::Started => task.observe_start(&run_id)?,
                FactKind::Exited(exit) => task.observe_exit(
                    &run_id,
                    match exit {
                        Exit::Succeeded => RunExit::Succeeded,
                        Exit::Failed => RunExit::Failed,
                        Exit::Interrupted => RunExit::Interrupted,
                    },
                )?,
                FactKind::Observation { category, detail } => {
                    if category.trim().is_empty() || detail.trim().is_empty() {
                        return Err(ApplicationError::InvalidInput);
                    }
                }
                _ => unreachable!("handled above"),
            }
        }
    }
    Ok(())
}
