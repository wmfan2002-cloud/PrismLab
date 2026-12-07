use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt, path::PathBuf};

/// The native runtime of an instance, persisted as one plain string:
/// `"codex"` and `"claude"` (unchanged since v1) select the dedicated
/// adapters; any other value names a catalog Agent (a built-in ACP entry or an
/// agents.d custom entry). A catalog id is checked against the loaded catalog
/// where it is used; one that is no longer listed keeps its instance and
/// makes it unavailable, never another runtime.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AgentRuntime {
    Codex,
    Claude,
    Catalog(String),
}

impl AgentRuntime {
    /// Catalog identifier syntax: `[a-z0-9][a-z0-9._-]{0,79}`.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "codex" => Some(Self::Codex),
            "claude" => Some(Self::Claude),
            id if catalog_id(id) => Some(Self::Catalog(id.to_owned())),
            _ => None,
        }
    }

    /// The persisted and catalog identifier.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Catalog(id) => id,
        }
    }

    pub fn catalog_id(&self) -> Option<&str> {
        match self {
            Self::Catalog(id) => Some(id),
            _ => None,
        }
    }
}

fn catalog_id(value: &str) -> bool {
    value.len() <= 80
        && value
            .bytes()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        && value
            .bytes()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || b"._-".contains(&ch))
}

