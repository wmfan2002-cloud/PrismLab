use prismlab_application::{
    Command, ReopenTo, Requirements, SessionAttemptKind, SessionAttemptState, SessionRecord,
    SessionRunBinding, TaskView,
};
use prismlab_domain::{
    CriterionVerdict, DecisionActor, EvidenceSource, ReviewOutcome, RunExit, Task, TaskControl,
    TaskId, TaskRequirements, TaskRevision, TaskStatus,
};
use serde::{Deserialize, Serialize};

use crate::error::ApiError;

pub(crate) fn recovery_display_text(
    message: &prismlab_collaboration::ChatMessage,
) -> Option<&'static str> {
    let recovery = message.author == prismlab_collaboration::MessageAuthor::Lab
        && message.kind == prismlab_collaboration::MessageKind::Status
        && message.id.ends_with("-handoff");
    if !recovery {
        return None;
    }
    Some(match message.text.as_str() {
        "已恢复原会话，可直接继续对话。" => "已恢复原会话，可直接继续对话。",
        "原运行已结束，记录已保留。" => "原运行已结束，记录已保留。",
        _ => "已恢复原会话（历史记录已保留）",
    })
}

const MAX_TEXT: usize = 16 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct InputRequirements {
    goal: String,
    work_scope: String,
    deliverables: Vec<String>,
    acceptance_criteria: Vec<String>,
    #[serde(default)]
    fine_rules: Option<prismlab_application::FineToolRules>,
}

impl InputRequirements {
    fn into_requirements(self) -> Result<Requirements, ApiError> {
        let valid_list = |items: &[String]| {
            !items.is_empty() && items.len() <= 100 && items.iter().all(|item| text_valid(item))
        };
        if !text_valid(&self.goal)
            || !text_valid(&self.work_scope)
            || !valid_list(&self.deliverables)
            || !valid_list(&self.acceptance_criteria)
        {
            return Err(ApiError::requirements());
        }
        Ok(Requirements {
            goal: self.goal,
            work_scope: self.work_scope,
            deliverables: self.deliverables,
            acceptance_criteria: self.acceptance_criteria,
            fine_rules: self.fine_rules,
        })
    }
}

pub(crate) fn text_valid(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= MAX_TEXT
}

pub(crate) fn identity(value: &str) -> Result<TaskId, ApiError> {
    if value.len() > 512 {
        return Err(ApiError::invalid());
    }
    TaskId::new(value).map_err(|_| ApiError::invalid())
}