impl fmt::Display for AgentRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for AgentRuntime {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for AgentRuntime {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::parse(&value).ok_or_else(|| serde::de::Error::custom("invalid agent runtime"))
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentInstance {
    pub instance_id: String,
    pub version: u64,
    pub label: String,
    pub runtime: AgentRuntime,
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ultracode: Option<bool>,
    /// A cleared Codex override is realigned with native defaults on every new
    /// process, including exact resume. Kept in the immutable instance revision.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reasoning_native_reset: bool,
    #[serde(default)]
    pub profile: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlMode {
    Automatic,
    Fine,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordinatorWakeupMode {
    #[default]
    Auto,
    Confirm,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingCoordinatorWakeupItem {
    pub message_id: String,
    pub sequence: u64,
    pub instance_id: Option<String>,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub kind: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingCoordinatorWakeup {
    pub max_sequence: u64,
    pub count: usize,
    pub items: Vec<PendingCoordinatorWakeupItem>,
}

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabControl {
    Active,
    Paused,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelAuthorization {
    #[serde(default)]
    pub configured: bool,
    pub native_config: bool,
    pub model_calls: bool,
    /// Zero means the user has not set a conversation turn limit.
    pub max_turns: u32,
    pub used_turns: u32,
    #[serde(default)]
    pub reported_budget: crate::ReportedBudgetLimits,
}

impl Default for ModelAuthorization {
    fn default() -> Self {
        Self {
            configured: true,
            native_config: true,
            model_calls: true,
            max_turns: 0,
            used_turns: 0,
            reported_budget: Default::default(),
        }
    }
}

impl ModelAuthorization {
    pub fn turns_exhausted(&self) -> bool {
        self.max_turns > 0 && self.used_turns >= self.max_turns
    }

    pub fn turns_remaining(&self) -> Option<u32> {
        (self.max_turns > 0).then(|| self.max_turns.saturating_sub(self.used_turns))
    }

    /// Complete an older, never-started setup when the user selects their team.
    /// Existing limits and deliberately disabled usage remain unchanged.
    pub(crate) fn complete_initial_setup(&mut self) {
        if !self.configured
            && !self.native_config
            && !self.model_calls
            && self.max_turns == 0
            && self.used_turns == 0
        {
            self.native_config = true;
            self.model_calls = true;
        }
        self.configured = true;
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Coordinator {
    pub instance_id: String,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

pub(crate) fn default_allow_custom() -> bool {
    true
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub id: String,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub instance_id: String,
    pub question: String,
    /// Single-choice labels. Empty keeps the original free-text question.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<QuestionOption>,
    #[serde(default = "default_allow_custom")]
    pub allow_custom: bool,
    pub answer: Option<String>,
    pub answered_by: Option<String>,
    #[serde(default)]
    pub revision: Option<u32>,
    #[serde(default)]
    pub dependent_work: Option<String>,
    #[serde(default)]
    pub answers: Vec<QuestionAnswer>,
    #[serde(default)]
    pub closed_reason: Option<String>,
    /// A live native dialog is bound to one attempt and turn. Ordinary Lab
    /// questions remain valid across turns and do not acquire this binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native: Option<NativeQuestion>,
}

impl Default for Question {
    fn default() -> Self {
        Self {
            id: String::new(),
            task_id: None,
            run_id: None,
            instance_id: String::new(),
            question: String::new(),
            options: vec![],
            allow_custom: true,
            answer: None,
            answered_by: None,
            revision: None,
            dependent_work: None,
            answers: vec![],
            closed_reason: None,
            native: None,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeQuestion {
    pub binding: ControlBinding,
    pub request_id: String,
    pub input: prismlab_host::ChannelQuestionInput,
    pub response_delivery: NativeQuestionDelivery,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeQuestionDelivery {
    Pending,
    Saved,
    NotQueued,
    Queued,
    Written,
    Reconcile,
    Resolved,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestionAnswer {
    pub command_id: String,
    pub text: String,
    pub answered_by: String,
    pub answered_at_ms: u64,
    pub effective: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskDispatchRequest {
    pub task_id: String,
    pub expected_version: u64,
    pub revision: u32,
    pub instance_id: String,
    pub reason: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskRevisionRequest {
    pub task_id: String,
    pub expected_version: u64,
    pub revision: u32,
    pub run_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchReceipt {
    pub task_id: String,
    pub run_id: String,
    pub revision: u32,
    pub version: u64,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskReviewRequest {
    pub task_id: String,
    pub expected_version: u64,
    pub revision: u32,
    pub submission_id: String,
    pub outcome: prismlab_application::ReviewResult,
    pub rationale: String,
    pub assessments: Vec<prismlab_application::Assessment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ControlScope {
    Project,
    Coordinator,
    Run { task_id: String, run_id: String },
}

impl<'de> Deserialize<'de> for ControlScope {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Serde's tagged unit variants discard extra fields even with
        // deny_unknown_fields. Empty struct variants enforce the wire boundary
        // without changing callers' existing ControlScope::Project syntax.
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
        enum WireScope {
            Project {},
            Coordinator {},
            Run { task_id: String, run_id: String },
        }
        Ok(match WireScope::deserialize(deserializer)? {
            WireScope::Project {} => Self::Project,
            WireScope::Coordinator {} => Self::Coordinator,
            WireScope::Run { task_id, run_id } => Self::Run { task_id, run_id },
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlBinding {
    pub session_id: String,
    pub attempt_id: String,
    pub turn_id: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub id: String,
    pub task_id: Option<String>,
    pub instance_id: String,
    pub kind: String,
    pub summary: String,
    pub payload: serde_json::Value,
    pub decision: Option<bool>,
}

/// A step of a saved plan that a dispatched task carries out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanStepRef {
    pub plan_id: String,
    pub step_id: String,
}

/// A task with a live Run or a pending dispatch approval whose declared paths
/// overlap the new task's, as found when the new task was created.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeOverlap {
    pub task_id: String,
    /// The other task's goal, shortened.
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor_id: Option<String>,
    /// The other task's paths that overlap.
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending_approval: bool,
}

/// Identity and declared scope of a task a coordinator created. Advisory only
/// (no file lock); absent for tasks created before guards existed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchGuard {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_step: Option<PlanStepRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scope_paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overlaps: Vec<ScopeOverlap>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryConfirmation {
    pub session_id: String,
    pub attempt_id: String,
    pub turns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryInfo {
    pub session_id: String,
    pub reason: String,
    pub available: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryAction {
    ResumeOriginal,
    ConfirmEnded,
    NewCoordinatorSession,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecoveryRequest {
    pub session_id: String,
    pub action: RecoveryAction,
    pub process_stopped: bool,
    pub effects_checked: bool,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryItem {
    pub session_id: String,
    pub instance_id: String,
    pub role: MessageAuthor,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub revision: Option<u32>,
    pub can_resume: bool,
    pub can_end: bool,
    pub can_start_new: bool,
    pub reason: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecoveryRecord {
    pub request: SessionRecoveryRequest,
    pub instance_id: String,
    pub attempt_id: String,
    pub turns: Vec<String>,
    pub worker: Option<WorkerAssignment>,
    pub replacement_session_id: Option<String>,
    pub handoff: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub notify_coordinator: bool,
}

/// A failed native handshake, separate from display-only observations. Kept
/// across process closure so recovery still offers an explicit next step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionStartupFailure {
    pub attempt_id: String,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<crate::TurnError>,
}

fn default_team_enabled() -> bool {
    true
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabState {
    #[serde(default)]
    pub summary_reports: BTreeMap<String, crate::SummaryReport>,
    #[serde(default)]
    pub pending_handoff: Option<crate::PendingHandoff>,
    #[serde(default)]
    pub handoffs: Vec<crate::HandoffContext>,
    pub project_id: String,
    pub version: u64,
    pub coordinator: Option<Coordinator>,
    pub instances: BTreeMap<String, AgentInstance>,
    /// User-authored standing instructions per instance, included in each Lab
    /// turn of that instance, including its independent executor sessions.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub instance_instructions: BTreeMap<String, String>,
    pub executor_ids: Vec<String>,
    /// Whether this conversation lets its coordinator delegate work.
    #[serde(default = "default_team_enabled")]
    pub team_enabled: bool,
    /// How many executor sessions may work side by side, as the user set it;
    /// `None` keeps the default (`PARALLEL_EXECUTORS`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parallel_limit: Option<u8>,
    /// Seconds a coordinator turn of executor returns only waits for further
    /// returns while other Runs work (`gather`); `None` keeps the default,
    /// `Some(0)` turns it off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_gather: Option<u8>,
    pub mode: ControlMode,
    #[serde(default)]
    pub coordinator_wakeup_mode: CoordinatorWakeupMode,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub coordinator_wakeup_approved_through: u64,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub silent_run_exits: std::collections::BTreeSet<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub dismissed_wakeup_messages: std::collections::BTreeSet<String>,
    #[serde(default)]
    pub require_dispatch_rule: bool,
    pub control: LabControl,
    /// The pause came from the Lab's own exit (`pause_for_shutdown`), not from
    /// the user or a problem; a restart with nothing in flight lifts it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused_for_shutdown: bool,
    pub authorization: ModelAuthorization,
    #[serde(default)]
    pub usage_pricing: crate::UsagePricingView,
    pub questions: BTreeMap<String, Question>,
    pub approvals: BTreeMap<String, Approval>,
    #[serde(default)]
    pub recovery_confirmations: BTreeMap<String, RecoveryConfirmation>,
    #[serde(default)]
    pub scoped_controls: BTreeMap<String, Vec<ControlBinding>>,
    #[serde(default)]
    pub session_recoveries: BTreeMap<String, SessionRecoveryRecord>,
    /// Completed recovery decisions retain their frozen tail for idempotent
    /// fact/message repair, separately from unresolved recovery intents.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub session_recovery_results: BTreeMap<String, SessionRecoveryRecord>,
    /// Exact completed decision awaiting its new coordinator session. History
    /// of the same instance must not bind to a later replacement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator_session_recovery: Option<String>,
    #[serde(default)]
    pub session_startup_failures: BTreeMap<String, SessionStartupFailure>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub session_resume_retries: BTreeMap<String, crate::SessionResumeRetry>,
    #[serde(default)]
    pub worker_resumes: BTreeMap<String, WorkerAssignment>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parked_sessions: BTreeMap<String, crate::ParkedSession>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub context_reground_pending: BTreeMap<String, crate::ContextRegroundPending>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub context_reground_deliveries: BTreeMap<String, crate::ContextRegroundDelivery>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pending_compactions: BTreeMap<String, crate::PendingContextCompaction>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub side_questions: BTreeMap<String, crate::SideQuestionExchange>,
    /// Cross-store repair intents for positively unreceived coordinator input.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub input_redeliveries: std::collections::BTreeSet<String>,
    /// Per Run, the Lab's same-session continuations of its executor after a
    /// passing upstream failure (`turn_errors`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub executor_retries: BTreeMap<String, crate::ExecutorRetry>,
    #[serde(default)]
    pub coordinator_retry: Option<crate::CoordinatorRetry>,
    /// Legacy stores reconstruct the current failure row once from saved turns.
    #[serde(default)]
    pub coordinator_retry_initialized: bool,
    /// Per instance, the models the user lets the coordinator choose from for
    /// each task (`model_choice`). Absent: off.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_choices: BTreeMap<String, crate::ModelChoice>,
    /// Per Run, the model and thinking level its coordinator chose within
    /// that set; every launch and resume of the Run uses them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub run_models: BTreeMap<String, crate::RunModel>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub native_model_menus: BTreeMap<String, crate::ObservedNativeModelMenu>,
    #[serde(default)]
    pub dispatch_versions: BTreeMap<String, u64>,
    /// Dispatch guard facts by Task id (`dispatch_guard`). Old state: empty.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dispatch_guards: BTreeMap<String, DispatchGuard>,
    /// Private immutable profile references consumed by frozen Runs, never sent
    /// through Task projections or included in executor prompts.
    #[serde(default)]
    pub instance_versions: BTreeMap<String, BTreeMap<u64, AgentInstance>>,
    /// Live Lab-owned processes that still run an older configuration.
    #[serde(default)]
    pub restart_markers: BTreeMap<String, crate::RestartMarker>,
    /// Latest RestartInstance decision of each instance.
    #[serde(default)]
    pub restarts: BTreeMap<String, crate::RestartRequest>,
    /// Recently superseded decisions, so a replayed command finds its own record.
    #[serde(default)]
    pub restart_history: Vec<crate::RestartRequest>,
}

impl LabState {
    pub fn new(project_id: String) -> Self {
        Self {
            summary_reports: BTreeMap::new(),
            pending_handoff: None,
            handoffs: vec![],
            project_id,
            version: 0,
            coordinator: None,
            instances: BTreeMap::new(),
            instance_instructions: BTreeMap::new(),
            executor_ids: vec![],
            team_enabled: true,
            parallel_limit: None,
            return_gather: None,
            // A new conversation starts in the mode the default native sources
            // support and the first message selects; Fine is chosen explicitly.
            mode: ControlMode::Automatic,
            coordinator_wakeup_mode: CoordinatorWakeupMode::Auto,
            coordinator_wakeup_approved_through: 0,
            silent_run_exits: std::collections::BTreeSet::new(),
            dismissed_wakeup_messages: std::collections::BTreeSet::new(),
            require_dispatch_rule: false,
            control: LabControl::Active,
            paused_for_shutdown: false,
            authorization: ModelAuthorization::default(),
            usage_pricing: crate::UsagePricingView::default(),
            questions: BTreeMap::new(),
            approvals: BTreeMap::new(),
            recovery_confirmations: BTreeMap::new(),
            scoped_controls: BTreeMap::new(),
            session_recoveries: BTreeMap::new(),
            session_recovery_results: BTreeMap::new(),
            coordinator_session_recovery: None,
            session_startup_failures: BTreeMap::new(),
            session_resume_retries: BTreeMap::new(),
            worker_resumes: BTreeMap::new(),
            parked_sessions: BTreeMap::new(),
            context_reground_pending: BTreeMap::new(),
            context_reground_deliveries: BTreeMap::new(),
            pending_compactions: BTreeMap::new(),
            side_questions: BTreeMap::new(),
            input_redeliveries: std::collections::BTreeSet::new(),
            executor_retries: BTreeMap::new(),
            coordinator_retry: None,
            coordinator_retry_initialized: true,
            model_choices: BTreeMap::new(),
            run_models: BTreeMap::new(),
            native_model_menus: BTreeMap::new(),
            dispatch_versions: BTreeMap::new(),
            dispatch_guards: BTreeMap::new(),
            instance_versions: BTreeMap::new(),
            restart_markers: BTreeMap::new(),
            restarts: BTreeMap::new(),
            restart_history: vec![],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageAuthor {
    User,
    Coordinator,
    Executor,
    Lab,
    SideQuestion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    Text,
    Question,
    Submission,
    Status,
    Tool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageDelivery {
    Queued,
    Writing,
    Accepted,
    Processed,
    Reconcile,
    Failed,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub sequence: u64,
    pub author: MessageAuthor,
    pub instance_id: Option<String>,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub kind: MessageKind,
    pub text: String,
    pub delivery: MessageDelivery,
    pub turn_id: Option<String>,
    /// Native receiver differs from author; this is never inferred from the UI.
    pub recipient: Option<String>,
    pub source_outbox: Option<u64>,
    #[serde(default)]
    pub target_run: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnState {
    Planned,
    Writing,
    Accepted,
    Running,
    Completed,
    Interrupted,
    Failed,
    Reconcile,
    Abandoned,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatTurn {
    pub id: String,
    pub instance_id: String,
    pub session_id: String,
    pub attempt_id: String,
    pub role: MessageAuthor,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub revision: Option<u32>,
    pub messages: Vec<String>,
    /// These original input IDs were safely put back in the queue after the
    /// native side positively rejected them before receipt.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub redelivered: Vec<String>,
    /// The failed coordinator turn this Lab-generated continuation answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation_of: Option<String>,
    /// A completed automatic continuation of this failed turn, retaining its
    /// original Failed state and input receipts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_continued_by: Option<String>,
    pub state: TurnState,
    pub native_turn_id: Option<String>,
    /// A text-only automatic summary, enforced by the native launch and bridge.
    #[serde(default)]
    pub summary_only: bool,
    /// Latest native text/tool display observation, independent of state or usage updates.
    #[serde(default)]
    pub last_activity_at_ms: Option<u64>,
    /// Latest native context-window reading of this turn's session reported
    /// during (or right after) this turn. Display only; never budget usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextReading>,
}

/// How full a native session's context window is, exactly as the runtime
/// reported it. `used_tokens: None` = the runtime said the count is unknown
/// (for example right after a compaction); `window_tokens: None` = no window
/// was reported, never a Lab default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextReading {
    pub used_tokens: Option<u64>,
    pub window_tokens: Option<u64>,
    /// Lab clock when the reading was stored.
    #[serde(default)]
    pub observed_at_ms: Option<u64>,
}

/// How the channel and model facts of one launch were attributed (CONFIG
/// DESIGN §6.2). Only `LabChannel` names a channel; every other value means
/// "the native configuration outside Lab channels, or unknown", with the
/// reason nothing was attributed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelAttribution {
    /// The Lab channel applied to the configuration this process reads,
    /// without drift and at its saved channel version.
    LabChannel,
    /// The configuration this process reads carries no Lab channel.
    NoLabChannel,
    /// Lab-owned channel fields were changed outside Lab.
    Drifted,
    /// The applied channel was saved again, or removed, without re-applying.
    ChannelChanged,
    /// An isolated source: the process reads its Lab private configuration,
    /// which channel writes never reach.
    PrivateProfile,
    /// Channel management is not enabled, still starting, busy or unreadable.
    Unavailable,
    /// Not determined: no configuration writer for this runtime, or a factory
    /// that reports no launch facts.
    #[default]
    Unknown,
}

/// Non-sensitive facts of one native launch, decided by the channel factory
/// before the process starts and handed to its `start` unchanged. Never a
/// URL, key, environment value or file content: hosts and identifiers only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchObservation {
    /// `direct_local`, `copy_local`, `private_login`, `environment_only`,
    /// `catalog` or `unknown`.
    pub source_kind: String,
    pub attribution: ChannelAttribution,
    pub channel_id: Option<String>,
    pub channel_version: Option<u64>,
    pub channel_label: Option<String>,
    pub provider_label: Option<String>,
    pub protocol: Option<String>,
    /// The endpoint's host name only.
    pub base_host: Option<String>,
    /// The model the attributed channel's native configuration names.
    pub channel_model: Option<String>,
    /// The model Lab explicitly requested for this launch; `None` leaves the
    /// choice to the native configuration (or its default).
    pub requested_model: Option<String>,
    #[serde(default)]
    pub requested_effort: Option<String>,
    /// A model provider Lab explicitly requested (Codex cold resume on an
    /// attributed Lab channel); `None` keeps the native resolution.
    pub requested_provider: Option<String>,
    /// Prior exact registered-attempt fact for redaction, never a native
    /// requested-provider override or a change to thread/resume selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub registered_resume_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_headers_configured: Option<bool>,
}

impl Default for LaunchObservation {
    fn default() -> Self {
        Self {
            source_kind: "unknown".into(),
            attribution: ChannelAttribution::Unknown,
            channel_id: None,
            channel_version: None,
            channel_label: None,
            provider_label: None,
            protocol: None,
            base_host: None,
            channel_model: None,
            requested_model: None,
            requested_effort: None,
            requested_provider: None,
            registered_resume_provider: None,
            extra_headers_configured: None,
        }
    }
}

impl LaunchObservation {
    /// Display facts never block a launch: a value that is not a bounded
    /// single-line text is dropped instead of being stored.
    pub(crate) fn bounded(mut self) -> Self {
        if bounded_text(Some(&self.source_kind)).is_none() {
            self.source_kind = "unknown".into();
        }
        for field in [
            &mut self.channel_id,
            &mut self.channel_label,
            &mut self.provider_label,
            &mut self.protocol,
            &mut self.base_host,
            &mut self.channel_model,
            &mut self.requested_model,
            &mut self.requested_effort,
            &mut self.requested_provider,
            &mut self.registered_resume_provider,
        ] {
            *field = bounded_text(field.as_deref());
        }
        self
    }
}

/// A non-empty single-line text of at most 256 characters, else `None`.
pub(crate) fn bounded_text(value: Option<&str>) -> Option<String> {
    value
        .filter(|text| {
            !text.trim().is_empty()
                && text.chars().count() <= 256
                && !text.chars().any(char::is_control)
        })
        .map(str::to_owned)
}

/// One native process attempt as observed (CONFIG DESIGN §6.2): its launch
/// facts plus what the native handshake reported. Recorded once per attempt
/// and never rewritten when a channel changes later; a resume appends its own
/// attempt. A display projection, not a fact any task decision derives from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttemptObservation {
    pub attempt_id: String,
    pub session_id: String,
    pub instance_id: String,
    pub runtime: AgentRuntime,
    /// As probed for this launch, or the factory's "unprobed" text.
    pub runtime_version: String,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub resumed: bool,
    pub launch: LaunchObservation,
    /// Lab clock when the launch was recorded.
    pub observed_at_ms: Option<u64>,
    /// The native process confirmed this attempt's session (Ready).
    pub confirmed: bool,
    /// The model the native handshake reported; `None` when it reported
    /// none, or the process never confirmed its session.
    pub observed_model: Option<String>,
    #[serde(default)]
    pub observed_effort: Option<String>,
    pub observed_provider: Option<String>,
    /// Lab clock of the first native confirmation of this attempt.
    pub confirmed_at_ms: Option<u64>,
    /// Independently observed tool facts; absent on historical attempts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_evidence: Option<crate::AttemptToolEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_capture: Option<prismlab_host::NativeHeaderObservation>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerAssignment {
    pub task_id: String,
    pub run_id: String,
    pub instance_id: String,
    pub revision: u32,
    pub authorization_id: String,
    pub session_id: Option<String>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRegistration {
    pub project_id: String,
    pub name: String,
    pub workspace: PathBuf,
    pub private_state: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessagePage {
    pub items: Vec<ChatMessage>,
    pub next_after: Option<u64>,
}

/// Display category of one native tool item. Chosen from the native item type
/// or reviewed tool name only, never guessed from command text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    Command,
    FileChange,
    Read,
    Search,
    Web,
    Mcp,
    LabTool,
    Plan,
    Reasoning,
    SubAgent,
    Other,
}

/// Observed lifecycle of a native tool item. `Completed`, `Failed` and
/// `Declined` are final; `Unresolved` means its turn ended without a result
/// and may still be finalized by a late completion snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityStatus {
    /// No native start or output has been observed yet.
    Pending,
    Started,
    OutputOnly,
    /// The associated permission still needs a user decision or retry.
    AwaitingApproval,
    Completed,
    Failed,
    Declined,
    Unresolved,
}

impl ActivityStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Declined)
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Started => "started",
            Self::OutputOnly => "output_only",
            Self::AwaitingApproval => "awaiting_approval",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Declined => "declined",
            Self::Unresolved => "unresolved",
        }
    }
}

/// One reviewed input field. Hidden fields never carry a value.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityField {
    pub label: String,
    pub value: Option<String>,
    pub hidden: bool,
}

/// Redacted output: the first part and the latest part of the complete-line
/// stream. `head + omitted + tail = total` in bytes of that redacted stream.
/// An unfinished native line is held in memory only; `held_bytes` reports it.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityOutput {
    pub head: String,
    pub tail: String,
    pub total_bytes: u64,
    pub omitted_bytes: u64,
    #[serde(default)]
    pub held_bytes: u64,
    /// Inside a private-key block whose end has not been seen yet.
    #[serde(default)]
    pub secret_block: bool,
}

impl ActivityOutput {
    pub fn truncated(&self) -> bool {
        self.omitted_bytes > 0
    }
    /// The latest visible text, at most `limit` bytes, starting at a line
    /// boundary when one is available.
    pub fn preview(&self, limit: usize) -> String {
        let text = if self.omitted_bytes == 0 && self.tail.len() < limit {
            let mut joined = String::with_capacity(self.head.len() + self.tail.len());
            joined.push_str(&self.head);
            joined.push_str(&self.tail);
            joined
        } else {
            self.tail.clone()
        };
        if text.len() <= limit {
            return text;
        }
        let mut start = text.len() - limit;
        while !text.is_char_boundary(start) {
            start += 1;
        }
        if let Some(line) = text[start..].find('\n')
            && start + line + 1 < text.len()
        {
            start += line + 1;
        }
        text[start..].to_owned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileChangeKind {
    Added,
    Modified,
    Deleted,
    Renamed,
    Unknown,
}

/// A changed file. Private files keep a visible path but never a diff.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityFile {
    pub path: Option<String>,
    pub hidden: bool,
    pub change: FileChangeKind,
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
    pub detail_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStepStatus {
    Pending,
    InProgress,
    Completed,
}

/// Display-only plan item; never creates or changes a Lab task.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub text: String,
    pub status: PlanStepStatus,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityFlags {
    pub private_file: bool,
    pub unsupported_shape: bool,
    pub hidden_fields: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityDetailKind {
    Diff,
    Reasoning,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityDetailRef {
    pub id: String,
    pub kind: ActivityDetailKind,
    pub file_path: Option<String>,
    pub bytes: u64,
    pub truncated: bool,
}

/// Lazily loaded body of one detail, already redacted and bounded.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityDetailText {
    pub id: String,
    pub kind: ActivityDetailKind,
    pub file_path: Option<String>,
    pub text: String,
    pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DurationSource {
    Native,
    Lab,
}

/// Structured, redacted display projection of one native tool item. It is
/// not a Task fact: dispatch, submission and acceptance never derive from it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityRecord {
    pub id: String,
    /// Project change counter shared with messages and turns.
    #[serde(default)]
    pub rev: u64,
    /// First-observed position shared with message sequences.
    #[serde(default)]
    pub order: u64,
    pub turn_id: String,
    /// Exact parent tool activity in this same Lab turn, when native metadata reported it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_activity_id: Option<String>,
    pub instance_id: String,
    pub role: MessageAuthor,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub revision: Option<u32>,
    pub kind: ActivityKind,
    pub tool_name: String,
    pub summary: String,
    pub status: ActivityStatus,
    pub input: Vec<ActivityField>,
    pub output: Option<ActivityOutput>,
    pub exit_code: Option<i64>,
    pub cwd: Option<String>,
    pub native_duration_ms: Option<u64>,
    pub started_at_ms: Option<u64>,
    pub ended_at_ms: Option<u64>,
    pub files: Vec<ActivityFile>,
    pub plan: Option<Vec<PlanStep>>,
    pub approval_id: Option<String>,
    pub flags: ActivityFlags,
    pub details: Vec<ActivityDetailRef>,
}

impl ActivityRecord {
    /// Native duration first; otherwise the Lab-observed start/end interval.
    pub fn duration(&self) -> Option<(u64, DurationSource)> {
        if let Some(ms) = self.native_duration_ms {
            return Some((ms, DurationSource::Native));
        }
        match (self.started_at_ms, self.ended_at_ms) {
            (Some(start), Some(end)) => Some((end.saturating_sub(start), DurationSource::Lab)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedScope {
    /// User messages, coordinator turns and their activities, Lab status
    /// without a Run, and routed copies; never executor turn content.
    Main,
    Run {
        task_id: String,
        run_id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedCursor {
    /// The latest window of at most 20 turns and the records between them.
    Latest,
    /// Records changed after this project revision.
    Since(u64),
    /// The window of at most 20 turns before this first-observed order.
    Before(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedQuery {
    pub scope: FeedScope,
    pub cursor: FeedCursor,
    /// 1..=500 records.
    pub limit: u16,
}

#[derive(Clone, PartialEq, Eq)]
pub struct FeedMessage {
    pub message: ChatMessage,
    pub rev: u64,
    /// Lab clock at first storage; `None` for records written before v4.
    pub observed_at_ms: Option<u64>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct FeedTurn {
    pub turn: ChatTurn,
    pub rev: u64,
    pub order: u64,
    /// Lab clock when native start was first observed.
    pub started_at_ms: Option<u64>,
    /// Lab clock when a final turn state was recorded.
    pub ended_at_ms: Option<u64>,
    /// Latest native content observation, falling back to the known native start.
    pub last_activity_at_ms: Option<u64>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct FeedRun {
    pub task_id: String,
    pub run_id: String,
    pub instance_id: String,
    pub turn_state: Option<TurnState>,
    pub latest_activity: Option<ActivityRecord>,
    pub active_since_ms: Option<u64>,
    /// Activity of this Run's latest turn only; never inherited from an older turn.
    pub last_activity_at_ms: Option<u64>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct FeedPage {
    /// Revision fully covered by this page (window pages: the current one).
    pub rev: u64,
    pub more: bool,
    /// Window pages only: the next `before` cursor, `None` at the beginning.
    pub history_before: Option<u64>,
    pub messages: Vec<FeedMessage>,
    pub activities: Vec<ActivityRecord>,
    pub turns: Vec<FeedTurn>,
    pub runs: Vec<FeedRun>,
}

macro_rules! redacted {
    ($($ty:ty),+ $(,)?) => {$ (
        impl fmt::Debug for $ty { fn fmt(&self, f:&mut fmt::Formatter<'_>)->fmt::Result { f.write_str(concat!(stringify!($ty),"(<redacted>)")) } }
    )+};
}
redacted!(
    AgentInstance,
    Coordinator,
    Question,
    NativeQuestion,
    Approval,
    LabState,
    ChatMessage,
    ChatTurn,
    ProjectRegistration,
    WorkerAssignment,
    QuestionAnswer,
    TaskDispatchRequest,
    TaskRevisionRequest,
    TaskReviewRequest,
    SessionRecoveryRequest,
    SessionRecoveryRecord,
    ActivityField,
    ActivityOutput,
    ActivityFile,
    PlanStep,
    ActivityDetailRef,
    ActivityDetailText,
    ActivityRecord,
    FeedMessage,
    FeedTurn,
    FeedRun,
    FeedPage
);