pub(crate) fn decimal(value: &str) -> Result<u64, ApiError> {
    if value.is_empty()
        || !value.bytes().all(|byte| byte.is_ascii_digit())
        || (value.len() > 1 && value.starts_with('0'))
    {
        return Err(ApiError::invalid());
    }
    value.parse().map_err(|_| ApiError::invalid())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateRequest {
    pub command_id: String,
    pub task_id: String,
    pub requirements: InputRequirements,
    #[serde(default)]
    pub rule_ref: Option<prismlab_application::DispatchRuleRef>,
    #[serde(default)]
    pub rule_exception: bool,
}

impl CreateRequest {
    pub fn into_command(self) -> Result<prismlab_application::CommandRequest, ApiError> {
        identity(&self.command_id)?;
        Ok(prismlab_application::CommandRequest {
            id: self.command_id,
            task_id: identity(&self.task_id)?,
            expected_version: Some(0),
            command: Command::Create {
                coordinator: None,
                requirements: self.requirements.into_requirements()?,
            },
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DecisionRequest {
    pub command_id: String,
    pub expected_version: String,
    pub action: Action,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Action {
    Revise {
        expected_revision: u32,
        reason: String,
        requirements: InputRequirements,
    },
    Pause {
        reason: String,
    },
    Resume {},
    Cancel {
        reason: String,
    },
    Reopen {
        destination: Destination,
        reason: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Destination {
    Review,
    Rework,
}

impl DecisionRequest {
    pub fn into_command(
        self,
        task_id: TaskId,
    ) -> Result<prismlab_application::CommandRequest, ApiError> {
        identity(&self.command_id)?;
        let reason_valid = match &self.action {
            Action::Revise { reason, .. }
            | Action::Pause { reason }
            | Action::Cancel { reason }
            | Action::Reopen { reason, .. } => text_valid(reason),
            Action::Resume {} => true,
        };
        if !reason_valid {
            return Err(ApiError::invalid());
        }
        let command = match self.action {
            Action::Revise {
                expected_revision,
                reason,
                requirements,
            } => {
                if expected_revision == 0 {
                    return Err(ApiError::invalid());
                }
                Command::Revise {
                    revision: expected_revision,
                    requirements: requirements.into_requirements()?,
                    reason,
                }
            }
            Action::Pause { reason } => Command::Pause { reason },
            Action::Resume {} => Command::Resume,
            Action::Cancel { reason } => Command::Cancel { reason },
            Action::Reopen {
                destination,
                reason,
            } => Command::Reopen {
                destination: match destination {
                    Destination::Review => ReopenTo::Review,
                    Destination::Rework => ReopenTo::Rework,
                },
                reason,
            },
        };
        Ok(prismlab_application::CommandRequest {
            id: self.command_id,
            task_id,
            expected_version: Some(decimal(&self.expected_version)?),
            command,
        })
    }
}

#[derive(Serialize)]
pub(crate) struct Revision {
    number: u32,
    requirements: Requirements,
    reason: Option<String>,
}

fn requirements(value: &TaskRequirements) -> Requirements {
    Requirements {
        goal: value.goal().into(),
        work_scope: value.work_scope().into(),
        deliverables: value.deliverables().to_vec(),
        acceptance_criteria: value.acceptance_criteria().to_vec(),
        fine_rules: None,
    }
}

impl From<&TaskRevision> for Revision {
    fn from(value: &TaskRevision) -> Self {
        Self {
            number: value.number.get(),
            requirements: requirements(&value.requirements),
            reason: value.reason.clone(),
        }
    }
}

#[derive(Serialize)]
pub(crate) struct TaskSummary {
    id: String,
    project_id: String,
    coordinator_id: Option<String>,
    version: String,
    status: &'static str,
    control: &'static str,
    current_revision: Revision,
    run_count: usize,
    submission_count: usize,
    available_actions: Vec<&'static str>,
}

fn available_actions(task: &Task) -> Vec<&'static str> {
    if task.control() == TaskControl::Cancelled {
        return vec![];
    }
    if task.current_acceptance().is_some() {
        return if task.control() == TaskControl::Active {
            vec!["reopen"]
        } else {
            vec!["resume"]
        };
    }
    match task.control() {
        TaskControl::Active => vec!["revise", "pause", "cancel"],
        TaskControl::Paused => vec!["revise", "resume", "cancel"],
        TaskControl::Cancelled => vec![],
    }
}

impl From<&TaskView> for TaskSummary {
    fn from(value: &TaskView) -> Self {
        let task = &value.task;
        Self {
            id: task.id().as_str().into(),
            project_id: task.project_id().as_str().into(),
            coordinator_id: task.coordinator().map(|id| id.as_str().into()),
            version: value.version.to_string(),
            status: match task.status() {
                TaskStatus::AwaitingAuthorization => "awaiting_authorization",
                TaskStatus::PendingExecution => "pending_execution",
                TaskStatus::Running => "running",
                TaskStatus::AwaitingReview => "awaiting_review",
                TaskStatus::Completed => "completed",
                TaskStatus::NeedsAttention => "needs_attention",
                TaskStatus::Paused => "paused",
                TaskStatus::Cancelled => "cancelled",
            },
            control: match task.control() {
                TaskControl::Active => "active",
                TaskControl::Paused => "paused",
                TaskControl::Cancelled => "cancelled",
            },
            current_revision: task.current_revision().into(),
            run_count: task.runs().len(),
            submission_count: task.submissions().len(),
            available_actions: available_actions(task),
        }
    }
}

#[derive(Serialize)]
struct Run {
    usage_price: Option<prismlab_collaboration::FrozenRunUsagePrice>,
    tool_evidence: Option<prismlab_collaboration::RunToolEvidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resource_routing: Option<prismlab_collaboration::RunResourceRoutingView>,
    startup_failure: Option<prismlab_collaboration::SessionStartupFailure>,
    fine_rule_grants: Vec<prismlab_application::FineRuleGrant>,
    reason: RunReason,
    dispatch_selection: Option<prismlab_application::DispatchSelection>,
    side_effect_checks: Vec<prismlab_application::RunSideEffectCheck>,
    coordinator_id: Option<String>,
    withdrawal: Option<serde_json::Value>,
    #[serde(flatten)]
    customization: prismlab_application::RunCustomization,
    id: String,
    instance_id: String,
    dispatched_revision: u32,
    adopted_revisions: Vec<u32>,
    authorized_revisions: Vec<u32>,
    pending_revision_authorizations: Vec<u32>,
    delivered_revisions: Vec<u32>,
    delivered: bool,
    started: bool,
    exit: Option<&'static str>,
    review_closed: bool,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum RunReason {
    Initial,
    Retry { after: String, reason: String },
}

impl From<&prismlab_domain::RunReason> for RunReason {
    fn from(value: &prismlab_domain::RunReason) -> Self {
        match value {
            prismlab_domain::RunReason::Initial => Self::Initial,
            prismlab_domain::RunReason::Retry { after, reason } => Self::Retry {
                after: after.as_str().into(),
                reason: reason.clone(),
            },
        }
    }
}

#[derive(Serialize)]
struct GovernedAuthorization {
    authorization_id: String,
    revision: u32,
    consumed_by: Option<String>,
    revoked: Option<serde_json::Value>,
    selection: prismlab_application::DispatchSelection,
}

#[derive(Serialize)]
struct Submission {
    id: String,
    run_id: String,
    revision: u32,
    summary: String,
    artifacts: Vec<String>,
    checks: Vec<String>,
    remaining_work: Vec<String>,
    outcome: &'static str,
}

#[derive(Serialize)]
pub(crate) struct TaskDetail {
    coordinator_history: Vec<serde_json::Value>,
    customization: Option<prismlab_application::TaskCustomization>,
    execution_policy: prismlab_application::TaskExecutionPolicyView,
    governed_authorizations: Vec<GovernedAuthorization>,
    #[serde(flatten)]
    summary: TaskSummary,
    revisions: Vec<Revision>,
    runs: Vec<Run>,
    submissions: Vec<Submission>,
    execution_actions: Vec<&'static str>,
    current_review_candidate_id: Option<String>,
    current_acceptance_id: Option<String>,
    reviews: Vec<ReviewDetail>,
}

#[derive(Serialize)]
struct ReviewDetail {
    id: String,
    submission_id: String,
    revision: u32,
    actor: ReviewActor,
    outcome: &'static str,
    rationale: String,
    assessments: Vec<AssessmentDetail>,
}

#[derive(Serialize)]
struct ReviewActor {
    kind: &'static str,
    instance_id: Option<String>,
}

#[derive(Serialize)]
struct AssessmentDetail {
    criterion_index: usize,
    verdict: &'static str,
    evidence: Vec<EvidenceDetail>,
}

#[derive(Serialize)]
struct EvidenceDetail {
    source: &'static str,
    detail: String,
}

fn execution_actions(task: &Task) -> Vec<&'static str> {
    if task.control() != TaskControl::Active || task.current_acceptance().is_some() {
        return vec![];
    }
    if task.current_review_candidate().is_some() {
        return vec!["review"];
    }
    if task.runs().iter().any(|run| {
        run.is_live()
            && !run.review_closed
            && run.revision_for_progress() < task.current_revision().number
            && !task.authorizations().iter().any(|grant| {
                grant.revision == task.current_revision().number
                    && grant.used_by.is_none()
                    && grant.revoked.is_none()
                    && grant.target == prismlab_domain::ExecutionTarget::ExistingRun(run.id.clone())
            })
    }) {
        vec!["deliver_revision"]
    } else if task.runs().iter().all(|run| !run.is_live()) {
        vec!["dispatch"]
    } else {
        vec![]
    }
}

impl From<&TaskView> for TaskDetail {
    fn from(value: &TaskView) -> Self {
        Self {
            coordinator_history:value.task.coordinator_history().iter().map(|h|serde_json::json!({"command_id":h.command_id,"from_instance_id":h.from.as_ref().map(|i|i.as_str()),"to_instance_id":h.to.as_ref().map(|i|i.as_str()),"reason":h.reason})).collect(),
            customization: None,
            execution_policy: prismlab_application::TaskExecutionPolicyView {
                policy: None,
                used_retries: 0,
                remaining_retries: 0,
            },
            governed_authorizations: vec![],
            summary: value.into(),
            execution_actions: execution_actions(&value.task),
            current_review_candidate_id: value
                .task
                .current_review_candidate()
                .map(|submission| submission.id.as_str().into()),
            current_acceptance_id: value
                .task
                .current_acceptance()
                .map(|review| review.id.as_str().into()),
            reviews: value
                .task
                .reviews()
                .iter()
                .map(|review| ReviewDetail {
                    id: review.id.as_str().into(),
                    submission_id: review.submission_id.as_str().into(),
                    revision: review.revision.get(),
                    actor: match &review.actor {
                        DecisionActor::User => ReviewActor {
                            kind: "user",
                            instance_id: None,
                        },
                        DecisionActor::Coordinator(instance) => ReviewActor {
                            kind: "coordinator",
                            instance_id: Some(instance.as_str().into()),
                        },
                    },
                    outcome: match review.outcome {
                        ReviewOutcome::Accepted => "accepted",
                        ReviewOutcome::NeedsEvidence => "needs_evidence",
                        ReviewOutcome::Rework => "rework",
                    },
                    rationale: review.rationale.clone(),
                    assessments: review
                        .assessments
                        .iter()
                        .map(|assessment| AssessmentDetail {
                            criterion_index: assessment.criterion_index,
                            verdict: match assessment.verdict {
                                CriterionVerdict::Satisfied => "satisfied",
                                CriterionVerdict::NotSatisfied => "not_satisfied",
                                CriterionVerdict::Uncertain => "uncertain",
                            },
                            evidence: assessment
                                .evidence
                                .iter()
                                .map(|evidence| EvidenceDetail {
                                    source: match evidence.source {
                                        EvidenceSource::ExecutorReport => "executor_report",
                                        EvidenceSource::LabObservation => "lab_observation",
                                        EvidenceSource::UserConfirmation => "user_confirmation",
                                    },
                                    detail: evidence.detail.clone(),
                                })
                                .collect(),
                        })
                        .collect(),
                })
                .collect(),
            revisions: value.task.revisions().iter().map(Into::into).collect(),
            runs: value
                .task
                .runs()
                .iter()
                .map(|run| Run {
                    usage_price: None,
                    tool_evidence: None,
                    resource_routing: None,
                    startup_failure: None,
                    fine_rule_grants: vec![],
                    reason: (&run.reason).into(),
                    dispatch_selection: None,
                    side_effect_checks: vec![],
                    coordinator_id:run.coordinator.as_ref().map(|c|c.as_str().into()),
                    withdrawal:run.withdrawal.as_ref().map(|w|serde_json::json!({"command_id":w.command_id,"reason":w.reason})),
                    customization: Default::default(),
                    id: run.id.as_str().into(),
                    instance_id: run.instance_id.as_str().into(),
                    dispatched_revision: run.dispatched_revision.get(),
                    adopted_revisions: run
                        .adopted_revisions
                        .iter()
                        .map(|revision| revision.get())
                        .collect(),
                    authorized_revisions: value
                        .task
                        .authorizations()
                        .iter()
                        .filter(|grant| {
                            grant.used_by.as_ref() == Some(&run.id)
                                || grant.target
                                    == prismlab_domain::ExecutionTarget::ExistingRun(run.id.clone())
                        })
                        .map(|grant| grant.revision.get())
                        .collect(),
                    pending_revision_authorizations: value
                        .task
                        .authorizations()
                        .iter()
                        .filter(|grant| {
                            grant.used_by.is_none()
                                && grant.revoked.is_none()
                                && grant.target
                                    == prismlab_domain::ExecutionTarget::ExistingRun(run.id.clone())
                        })
                        .map(|grant| grant.revision.get())
                        .collect(),
                    delivered_revisions: vec![],
                    delivered: run.delivered,
                    started: run.started,
                    exit: run.exit.map(|exit| match exit {
                        RunExit::Succeeded => "succeeded",
                        RunExit::Failed => "failed",
                        RunExit::Interrupted => "interrupted",
                    }),
                    review_closed: run.review_closed,
                })
                .collect(),
            submissions: value
                .task
                .submissions()
                .iter()
                .map(|submission| Submission {
                    id: submission.id.as_str().into(),
                    run_id: submission.run_id.as_str().into(),
                    revision: submission.revision.get(),
                    summary: submission.content.summary().into(),
                    artifacts: submission.content.artifacts().to_vec(),
                    checks: submission.content.checks().to_vec(),
                    remaining_work: submission.content.remaining_work().to_vec(),
                    outcome: prismlab_application::ReportedOutcome::of(submission.content.outcome())
                        .as_str(),
                })
                .collect(),
        }
    }
}

/// Add actual native input acknowledgements without equating authorization,
/// transport writing, and the executor's explicit revision adoption.
pub(crate) fn task_detail(
    owner: &prismlab_collaboration::ProjectController,
    id: &TaskId,
) -> Result<TaskDetail, ApiError> {
    let view = owner.application.task(id)?;
    let mut detail = TaskDetail::from(&view);
    detail.customization = owner.application.task_customization(id)?;
    detail.execution_policy = owner.application.task_execution_policy(id)?;
    for authorization in view.task.authorizations() {
        if let Some(grant) = owner
            .application
            .dispatch_selection_grant(id, authorization.id.as_str())?
        {
            detail.governed_authorizations.push(GovernedAuthorization {
                authorization_id: authorization.id.as_str().into(),
                revision: authorization.revision.get(),
                consumed_by: authorization.used_by.as_ref().map(|run| run.as_str().into()),
                revoked: authorization.revoked.as_ref().map(|revoked| {
                    serde_json::json!({"command_id":revoked.command_id,"reason":revoked.reason})
                }),
                selection: grant.approval.selection,
            });
        }
    }
    for revision in &mut detail.revisions {
        revision.requirements.fine_rules =
            Some(owner.application.task_fine_rules(id, revision.number)?);
    }
    detail.summary.current_revision.requirements.fine_rules = Some(
        owner
            .application
            .task_fine_rules(id, detail.summary.current_revision.number)?,
    );
    let state = owner.state()?;
    for run in &mut detail.runs {
        run.usage_price = owner.conversation.run_usage_price(id.as_str(), &run.id)?;
        run.tool_evidence = owner.conversation.run_tool_evidence(id.as_str(), &run.id)?;
        run.resource_routing = owner.run_resource_routing(id.as_str(), &run.id)?;
        run.startup_failure = startup_failure(&state, run.tool_evidence.as_ref());
        run.customization = owner.application.run_customization(id, &run.id)?;
        run.dispatch_selection = owner
            .application
            .run_dispatch_selection(id, &run.id)?
            .map(|grant| grant.approval.selection);
        run.side_effect_checks = owner.application.run_side_effect_checks(id, &run.id)?;
        for authorization in view.task.authorizations().iter().filter(|grant| grant.used_by.as_ref().is_some_and(|id| id.as_str() == run.id) || matches!(&grant.target, prismlab_domain::ExecutionTarget::ExistingRun(id) if id.as_str() == run.id)) {
            if let Some(grant) = owner.application.fine_rule_grant(id, authorization.id.as_str())? { run.fine_rule_grants.push(grant); }
        }
    }
    if detail.runs.is_empty() {
        return Ok(detail);
    }
    let mut after = None;
    loop {
        let page = owner.application.outbox_page(
            prismlab_application::DeliveryState::Confirmed,
            after,
            256,
        )?;
        after = page.next_after;
        for record in page.items {
            if record.message.task != id.as_str()
                || !matches!(
                    record.message.kind,
                    prismlab_application::MessageKind::Execute
                        | prismlab_application::MessageKind::AdoptRevision
                )
            {
                continue;
            }
            if let Some(run) = detail
                .runs
                .iter_mut()
                .find(|run| run.id == record.message.run)
            {
                run.delivered_revisions.push(record.message.revision);
            }
        }
        if after.is_none() {
            break;
        }
    }
    for run in &mut detail.runs {
        run.authorized_revisions.sort_unstable();
        run.authorized_revisions.dedup();
        run.delivered_revisions.sort_unstable();
        run.delivered_revisions.dedup();
    }
    Ok(detail)
}

#[derive(Serialize)]
pub(crate) struct CommandResponse {
    pub command_id: String,
    pub committed_version: String,
    pub task: TaskDetail,
}

#[derive(Serialize)]
pub(crate) struct Page<T> {
    pub items: Vec<T>,
    pub next_after: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Audit {
    pub sequence: String,
    pub command_id: String,
    pub operation: String,
    pub version: String,
}

#[derive(Serialize)]
pub(crate) struct SessionSummary {
    session_id: String,
    version: String,
    instance_id: String,
    runtime: String,
    runtime_version: String,
    native_confirmed: bool,
    attempt_count: usize,
    current_attempt: Attempt,
}

#[derive(Serialize)]
struct Attempt {
    id: String,
    kind: &'static str,
    state: &'static str,
    run_binding: Option<SessionRunBinding>,
    /// CONFIG DESIGN §6.2; `null` for attempts launched before observations.
    observation: Option<ObservationView>,
    startup_failure: Option<prismlab_collaboration::SessionStartupFailure>,
}

/// Read-only launch observation of one attempt: identifiers, labels and the
/// endpoint host only, never a URL, key or configuration value.
#[derive(Serialize)]
struct ObservationView {
    source_kind: String,
    attribution: prismlab_collaboration::ChannelAttribution,
    runtime_version: String,
    resumed: bool,
    channel_id: Option<String>,
    channel_version: Option<String>,
    channel_label: Option<String>,
    provider_label: Option<String>,
    protocol: Option<String>,
    base_host: Option<String>,
    channel_model: Option<String>,
    requested_model: Option<String>,
    requested_effort: Option<String>,
    requested_provider: Option<String>,
    confirmed: bool,
    observed_model: Option<String>,
    observed_effort: Option<String>,
    observed_provider: Option<String>,
    observed_at_ms: Option<u64>,
    confirmed_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    header_capture: Option<prismlab_host::NativeHeaderObservation>,
}

impl From<prismlab_collaboration::AttemptObservation> for ObservationView {
    fn from(value: prismlab_collaboration::AttemptObservation) -> Self {
        let launch = value.launch;
        Self {
            source_kind: launch.source_kind,
            attribution: launch.attribution,
            runtime_version: value.runtime_version,
            resumed: value.resumed,
            channel_id: launch.channel_id,
            channel_version: launch.channel_version.map(|version| version.to_string()),
            channel_label: launch.channel_label,
            provider_label: launch.provider_label,
            protocol: launch.protocol,
            base_host: launch.base_host,
            channel_model: launch.channel_model,
            requested_model: launch.requested_model,
            requested_effort: launch.requested_effort,
            requested_provider: launch.requested_provider,
            confirmed: value.confirmed,
            observed_model: value.observed_model,
            observed_effort: value.observed_effort,
            observed_provider: value.observed_provider,
            observed_at_ms: value.observed_at_ms,
            confirmed_at_ms: value.confirmed_at_ms,
            header_capture: value.header_capture,
        }
    }
}

impl SessionSummary {
    /// `observation` belongs to the record's current attempt.
    pub(crate) fn new(
        value: &SessionRecord,
        observation: Option<prismlab_collaboration::AttemptObservation>,
        startup_failure: Option<prismlab_collaboration::SessionStartupFailure>,
    ) -> Self {
        let attempt = value.current_attempt();
        Self {
            session_id: value.session_id.clone(),
            version: value.version.to_string(),
            instance_id: value.intent.instance.clone(),
            runtime: value.intent.runtime.clone(),
            runtime_version: attempt.runtime_version.clone(),
            native_confirmed: value.native_session_id.is_some(),
            attempt_count: value.attempts.len(),
            current_attempt: Attempt {
                id: attempt.id.clone(),
                kind: match attempt.kind {
                    SessionAttemptKind::Creation => "creation",
                    SessionAttemptKind::Resume { .. } => "resume",
                },
                state: match attempt.state {
                    SessionAttemptState::Planned => "planned",
                    SessionAttemptState::Starting => "starting",
                    SessionAttemptState::Active => "active",
                    SessionAttemptState::Reconcile => "reconcile",
                    SessionAttemptState::Closed => "closed",
                },
                run_binding: attempt.run_binding.clone(),
                observation: observation
                    .filter(|observation| {
                        observation.attempt_id == attempt.id
                            && observation.session_id == value.session_id
                    })
                    .map(Into::into),
                startup_failure: startup_failure.filter(|failure| failure.attempt_id == attempt.id),
            },
        }
    }
}

/// Only the latest attempt of this exact Run may expose a saved startup error.
/// A later successful attempt must not inherit an earlier failure.
pub(crate) fn startup_failure(
    state: &prismlab_collaboration::LabState,
    evidence: Option<&prismlab_collaboration::RunToolEvidence>,
) -> Option<prismlab_collaboration::SessionStartupFailure> {
    let attempt = evidence?.attempts.last()?;
    state
        .session_startup_failures
        .get(&attempt.session_id)
        .filter(|failure| failure.attempt_id == attempt.attempt_id)
        .cloned()
}
