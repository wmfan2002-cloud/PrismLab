use prismlab_application::{
    Application, ApplicationError, Command, CommandRequest, Database, Fact, FactKind, Policy,
    PolicyDenied, PolicyOperation, Principal, Role, SessionCommand, SessionCommandRequest,
    SessionIdentity, SessionIntent, SessionReceipt, SessionRunBinding,
};
use prismlab_domain::{TaskControl, TaskId};
use prismlab_host::{
    ChannelEvent, ChannelPermissionDecision, ChannelShutdown, ChannelTurnOutcome,
    ConversationLease, WorkspaceLease,
};
use prismlab_runtime::process::WriteOutcome;
use serde::Serialize;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use crate::{CollaborationError as E, *};

mod lab_answers;
mod lifecycle;
mod native_questions;
pub use lifecycle::*;

/// Total time one close may keep asking its channel to finish before the
/// channel is handed to reconciliation (HOST_CONTRACTS §7). Each `shutdown`
/// call is bounded by the channel itself (the native adapter waits at most
/// 2 s); a process tree slowed by load or endpoint security can need several.
pub const CLOSE_BUDGET: Duration = Duration::from_secs(15);
/// Lab exit has no later tick: the pause between rounds of a close that is
/// still stopping. Real channels already wait inside each call.
const CLOSE_RETRY_INTERVAL: Duration = Duration::from_millis(50);
const IDLE_TICK_INTERVAL: Duration = Duration::from_millis(500);
/// RUNTIMES DESIGN §8: an Agent without exact restoration is never resumed
/// or restarted in place; a new session needs the user's confirmation.
pub(crate) const NO_EXACT_RESUME: &str = "此 Agent 不能精确恢复已登记的会话，Lab 不会自动新建会话代替恢复。确认原进程已停止并核对副作用后，可在恢复入口为同一主控新建会话并附交接材料。";

/// Result of one bounded close step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub(crate) enum Closure {
    /// The owned process and streams closed; the attempt is closed.
    Closed,
    /// Not complete yet and within the budget: later ticks keep closing.
    Stopping,
}

pub trait NativeChannel: Send {
    fn ready(&self) -> bool;
    /// Read capability of this exact native owner, without OS work under the
    /// collaboration lock. Existing channels need not report resources.
    fn owned_process(&self) -> Option<prismlab_runtime::process::OwnedProcessView> {
        None
    }
    fn send_turn(&mut self, id: &str, text: &str) -> Result<u64, E>;
    fn compact(&mut self) -> Result<u64, E> {
        Err(E::Unsupported)
    }
    fn supports_compaction(&self) -> bool {
        false
    }
    fn steering_target(&self) -> Option<prismlab_host::ChannelSteeringTarget> {
        None
    }
    fn steer(
        &mut self,
        _id: &str,
        _target: &prismlab_host::ChannelSteeringTarget,
        _text: &str,
    ) -> Result<u64, E> {
        Err(E::Unsupported)
    }
    fn interrupt(&mut self, id: &str) -> Result<u64, E>;
    fn permission(&mut self, id: &str, decision: ChannelPermissionDecision) -> Result<u64, E>;
    /// A channel may include a denial reason in its native response. Lab also
    /// saves and queues the reason under the original approval independently.
    fn permission_with_reason(
        &mut self,
        id: &str,
        decision: ChannelPermissionDecision,
        _reason: Option<&str>,
    ) -> Result<u64, E> {
        self.permission(id, decision)
    }
    fn question(
        &mut self,
        _id: &str,
        _answer: prismlab_host::ChannelQuestionAnswer,
    ) -> Result<u64, E> {
        Err(E::Unsupported)
    }
    fn poll(&mut self, limit: usize) -> Result<Vec<ChannelEvent>, E>;
    /// When the native process last wrote anything on its protocol stream,
    /// including frames that become no event. `None`: not reported.
    fn last_output(&self) -> Option<Instant> {
        None
    }
    /// When the native side last announced, in the current turn, that it was
    /// retrying a failed model request. `None`: no retry was announced.
    fn last_retry(&self) -> Option<Instant> {
        None
    }
    fn retry_progress(&self) -> Option<prismlab_host::NativeRetryProgress> {
        None
    }
    /// Positive background-work observation used to protect idle processes.
    fn background_work(&self) -> Option<bool> {
        None
    }
    fn native_model_options(&self) -> Option<prismlab_host::NativeModelOptions> {
        None
    }
    fn acp_agent(&self) -> Option<prismlab_host::AcpAgentInfo> {
        None
    }
    /// One bounded close step. An incomplete report is not a failure: the
    /// owner calls again, within its total budget, until it is complete.
    fn shutdown(&mut self) -> Result<ChannelShutdown, E>;
    fn shutdown_step(&mut self, _timeout: Duration) -> Result<ChannelShutdown, E> {
        self.shutdown()
    }
    /// What the native handshake reported about the session's model, read
    /// when the session is confirmed. `None`: nothing reported.
    fn native_model(&self) -> Option<prismlab_host::NativeModelReport> {
        None
    }
    fn reasoning_options(&self) -> Option<prismlab_host::NativeReasoningOptions> {
        None
    }
    fn tool_projection(&self) -> Option<prismlab_host::LaunchToolProjection> {
        None
    }
    fn header_observation(&self) -> Option<prismlab_host::NativeHeaderObservation> {
        None
    }
    fn pinned_report(&self) -> Option<prismlab_host::PinnedResourceReport> {
        None
    }
    fn apply_runtime_settings(
        &mut self,
        _update: &prismlab_host::RuntimeSettingsUpdate,
    ) -> Result<prismlab_host::LiveSettingsOutcome, E> {
        Err(E::Unsupported)
    }
    /// Applies a conversation control-mode change to this exact channel.
    /// Returns `true` when the caller must close it and resume the same native
    /// session before admitting another turn. The default preserves safety for
    /// channel implementations without a live mode-update path.
    fn update_control_mode(&mut self, _mode: ControlMode) -> Result<bool, E> {
        Ok(true)
    }
    /// Returns true after a deferred mode update settled at an idle boundary
    /// and requires closing this channel before resuming the same session.
    fn needs_mode_restart(&self) -> bool {
        false
    }
    /// Checks a transition before the conversation mode is committed. Channels
    /// that need a restart can reject it when the exact native session cannot
    /// be resumed safely.
    fn validate_control_mode(&self, _mode: ControlMode) -> Result<(), E> {
        Ok(())
    }
}

#[derive(Clone)]
pub struct ChannelContext {
    pub project: ProjectRegistration,
    pub instance: AgentInstance,
    pub session_id: String,
    pub attempt_id: String,
    pub private_state: PathBuf,
    pub resume_native: Option<String>,
    pub bridge_url: String,
    pub bridge_token: String,
    pub mode: ControlMode,
    pub summary_only: bool,
    pub runtime_version: String,
    pub restricted_builtin_tools: Option<Vec<String>>,
    pub frozen_tools: Option<prismlab_application::FrozenToolSet>,
    /// The factory's own launch facts for this attempt (CONFIG DESIGN §6.2),
    /// recorded before `start`; `start` acts on them unchanged.
    pub launch: LaunchObservation,
}
impl fmt::Debug for ChannelContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ChannelContext(<redacted>)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelRole {
    Conversation(MessageAuthor),
    SideQuestion { exchange_id: String },
}

#[derive(Debug, Clone, Serialize)]
pub struct Availability {
    pub availability: &'static str,
    pub detail: Option<String>,
}

/// Owns native profile preparation and executable authorization separately from
/// the collaboration commands. Tests inject a synthetic channel factory.
pub trait ChannelFactory: Send {
    fn pinned_supported(&self, _instance: &AgentInstance, _mode: ControlMode) -> bool {
        false
    }
    fn preview_resources(
        &self,
        _scope: &prismlab_application::ToolResourceScope,
        _request: &[prismlab_application::ToolResourceRef],
    ) -> Result<Vec<prismlab_application::FrozenToolResource>, E> {
        Err(E::UnsupportedConfiguration)
    }
    fn freeze_resources(
        &self,
        _scope: &prismlab_application::ToolResourceScope,
        _command: &str,
        _expected: &[prismlab_application::FrozenToolResource],
    ) -> Result<prismlab_application::FrozenToolSet, E> {
        Err(E::UnsupportedConfiguration)
    }
    fn restore_resources(
        &self,
        _scope: &prismlab_application::ToolResourceScope,
        _set: &prismlab_application::FrozenToolSet,
    ) -> Result<(), E> {
        Err(E::UnsupportedConfiguration)
    }
    fn availability(&self, instance: &AgentInstance) -> Availability;
    /// A read-only projection that can be invoked after releasing the owner.
    /// Factories with only in-memory availability may keep the default.
    #[allow(clippy::type_complexity)]
    fn detached_availability(
        &self,
    ) -> Option<Arc<dyn Fn(&AgentInstance) -> Availability + Send + Sync>> {
        None
    }
    /// The Skills and MCP servers Agents may ask for on demand (`library`):
    /// what ships with PrismLab and what the user saved and allowed.
    fn library(&self) -> Vec<crate::LibraryEntry> {
        Vec::new()
    }
    /// Read the current allowed catalogue without treating a failed read as
    /// an empty or default-enabled catalogue. Older factories remain valid.
    fn library_checked(&self) -> Result<Vec<crate::LibraryEntry>, E> {
        Ok(self.library())
    }
    /// One file of a Skill from that index; `file` defaults to its SKILL.md.
    fn skill_text(&self, _id: &str, _file: Option<&str>) -> Result<crate::SkillText, E> {
        Err(E::NotFound)
    }
    fn start(&mut self, context: &ChannelContext) -> Result<Box<dyn NativeChannel>, E>;
    fn start_side_question(
        &mut self,
        _context: &ChannelContext,
        _source_native_session: &str,
    ) -> Result<Box<dyn NativeChannel>, E> {
        Err(E::Unsupported)
    }
    fn reconcile_startup_closure(
        &mut self,
        _id: prismlab_host::StartupClosureId,
        _timeout: Duration,
    ) -> Result<prismlab_host::StartupClosureReport, E> {
        Err(E::Unsupported)
    }
    /// A peer-specific model constraint checked before beginning a new native
    /// attempt. Existing runtimes have no additional precondition.
    fn check_resume_model(
        &self,
        _instance: &AgentInstance,
        _private: &Path,
        _session: &str,
        _native: &str,
        _cwd: &Path,
    ) -> Result<(), E> {
        Ok(())
    }
    fn runtime_version(&self, _instance: &AgentInstance) -> String {
        "unprobed".into()
    }
    fn runtime_version_checked(&self, instance: &AgentInstance) -> Result<String, E> {
        Ok(self.runtime_version(instance))
    }
    /// Non-sensitive channel and model facts of the next launch of
    /// `instance` (CONFIG DESIGN §6.2), decided before anything starts and
    /// handed to `start` in `ChannelContext::launch`. `resume` is a cold
    /// resume of a registered native session. The default attributes no
    /// channel and requests only the instance's own model.
    fn launch_observation(&self, instance: &AgentInstance, _resume: bool) -> LaunchObservation {
        LaunchObservation {
            requested_model: instance.model.clone(),
            requested_effort: instance.reasoning_effort.clone(),
            ..LaunchObservation::default()
        }
    }
    fn launch_observation_in(
        &self,
        instance: &AgentInstance,
        resume: bool,
        _workspace: &Path,
    ) -> LaunchObservation {
        self.launch_observation(instance, resume)
    }
    fn resolved_default_model(
        &self,
        _instance: &AgentInstance,
        _workspace: &Path,
    ) -> Option<String> {
        None
    }
    fn resolved_default_model_in(
        &self,
        instance: &AgentInstance,
        project: &ProjectRegistration,
    ) -> Option<String> {
        self.resolved_default_model(instance, &project.workspace)
    }
    fn resolved_native_controls_in(
        &self,
        _instance: &AgentInstance,
        _project: &ProjectRegistration,
    ) -> Option<prismlab_host::agent_config::native_models::NativeModelControls> {
        None
    }
    /// A positive result must be backed by an enforceable tool-free launch.
    /// The launch must still reject unsupported version/profile combinations.
    fn supports_summary_only(&self, _instance: &AgentInstance) -> bool {
        false
    }
    fn compaction_support(
        &self,
        _instance: &AgentInstance,
        mode: ControlMode,
        summary_only: bool,
    ) -> prismlab_host::CompactionSupport {
        prismlab_host::compaction_support(
            prismlab_host::agent_config::ControlDriver::Acp,
            if summary_only {
                prismlab_host::NativeControlMode::SummaryOnly
            } else {
                match mode {
                    ControlMode::Automatic => prismlab_host::NativeControlMode::Automatic,
                    ControlMode::Fine => prismlab_host::NativeControlMode::Fine,
                }
            },
        )
    }
    /// Whether a launch in this control mode is supported at all. Opening a
    /// Project does not start a coordinator that would only be refused.
    fn supports_mode(&self, _instance: &AgentInstance, _mode: ControlMode) -> bool {
        true
    }
    /// Whether this instance's native process reads the configuration that
    /// `change` wrote. Lab private copies (the default) never do, so such a
    /// write does not ask them to restart.
    fn reads_native_config(&self, _instance: &AgentInstance, _change: &NativeConfigChange) -> bool {
        false
    }
    fn reads_native_config_in(
        &self,
        instance: &AgentInstance,
        change: &NativeConfigChange,
        _workspace: &Path,
    ) -> bool {
        self.reads_native_config(instance, change)
    }
    /// Whether a running process of `instance` hot-reloads `change` without restarting.
    fn native_config_reloads(
        &self,
        _instance: &AgentInstance,
        _change: &NativeConfigChange,
        _workspace: &Path,
    ) -> bool {
        false
    }
    /// Conservative hot-reload classification for a pending restart marker.
    /// Returns `"requires_restart"`, `"unsupported"`, or `"unknown"`.
    fn hot_reload_state(
        &self,
        _instance: &AgentInstance,
        _categories: &[String],
        _native_config: bool,
    ) -> &'static str {
        "unknown"
    }
    /// Whether this instance may coordinate: a coordinator needs the Lab
    /// tools, so a runtime without per-launch Lab tool injection only executes.
    fn can_coordinate(&self, _instance: &AgentInstance) -> bool {
        true
    }
    /// Whether a registered native session of this instance can be restored
    /// exactly. Without it a process cannot be restarted losslessly; resuming
    /// is refused and a new session needs the user's confirmation.
    fn exact_resume(&self, _instance: &AgentInstance) -> bool {
        true
    }
    /// Exact restoration of this runtime has been verified for idle recycling.
    fn parks_idle(&self, _instance: &AgentInstance) -> bool {
        false
    }
    /// What a Run of `instance` can be launched with in place of its own
    /// model and thinking level (`model_choice`), read from the Agent's
    /// catalog entry and local configuration only; `project` locates the
    /// private root an isolated source reads. The default applies neither.
    fn model_offer(
        &self,
        _instance: &AgentInstance,
        _project: &ProjectRegistration,
    ) -> crate::ModelOffer {
        crate::ModelOffer::default()
    }
}

pub struct CollaborationPolicy {
    project: String,
    principals: Arc<RwLock<BTreeMap<String, Principal>>>,
    handoff_fence: Arc<AtomicBool>,
}
impl fmt::Debug for CollaborationPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CollaborationPolicy(<redacted>)")
    }
}
impl Policy for CollaborationPolicy {
    fn authenticate(&self, credential: &str) -> Result<Principal, PolicyDenied> {
        self.principals
            .read()
            .map_err(|_| PolicyDenied)?
            .get(credential)
            .cloned()
            .ok_or(PolicyDenied)
    }
    fn authorize(
        &self,
        principal: &Principal,
        operation: PolicyOperation<'_>,
    ) -> Result<(), PolicyDenied> {
        if principal.project != self.project {
            return Err(PolicyDenied);
        }
        if self.handoff_fence.load(Ordering::SeqCst)
            && !matches!(
                operation,
                PolicyOperation::Session {
                    command: SessionCommand::CloseAttempt { .. }
                        | SessionCommand::MarkInterrupted { .. },
                    ..
                } | PolicyOperation::Command {
                    command: Command::Handoff { .. } | Command::RebindCoordinator { .. },
                    ..
                }
            )
        {
            return Err(PolicyDenied);
        }
        let permitted = match (&principal.role, operation) {
            (Role::User, PolicyOperation::Command { command, .. }) => matches!(
                command,
                Command::Create { .. }
                    | Command::Revise { .. }
                    | Command::Authorize { .. }
                    | Command::Dispatch { .. }
                    | Command::Review(_)
                    | Command::ReconcileFact { .. }
                    | Command::Pause { .. }
                    | Command::Resume
                    | Command::Cancel { .. }
                    | Command::Reopen { .. }
                    | Command::Handoff { .. }
                    | Command::RebindCoordinator { .. }
                    | Command::RevokeAuthorization { .. }
            ),
            (Role::Coordinator { .. }, PolicyOperation::Command { .. }) => true,
            (
                Role::Dispatcher,
                PolicyOperation::Session { .. } | PolicyOperation::Delivery { .. },
            ) => true,
            _ => false,
        };
        if permitted { Ok(()) } else { Err(PolicyDenied) }
    }
}

pub(crate) struct PendingFrame {
    pub(crate) tickets: Vec<prismlab_application::DeliveryTicket>,
    pub(crate) written: bool,
    pub(crate) accepted: bool,
}
/// A native launch that was refused before any process existed.
pub(crate) struct LaunchRefusal {
    pub(crate) session: String,
    pub(crate) attempt: String,
    pub(crate) error: E,
}

pub(crate) struct ActiveChannel {
    pub(crate) channel: Box<dyn NativeChannel>,
    pub(crate) context: ChannelContext,
    pub(crate) role: MessageAuthor,
    pub(crate) worker: Option<WorkerAssignment>,
    pub(crate) turn: Option<String>,
    pub(crate) ready: bool,
    pub(crate) confirmed: bool,
    pub(crate) failed: bool,
    pub(crate) closing: bool,
    pub(crate) closed: bool,
    /// A factual native exit, independent of a subsequent shutdown request.
    pub(crate) process_exited: bool,
    /// Start of the bounded close in progress (its first `shutdown` call).
    /// Cleared when the close completes, its budget runs out, or the host
    /// reports a termination or wait error.
    pub(crate) stopping_since: Option<Instant>,
    /// The user or the Run's coordinator asked for this session to stop, so
    /// its exit is an interruption whatever the exit code.
    pub(crate) stop_requested: bool,
    /// The executor used a Lab reporting tool (submission, question or
    /// message) in the current turn.
    pub(crate) reported: bool,
    /// When the native side last showed a sign of life: any frame on its
    /// protocol stream, or the turn beginning.
    pub(crate) last_event: Instant,
    /// When the current turn's input was sent.
    pub(crate) turn_began: Instant,
    /// The native side acknowledged the current turn's input or produced
    /// output or a tool call in it. Protocol frames alone are not an answer:
    /// an Agent whose model service is unreachable still reports its state.
    pub(crate) answered: bool,
    /// When the current turn last produced something the adapter recognises
    /// (acknowledgement, output, reasoning, a tool call), or began.
    pub(crate) progressed: Instant,
    /// The current turn's silence was already reported to its coordinator.
    pub(crate) quiet_noticed: bool,
    /// The current turn carries the Lab's same-session continuation after a
    /// passing upstream failure (`turn_errors`).
    pub(crate) lab_continuation: bool,
    /// A launched or resumed executor session whose first turn is not yet
    /// admitted. Its slot was taken when it started, so that turn is not
    /// tested again: the slot lapses once the handshake lands
    /// (`occupies_slot`), and another wake must not strand it.
    pub(crate) first_turn_pending: bool,
    /// Preserves initial coordination guidance when turn 1 was a raw native slash command.
    pub(crate) needs_initial_guidance: bool,
    /// The task board this coordinator session saw last (`task_stage`), in
    /// memory only: a new session or a restart sends the full board again.
    pub(crate) board: Option<crate::task_stage::BoardMark>,
    pub(crate) admission: Option<crate::admission_pool::AdmissionPermit>,
    pub(crate) idle_since: Option<Instant>,
    pub(crate) parking: bool,
    stop_tickets: BTreeMap<u64, prismlab_application::DeliveryTicket>,
    interrupted: BTreeSet<String>,
    pub(crate) control_writes: BTreeSet<u64>,
    pub(crate) compaction_writes: BTreeMap<u64, String>,
    pub(crate) compacting_approval: Option<String>,
    pub(crate) compacting_started_at: Option<Instant>,
    pub(crate) permission_writes: BTreeMap<u64, String>,
    pub(crate) side_question_id: Option<String>,
    pub(crate) side_question_source_session_id: Option<String>,
    pub(crate) side_question_source_native_session_id: Option<String>,
    question_writes: BTreeMap<u64, String>,
    pub(crate) pending: BTreeMap<String, PendingFrame>,
    /// Runtime setting categories (`model`, `reasoning_effort`, `service_tier`,
    /// `fast_mode`, `ultracode`) that failed live apply or were rejected on
    /// this live process and still need reconciliation/recycling before the
    /// next turn.
    pub(crate) settings_drift: BTreeSet<String>,
    retained: std::collections::VecDeque<ChannelEvent>,
    diagnostics: crate::diagnostics::ChannelDiagnostics,
}
impl ActiveChannel {
    pub(crate) fn new(
        channel: Box<dyn NativeChannel>,
        context: ChannelContext,
        role: MessageAuthor,
        worker: Option<WorkerAssignment>,
    ) -> Self {
        Self {
            channel,
            context,
            role,
            first_turn_pending: worker.is_some(),
            needs_initial_guidance: false,
            worker,
            turn: None,
            ready: false,
            confirmed: false,
            failed: false,
            closing: false,
            closed: false,
            process_exited: false,
            stopping_since: None,
            stop_requested: false,
            reported: false,
            last_event: Instant::now(),
            turn_began: Instant::now(),
            answered: false,
            progressed: Instant::now(),
            quiet_noticed: false,
            lab_continuation: false,
            board: None,
            admission: None,
            idle_since: None,
            parking: false,
            stop_tickets: BTreeMap::new(),
            interrupted: BTreeSet::new(),
            control_writes: BTreeSet::new(),
            compaction_writes: BTreeMap::new(),
            compacting_approval: None,
            compacting_started_at: None,
            permission_writes: BTreeMap::new(),
            side_question_id: None,
            side_question_source_session_id: None,
            side_question_source_native_session_id: None,
            question_writes: BTreeMap::new(),
            pending: BTreeMap::new(),
            settings_drift: BTreeSet::new(),
            retained: std::collections::VecDeque::new(),
            diagnostics: crate::diagnostics::ChannelDiagnostics::default(),
        }
    }
    /// A close is in progress and not yet confirmed: no polling, input or
    /// bridge calls, and no second process for this session.
    pub(crate) fn stopping(&self) -> bool {
        !self.closed && self.stopping_since.is_some()
    }
    /// A session that is starting or in a turn. An idle one, such as a worker
    /// waiting for an answer or a review, holds no executor slot.
    pub(crate) fn occupies_slot(&self) -> bool {
        !self.closed
            && !self.failed
            && !self.stopping()
            && (!self.ready || self.first_turn_pending || self.turn.is_some())
    }
    /// The current turn has a stop request, even before its native terminal event.
    pub(crate) fn interruption_requested(&self) -> bool {
        self.turn
            .as_ref()
            .is_some_and(|turn| self.interrupted.contains(turn))
    }

    pub(crate) fn channel_role(&self) -> ChannelRole {
        match &self.side_question_id {
            Some(exchange_id) => ChannelRole::SideQuestion {
                exchange_id: exchange_id.clone(),
            },
            None => ChannelRole::Conversation(self.role),
        }
    }

    pub(crate) fn parkable_transport(&self) -> bool {
        self.ready
            && self.confirmed
            && self.worker.is_some()
            && self.turn.is_none()
            && !self.closed
            && !self.failed
            && !self.closing
            && !self.stopping()
            && !self.stop_requested
            && !self.first_turn_pending
            && self.pending.is_empty()
            && self.retained.is_empty()
            && self.channel.background_work() == Some(false)
    }

    /// A confirmed close keeps this light record, so lookups by session still
    /// see it closed, and drops the native owner (its worker thread, process
    /// handle and streams) and the per-turn write bookkeeping. `turn`,
    /// `pending` and `interrupted` stay: restart gating and stop outcomes
    /// still read them after the close.
    fn release_closed(&mut self) {
        self.channel = Box::new(ReleasedChannel);
        self.board = None;
        self.stop_tickets = BTreeMap::new();
        self.control_writes = BTreeSet::new();
        self.compaction_writes = BTreeMap::new();
        self.compacting_approval = None;
        self.compacting_started_at = None;
        self.permission_writes = BTreeMap::new();
        self.side_question_source_session_id = None;
        self.side_question_source_native_session_id = None;
        self.question_writes = BTreeMap::new();
        self.retained = std::collections::VecDeque::new();
    }
}

/// What a confirmed close leaves in place of a native channel: no process,
/// thread or stream. Every caller checks `closed` first; requests still fail.
struct ReleasedChannel;
impl NativeChannel for ReleasedChannel {
    fn ready(&self) -> bool {
        false
    }
    fn send_turn(&mut self, _id: &str, _text: &str) -> Result<u64, E> {
        Err(E::InvalidTransition)
    }
    fn interrupt(&mut self, _id: &str) -> Result<u64, E> {
        Err(E::InvalidTransition)
    }
    fn permission(&mut self, _id: &str, _decision: ChannelPermissionDecision) -> Result<u64, E> {
        Err(E::InvalidTransition)
    }
    fn poll(&mut self, _limit: usize) -> Result<Vec<ChannelEvent>, E> {
        Ok(Vec::new())
    }
    fn shutdown(&mut self) -> Result<ChannelShutdown, E> {
        Ok(ChannelShutdown {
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

/// Tracks mutations through the owner's public Application handle without
/// changing its authorization, persistence or idempotency contracts.
#[derive(Debug)]
pub struct TrackedApplication {
    inner: Application<CollaborationPolicy>,
    write_generation: u64,
}

impl TrackedApplication {
    // Inherent methods preserve two-phase borrowing for callers that read a
    // task version from this same handle while constructing the command.
    pub fn execute(
        &mut self,
        credential: &str,
        request: CommandRequest,
    ) -> Result<prismlab_application::CommandResult, ApplicationError> {
        self.write_generation = self.write_generation.wrapping_add(1);
        self.inner.execute(credential, request)
    }

    pub fn execute_with_coordinator(
        &mut self,
        credential: &str,
        request: CommandRequest,
        coordinator: Option<String>,
    ) -> Result<prismlab_application::CommandResult, ApplicationError> {
        self.write_generation = self.write_generation.wrapping_add(1);
        self.inner
            .execute_with_coordinator(credential, request, coordinator)
    }
}

impl std::ops::Deref for TrackedApplication {
    type Target = Application<CollaborationPolicy>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl std::ops::DerefMut for TrackedApplication {
    fn deref_mut(&mut self) -> &mut Self::Target {
        // Includes public Application writes made by HTTP/bridge callers,
        // even when the write does not change LabState or its feed revision.
        self.write_generation = self.write_generation.wrapping_add(1);
        &mut self.inner
    }
}

struct IdleTick {
    conversation_writes: u64,
    application_writes: u64,
    checked_at: Instant,
}

type ReadProjectionStamp = [u64; 5];

/// One authoritative in-process owner for a Project. The Web layer serializes
/// calls and runs tick independently of browser traffic.
pub struct ProjectController {
    pub(crate) handoff_fence: Arc<AtomicBool>,
    pub(crate) channels: BTreeMap<String, ActiveChannel>,
    /// Live native slash commands reported by running channels, keyed by instance_id.
    pub(crate) native_commands: BTreeMap<String, Vec<prismlab_host::NativeSlashCommand>>,
    native_commands_generation: u64,
    /// Native display records changed in memory and not yet written.
    pub(crate) feed: crate::feed_buffer::FeedBuffer,
    /// External MCP outcomes received by this owner but not yet persisted.
    /// Retrying these facts never executes the external call again.
    pub(crate) mcp_pending_outcomes: BTreeMap<String, crate::library::McpOutcome>,
    pub(crate) factory: Box<dyn ChannelFactory>,
    principals: Arc<RwLock<BTreeMap<String, Principal>>>,
    dispatcher: String,
    pub application: TrackedApplication,
    pub conversation: ConversationStore,
    pub lease: Arc<WorkspaceLease>,
    pub registration: ProjectRegistration,
    pub conversation_registration: ConversationRegistration,
    pub conversation_count: Arc<AtomicUsize>,
    private_state: PathBuf,
    _conversation_lease: Option<ConversationLease>,
    pub(crate) shared_catalog: Option<Arc<Mutex<ProjectRegistry>>>,
    bridge_url: String,
    pub(crate) shutdown_requested: bool,
    /// Summary chat projections confirmed by this process. Repairing a crash
    /// between journal and projection needs one idempotent append, not one per tick.
    pub(crate) summary_projected: BTreeSet<String>,
    lifecycle: lifecycle::Lifecycle,
    close_budget: Duration,
    /// The coordinator batch of executor returns being gathered before its
    /// turn (`gather`). Process-local: a restart opens a fresh window.
    pub(crate) return_gather: Option<crate::gather::ReturnGather>,
    /// Per instance, why its latest executor turn failed and when, kept while
    /// the failure is about the member itself (`team`). Process-local.
    pub recent_failures: RecentFailures,
    /// Open Runs whose new input this tick held back for a slot, by Run, with
    /// the reason `queue_reasons` shows. In memory only, rebuilt every tick.
    pub(crate) held_wakes: BTreeMap<String, &'static str>,
    pub(crate) feedback_mirrored_through: u64,
    pub(crate) next_outbox_sweep: u64,
    /// Expensive native construction is bounded while a tick holds the owner.
    /// Calls outside tick retain their original immediate-start contract.
    pub(crate) startup_budget: Option<u8>,
    bridge_route: String,
    pub(crate) admissions: SharedAdmissionPool,
    pub(crate) unconfirmed_startups: BTreeMap<String, crate::startup_recovery::UnconfirmedStartup>,
    pub(crate) last_tool_error_detail: Option<String>,
    evicted: bool,
    idle_tick: Option<IdleTick>,
    observed_feed_rev: u64,
    observed_application_data_version: Option<u64>,
    external_application_generation: u64,
    read_epoch: std::cell::Cell<u64>,
    read_memory_snapshot: std::cell::RefCell<serde_json::Value>,
    read_projections:
        std::cell::RefCell<BTreeMap<String, (ReadProjectionStamp, serde_json::Value)>>,
    #[cfg(test)]
    full_tick_count: u64,
}
impl fmt::Debug for ProjectController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectController")
            .field("channels", &self.channels.len())
            .finish_non_exhaustive()
    }
}

fn native_cmd(
    name: &str,
    description: &str,
    argument_hint: Option<&str>,
) -> prismlab_host::NativeSlashCommand {
    prismlab_host::NativeSlashCommand {
        name: name.to_owned(),
        description: description.to_owned(),
        argument_hint: argument_hint.map(str::to_owned),
        kind: "command".to_owned(),
    }
}

/// Pre-launch baseline native slash commands per runtime so the `/` menu offers
/// essential built-in commands immediately before the first turn starts. Once a
/// live channel reports `NativeCommandsUpdated`, the runtime's exact advertised
/// list replaces this baseline.
fn default_native_commands_for_runtime(runtime: &str) -> Vec<prismlab_host::NativeSlashCommand> {
    match runtime.trim().to_ascii_lowercase().as_str() {
        "claude" => vec![
            native_cmd(
                "compact",
                "压缩当前会话上下文，保留核心工作记忆",
                Some("[focus]"),
            ),
            native_cmd("review", "审查当前代码改动", None),
            native_cmd("init", "初始化项目 CLAUDE.md 上下文文档", None),
            native_cmd("context", "查看当前上下文窗口使用情况", None),
            native_cmd("cost", "查看当前会话 Token 与费用统计", None),
            native_cmd("doctor", "诊断 Claude Code 运行环境与配置状态", None),
        ],
        "codex" => vec![
            native_cmd("compact", "压缩当前线程上下文，保留核心工作记忆", None),
            native_cmd("review", "审查当前未提交改动或指定分支", Some("[branch]")),
        ],
        "qwen" => vec![
            native_cmd(
                "compact",
                "压缩当前会话上下文（自动映射为 Qwen /compress）",
                Some("[focus]"),
            ),
            native_cmd("compress", "Qwen 原生上下文压缩命令", Some("[focus]")),
        ],
        "pi" | "omp" | "oh-my-pi" | "stepcode" => vec![native_cmd(
            "compact",
            "压缩当前会话上下文，保留核心工作记忆",
            Some("[focus]"),
        )],
        _ => vec![native_cmd(
            "compact",
            "压缩当前会话上下文，保留核心工作记忆",
            Some("[focus]"),
        )],
    }
}

impl ProjectController {
    pub fn open(
        lease: WorkspaceLease,
        name: String,
        user_token: String,
        factory: Box<dyn ChannelFactory>,
        bridge_url: String,
    ) -> Result<Self, E> {
        let project = lease.project().as_str().to_owned();
        let registration = ProjectRegistration {
            project_id: project.clone(),
            name,
            workspace: lease.workspace().into(),
            private_state: lease.private_directory().into(),
        };
        let conversation = ConversationRegistration::default_for(&registration);
        Self::open_conversation(
            Arc::new(lease),
            registration,
            conversation,
            user_token,
            factory,
            bridge_url,
        )
    }

    /// Opens one team under the Project's existing lease. The Project identity
    /// and shared directory stay unchanged; only the private state is scoped.
    pub fn open_conversation(
        lease: Arc<WorkspaceLease>,
        registration: ProjectRegistration,
        identity: ConversationRegistration,
        user_token: String,
        factory: Box<dyn ChannelFactory>,
        bridge_url: String,
    ) -> Result<Self, E> {
        if registration.project_id != lease.project().as_str()
            || registration.workspace != lease.workspace()
            || registration.private_state != lease.private_directory()
            || identity.project_id != registration.project_id
        {
            return Err(E::Forbidden);
        }
        let conversation_lease = if identity.conversation_id == DEFAULT_CONVERSATION {
            None
        } else {
            Some(
                ConversationLease::acquire(lease.clone(), &identity.conversation_id).map_err(
                    |error| match error {
                        prismlab_host::WorkspaceError::AlreadyOwned => E::AlreadyOwned,
                        _ => E::CorruptStore,
                    },
                )?,
            )
        };
        let private_state = conversation_lease
            .as_ref()
            .map(|lease| lease.private_directory())
            .unwrap_or_else(|| lease.private_directory())
            .to_path_buf();
        let project = registration.project_id.clone();
        let dispatcher = fresh_id("dispatcher-")?;
        let principals = Arc::new(RwLock::new(BTreeMap::from([
            (
                user_token,
                Principal {
                    project: project.clone(),
                    subject: "local-user".into(),
                    role: Role::User,
                },
            ),
            (
                dispatcher.clone(),
                Principal {
                    project: project.clone(),
                    subject: "lab-dispatcher".into(),
                    role: Role::Dispatcher,
                },
            ),
        ])));
        let handoff_fence = Arc::new(AtomicBool::new(false));
        let mut application = Application::new(
            Database::open(&private_state.join("lab.sqlite"), lease.project().clone())
                .map_err(app_error)?,
            CollaborationPolicy {
                project: project.clone(),
                principals: principals.clone(),
                handoff_fence: handoff_fence.clone(),
            },
        );
        let conversation_path = private_state.join("collaboration.sqlite");
        let conversation = if application
            .pending_run_turn_admissions()
            .map_err(app_error)?
            .is_empty()
        {
            ConversationStore::open(&conversation_path, &project)?
        } else {
            ConversationStore::open_existing(&conversation_path, &project)?
        };
        crate::run_admission::reconcile_pending(&mut application, &conversation)?;
        let now = crate::materials::now_ms()?;
        application
            .recover_expired(&dispatcher, now)
            .map_err(app_error)?;
        handoff_fence.store(
            conversation.state()?.pending_handoff.is_some(),
            Ordering::SeqCst,
        );
        let mut owner = Self {
            handoff_fence,
            channels: BTreeMap::new(),
            native_commands: BTreeMap::new(),
            native_commands_generation: 0,
            feed: Default::default(),
            mcp_pending_outcomes: BTreeMap::new(),
            factory,
            principals,
            dispatcher,
            application: TrackedApplication {
                inner: application,
                write_generation: 0,
            },
            conversation,
            lease,
            registration,
            conversation_registration: identity,
            conversation_count: Arc::new(AtomicUsize::new(1)),
            private_state,
            _conversation_lease: conversation_lease,
            shared_catalog: None,
            bridge_url,
            shutdown_requested: false,
            summary_projected: BTreeSet::new(),
            lifecycle: Default::default(),
            close_budget: CLOSE_BUDGET,
            return_gather: None,
            recent_failures: RecentFailures::default(),
            held_wakes: BTreeMap::new(),
            feedback_mirrored_through: 0,
            next_outbox_sweep: 0,
            startup_budget: None,
            bridge_route: fresh_id("")?[..16].to_owned(),
            admissions: SharedAdmissionPool::default(),
            unconfirmed_startups: BTreeMap::new(),
            last_tool_error_detail: None,
            evicted: false,
            idle_tick: None,
            observed_feed_rev: 0,
            observed_application_data_version: None,
            external_application_generation: 0,
            read_epoch: std::cell::Cell::new(0),
            read_memory_snapshot: Default::default(),
            read_projections: Default::default(),
            #[cfg(test)]
            full_tick_count: 0,
        };
        if owner.conversation.reopened() {
            owner.converge_after_restart()?;
        }
        owner.reconcile_pending_compactions_on_open()?;
        owner.reconcile_side_questions_on_open()?;
        lifecycle::settle_restarts_on_open(&mut owner.conversation)?;
        owner.initialize_member_source_bindings()?;
        owner.conversation.initialize_coordinator_retry()?;
        owner.reconcile_lab_answers()?;
        owner.reconcile_input_redeliveries()?;
        if owner.conversation.reopened() {
            owner.reconcile_resume_retries_on_open()?;
            owner.reconcile_mcp_calls_on_open()?;
        }
        owner.reconcile_mcp_calls()?;
        owner.reconcile_session_recovery_results()?;
        if owner.conversation.reopened() {
            owner.resume_after_restart()?;
        }
        Ok(owner)
    }

    pub fn private_state(&self) -> &std::path::Path {
        &self.private_state
    }

    /// Existing profile adapters consume a Project descriptor with the runtime
    /// storage root. This copy never enters the Project directory registry.
    pub fn runtime_registration(&self) -> ProjectRegistration {
        ProjectRegistration {
            private_state: self.private_state.clone(),
            ..self.registration.clone()
        }
    }

    pub fn attach_project_catalog(
        &mut self,
        catalog: Arc<Mutex<ProjectRegistry>>,
    ) -> Result<(), E> {
        let registration = catalog
            .lock()
            .map_err(|_| E::Storage)?
            .project(&self.registration.project_id)?;
        if registration.workspace != self.registration.workspace
            || registration.private_state != self.registration.private_state
        {
            return Err(E::Forbidden);
        }
        self.shared_catalog = Some(catalog);
        Ok(())
    }

    pub(crate) fn supports_execution_mode(
        &self,
        instance: &AgentInstance,
        mode: ControlMode,
    ) -> bool {
        self.factory.supports_mode(instance, mode)
    }

    pub fn native_commands_generation(&self) -> u64 {
        self.native_commands_generation
    }

    pub fn coordinator_native_commands(&self) -> Vec<prismlab_host::NativeSlashCommand> {
        let Ok(state) = self.state_shared() else {
            return Vec::new();
        };
        let Some(coordinator) = state.coordinator.as_ref() else {
            return Vec::new();
        };
        if let Some(live) = self
            .native_commands
            .get(&coordinator.instance_id)
            .filter(|commands| !commands.is_empty())
        {
            return live.clone();
        }
        let Some(instance) = state.instances.get(&coordinator.instance_id) else {
            return Vec::new();
        };
        default_native_commands_for_runtime(instance.runtime.as_str())
    }

    pub fn coordinator_compaction_support(&self) -> prismlab_host::CompactionSupport {
        let state = match self.state() {
            Ok(state) => state,
            Err(_) => {
                return prismlab_host::CompactionSupport {
                    supported: false,
                    experimental: false,
                    reason: Some("无法读取主控配置，已保留当前上下文。".into()),
                };
            }
        };
        let Some(coordinator) = state.coordinator.as_ref() else {
            return prismlab_host::CompactionSupport {
                supported: false,
                experimental: false,
                reason: Some("尚未选择主控，无法判断上下文压缩能力。".into()),
            };
        };
        let Some(instance) = state.instances.get(&coordinator.instance_id) else {
            return prismlab_host::CompactionSupport {
                supported: false,
                experimental: false,
                reason: Some("主控实例不可用，已保留当前上下文。".into()),
            };
        };
        let summary_only = coordinator
            .session_id
            .as_ref()
            .and_then(|session| self.channels.get(session))
            .is_some_and(|channel| channel.context.summary_only);
        self.factory
            .compaction_support(instance, state.mode, summary_only)
    }

    /// Replaces [`CLOSE_BUDGET`] for closes that start or continue after this
    /// call. A close that runs out of it is handed to reconciliation.
    pub fn set_close_budget(&mut self, budget: Duration) {
        self.close_budget = budget;
    }

    pub fn state(&self) -> Result<LabState, E> {
        if self.evicted {
            return Err(E::NotFound);
        }
        self.conversation.state()
    }

    pub fn state_shared(&self) -> Result<Arc<LabState>, E> {
        if self.evicted {
            return Err(E::NotFound);
        }
        self.conversation.state_shared()
    }

    pub fn application_write_generation(&self) -> u64 {
        self.application
            .local_write_count()
            .wrapping_add(self.external_application_generation)
    }

    /// Called after a tick or request snapshot: no SQLite query is needed.
    pub fn observed_state_version(&self) -> Option<u64> {
        self.conversation.cached_state_version()
    }

    pub fn read_projection_stamp(&self) -> Result<[u64; 5], E> {
        let (application_writes, application_external) =
            self.application.read_generation().map_err(app_error)?;
        let (conversation_writes, conversation_external) = self.conversation.read_generation()?;
        let memory = json!({
            "shutdown":self.shutdown_requested,
            "handoff":self.handoff_fence.load(Ordering::Acquire),
            "held_wakes":self.held_wakes,
            "native_commands_gen":self.native_commands_generation,
            "capacity":self.admissions.snapshot()?,
            "native_retry":self.native_retry_views(),
            "stops":self.run_stop_states(),
            "channels":self.channels.iter().map(|(id, channel)| json!({
                "id":id,"turn":channel.turn,"ready":channel.ready,"confirmed":channel.confirmed,
                "failed":channel.failed,"closing":channel.closing,"closed":channel.closed,
                "first_turn_pending":channel.first_turn_pending,"stopping":channel.stopping(),
                "parking":channel.parking,"stop_requested":channel.stop_requested,
                "pending":channel.pending.keys().collect::<Vec<_>>(),
                "interrupted":channel.interrupted,
                "steering":channel.channel.steering_target().map(|target| json!({
                    "turn_key":target.turn_key,"native_session":target.native_session.as_str(),
                    "native_turn":target.native_turn,
                })),
            })).collect::<Vec<_>>(),
        });
        {
            let mut previous = self.read_memory_snapshot.borrow_mut();
            if *previous != memory {
                self.read_epoch.set(self.read_epoch.get().wrapping_add(1));
                *previous = memory;
            }
        }
        // Application's mutable-access generation also changes for no-op
        // reconciliation. Persisted projections use actual SQLite writes.
        Ok([
            application_writes,
            application_external,
            conversation_writes,
            conversation_external,
            self.read_epoch.get(),
        ])
    }

    pub fn cached_read_projection(&self, key: &str) -> Result<Option<serde_json::Value>, E> {
        let stamp = self.read_projection_stamp()?;
        Ok(self
            .read_projections
            .borrow()
            .get(key)
            .filter(|(saved, _)| saved == &stamp)
            .map(|(_, value)| value.clone()))
    }

    pub fn cache_read_projection(
        &self,
        key: String,
        stamp: [u64; 5],
        value: serde_json::Value,
    ) -> Result<(), E> {
        if self.read_projection_stamp()? != stamp {
            return Ok(());
        }
        let mut cache = self.read_projections.borrow_mut();
        if cache.len() >= 32 && !cache.contains_key(&key) {
            cache.pop_first();
        }
        cache.insert(key, (stamp, value));
        Ok(())
    }

    pub(crate) fn dispatcher_credential(&self) -> String {
        self.dispatcher.clone()
    }

    pub fn bridge_route(&self) -> &str {
        &self.bridge_route
    }

    pub(crate) fn mint_bridge_token(&self) -> Result<String, E> {
        fresh_id(&format!("bridge-{}-", self.bridge_route))
    }
    pub fn availability(&self, instance: &AgentInstance) -> Availability {
        self.factory.availability(instance)
    }
    #[allow(clippy::type_complexity)]
    pub fn detached_availability(
        &self,
    ) -> Option<Arc<dyn Fn(&AgentInstance) -> Availability + Send + Sync>> {
        self.factory.detached_availability()
    }

    /// The same ordered candidates and retention rule as `team`, without
    /// executable discovery. Tuples are (instance, supports_mode, retain).
    /// The caller includes a candidate when available && supports_mode || retain.
    pub fn team_member_candidates(&self) -> Result<Vec<(AgentInstance, bool, bool)>, E> {
        let state = self.state()?;
        let load = self.worker_load()?;
        let held_members = self
            .channels
            .values()
            .filter(|channel| !channel.closed)
            .filter_map(|channel| {
                channel
                    .worker
                    .as_ref()
                    .map(|worker| worker.instance_id.as_str())
            })
            .chain(
                state
                    .parked_sessions
                    .values()
                    .map(|marker| marker.worker.instance_id.as_str()),
            )
            .chain(
                state
                    .session_resume_retries
                    .values()
                    .map(|row| row.instance_id.as_str()),
            )
            .chain(
                self.unconfirmed_startups
                    .values()
                    .map(|pending| pending.instance_id.as_str()),
            )
            .collect::<BTreeSet<_>>();
        let automatic = state.executor_ids.is_empty();
        let candidates: Vec<&AgentInstance> = if automatic {
            state.instances.values().collect()
        } else {
            state
                .executor_ids
                .iter()
                .filter_map(|id| state.instances.get(id))
                .collect()
        };
        Ok(candidates
            .into_iter()
            .map(|instance| {
                let retain = !automatic
                    || load.get(&instance.instance_id).copied().unwrap_or(0) > 0
                    || held_members.contains(instance.instance_id.as_str());
                (
                    instance.clone(),
                    self.supports_execution_mode(instance, state.mode),
                    retain,
                )
            })
            .collect())
    }

    /// All display candidates, with capability and retention facts captured
    /// while owning this controller. Availability is filled by the reader.
    #[allow(clippy::type_complexity)]
    pub fn team_display_candidates(&self) -> Result<(Team, Vec<(AgentInstance, bool, bool)>), E> {
        let state = self.state_shared()?;
        let candidates = self.team_member_candidates()?;
        let load = self.worker_load()?;
        let coordinator = state
            .coordinator
            .as_ref()
            .map(|value| value.instance_id.as_str());
        let members = candidates
            .iter()
            .map(|(instance, _, _)| {
                let id = &instance.instance_id;
                crate::TeamMember {
                    instance_id: id.clone(),
                    label: instance.label.clone(),
                    runtime: instance.runtime.as_str().into(),
                    model: instance.model.clone(),
                    role_description: instance
                        .role_description
                        .clone()
                        .filter(|text| !text.trim().is_empty()),
                    available: false,
                    active_runs: load.get(id).copied().unwrap_or(0),
                    coordinates: coordinator == Some(id.as_str()),
                    recent_failure: self.recent_failures.reason(id),
                    verified: self.recent_failures.verified(id),
                    checking: self.recent_failures.checking(id),
                    check_notice: self.recent_failures.check_notice(id),
                    response_seconds: self.recent_failures.response_seconds(id),
                    login: self.recent_failures.login(id),
                    login_checking: self.recent_failures.login_checking(id),
                    model_choice: self.member_model_choice(&state, id),
                }
            })
            .collect();
        Ok((
            Team {
                automatic: state.executor_ids.is_empty(),
                members,
                parallel_limit: self.parallel_limit()?,
                return_gather_seconds: self.return_gather_seconds()?,
            },
            candidates,
        ))
    }
    /// Roles this instance can take: a runtime without Lab tools only executes.
    pub fn can_coordinate(&self, instance: &AgentInstance) -> bool {
        self.factory.can_coordinate(instance)
    }
    pub(crate) fn exact_resume(&self, instance: &AgentInstance) -> bool {
        self.factory.exact_resume(instance)
    }
    /// A coordinator must be able to use the Lab tools; checked before any
    /// selection is recorded.
    pub(crate) fn ensure_coordinator_capable(&self, instance: &str) -> Result<(), E> {
        match self.state()?.instances.get(instance) {
            Some(instance) if !self.factory.can_coordinate(instance) => Err(E::Unsupported),
            _ => Ok(()),
        }
    }
    pub fn active(&self) -> bool {
        self.channels
            .values()
            .any(|channel| !channel.closed && channel.turn.is_some())
    }
    pub fn can_stop(&self) -> bool {
        self.channels.values().any(|channel| !channel.closed)
            || !self.unconfirmed_startups.is_empty()
            || self.state().is_ok_and(|state| {
                state
                    .approvals
                    .values()
                    .any(crate::library::mcp_call_unfinished)
            })
    }
    pub fn recovery(&self) -> Result<Option<RecoveryInfo>, E> {
        let state = self.state()?;
        let Some(coordinator) = state.coordinator.as_ref() else {
            return Ok(None);
        };
        let Some(session) = coordinator.session_id.clone() else {
            return Ok(None);
        };
        if self
            .channels
            .get(&session)
            .is_some_and(|channel| !channel.closed)
        {
            return Ok(None);
        }
        let record = self.application.session(&session).map_err(app_error)?;
        let unknown_mcp = crate::library::session_mcp_uncertain(&state, &session);
        let turns = self
            .conversation
            .active_turns()?
            .into_iter()
            .filter(|turn| turn.session_id == session)
            .collect::<Vec<_>>();
        if record.current_attempt().state == prismlab_application::SessionAttemptState::Closed
            && turns.is_empty()
            && !unknown_mcp
        {
            return Ok(None);
        }
        let exact = state
            .instances
            .get(&coordinator.instance_id)
            .is_none_or(|instance| self.factory.exact_resume(instance));
        let available = exact
            && record.native_session_id.is_some()
            && record.intent.instance == coordinator.instance_id;
        Ok(Some(RecoveryInfo {session_id:session,available,reason:if available && unknown_mcp {"已领取的工具服务调用缺少确定结果。确认原进程停止并核对工具调用副作用后，可恢复登记的原会话；旧工具调用不会重放。"} else if available {"上次主控进程或输入处理结果尚未核对。确认原进程已停止并核对副作用后，可恢复登记的原会话；旧输入不会重发。"} else if !exact {NO_EXACT_RESUME} else {"原生会话身份尚未确认，不能自动选取最近会话或另建会话代替恢复。"}.into()}))
    }
    pub fn recover(
        &mut self,
        command: &str,
        expected: u64,
        session: &str,
        stopped: bool,
        checked: bool,
    ) -> Result<(), E> {
        if !stopped || !checked {
            return Err(E::InvalidInput);
        }
        let recovery = self.recovery()?;
        let record = self.application.session(session).map_err(app_error)?;
        let reported_budget = self
            .state()?
            .authorization
            .reported_budget
            .enabled()
            .then(|| self.conversation.reported_budget())
            .transpose()?;
        let turns = self
            .conversation
            .active_turns()?
            .into_iter()
            .filter(|turn| turn.session_id == session)
            .map(|turn| turn.id)
            .collect::<Vec<_>>();
        self.conversation.decide(
            command,
            Some(expected),
            &("recover", session, stopped, checked),
            |state| {
                if recovery
                    .as_ref()
                    .is_none_or(|r| !r.available || r.session_id != session)
                {
                    return Err(E::InvalidTransition);
                }
                if !state.authorization.native_config || !state.authorization.model_calls {
                    return Err(E::AuthorizationRequired);
                }
                if state.authorization.turns_exhausted() {
                    return Err(E::BudgetExhausted);
                }
                if let Some(budget) = &reported_budget {
                    budget.check()?;
                }
                state.recovery_confirmations.insert(
                    command.into(),
                    RecoveryConfirmation {
                        session_id: session.into(),
                        attempt_id: record.current_attempt().id.clone(),
                        turns,
                    },
                );
                state.control = LabControl::Active;
                state.paused_for_shutdown = false;
                state.coordinator_retry = None;
                for approval in state.approvals.values_mut() {
                    if approval.payload["session"] == session {
                        crate::library::invalidate_mcp_approval(
                            approval,
                            "用户已核对旧会话和工具调用副作用，旧请求不重放。",
                            true,
                        );
                    }
                }
                Ok(())
            },
        )?;
        let confirmation = self
            .state()?
            .recovery_confirmations
            .remove(command)
            .ok_or(E::CorruptStore)?;
        self.session_command(format!("{command}-close"),session,SessionCommand::CloseAttempt {attempt:confirmation.attempt_id.clone(),evidence:"User explicitly confirmed prior owned process stopped and uncertain effects checked; old inputs are retained, not replayed.".into()},false)?;
        self.confirm_startup_closed(session, &confirmation.attempt_id);
        self.remove_resume_retry(session, "用户明确确认恢复")?;
        self.conversation.retire_coordinator_retry_notes()?;
        if let Some(channel) = self.channels.get_mut(session) {
            channel.closed = true;
            channel.failed = true;
            channel.admission = None;
        }
        for turn in &confirmation.turns {
            self.conversation
                .update_turn(turn, TurnState::Abandoned, None)?;
            self.invalidate_turn_permissions(turn)?;
        }
        self.conversation
            .inherit_member_recovery_source(&format!("{command}-handoff"), &confirmation.turns)?;
        self.conversation.append(ChatMessage {
            id: format!("{command}-handoff"),
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: None,
            task_id: None,
            run_id: None,
            kind: MessageKind::Status,
            text: "已恢复原会话，可直接继续对话。".into(),
            delivery: MessageDelivery::Processed,
            turn_id: None,
            recipient: None,
            source_outbox: None,
            target_run: None,
        })?;
        Ok(())
    }
    pub fn coordinator_lock_reason(&self) -> Result<Option<String>, E> {
        if self.state()?.pending_handoff.is_some() {
            return Ok(Some("主控交接尚未完成，请重试原确认请求。".into()));
        }
        Ok(self.handoff_blockers()?.first().map(|b| b.detail.clone()))
    }

    /// A roster-only edit (same coordinator and mode, other executors) keeps
    /// the coordinator and its session, so only its own blockers apply.
    fn ensure_selection_unlocked(&self, roster_only: bool) -> Result<(), E> {
        let reason = if roster_only {
            self.roster_lock_reason()?
        } else {
            self.coordinator_lock_reason()?
        };
        if reason.is_some() {
            return Err(E::CoordinatorLocked);
        }
        Ok(())
    }

    pub fn pending_questions(&self) -> Result<Vec<Question>, E> {
        let mut questions = vec![];
        for question in self.state()?.questions.into_values() {
            if question.answer.is_some() || question.closed_reason.is_some() {
                continue;
            }
            if question.native.is_some() && !self.native_question_live(&question)? {
                continue;
            }
            if let Some(task) = &question.task_id
                && self
                    .application
                    .task(&TaskId::new(task.clone()).map_err(|_| E::CorruptStore)?)
                    .map_err(app_error)?
                    .task
                    .control()
                    == TaskControl::Cancelled
            {
                continue;
            }
            questions.push(question);
        }
        Ok(questions)
    }

    /// Inspect already opened channels only. Conflicting model/configuration
    /// views are not combined into a synthetic selector.
    pub fn instance_reasoning_options(
        &self,
        instance: &AgentInstance,
    ) -> Option<prismlab_host::NativeReasoningOptions> {
        let mut found = None;
        for active in self.channels.values().filter(|active| {
            !active.closed
                && active.context.instance.instance_id == instance.instance_id
                && active.context.instance.runtime == instance.runtime
                && active.context.instance.model == instance.model
        }) {
            let Some(options) = active.channel.reasoning_options() else {
                continue;
            };
            if found.as_ref().is_some_and(|previous| previous != &options) {
                return None;
            }
            found = Some(options);
        }
        found
    }

    pub fn put_instance(
        &mut self,
        command: &str,
        expected: u64,
        instance: AgentInstance,
    ) -> Result<AgentInstance, E> {
        self.put_instance_with_instructions(command, expected, instance, None)
    }

    /// Saves the existing instance configuration and its standing instructions
    /// in one decision. `None` preserves instructions; `Some(None)` clears them.
    pub fn put_instance_with_instructions(
        &mut self,
        command: &str,
        expected: u64,
        mut instance: AgentInstance,
        instructions: Option<Option<String>>,
    ) -> Result<AgentInstance, E> {
        self.ensure_handoff_idle()?;
        if let Some(Some(text)) = &instructions {
            valid_text(text)?;
        }
        valid_id(&instance.instance_id)?;
        valid_text(&instance.label)?;
        if let Some(model) = &instance.model {
            valid_text(model)?;
        }
        if !prismlab_runtime::reasoning::valid_reasoning_effort(
            instance.runtime.as_str(),
            instance.reasoning_effort.as_deref(),
        ) {
            return Err(E::InvalidInput);
        }
        if instance.service_tier.is_some() && instance.runtime.as_str() != "codex"
            || (instance.fast_mode.is_some() || instance.ultracode.is_some())
                && instance.runtime.as_str() != "claude"
        {
            return Err(E::InvalidInput);
        }
        instance.service_tier = instance
            .service_tier
            .as_deref()
            .map(|tier| {
                prismlab_host::agent_config::native_models::codex_service_tier(tier)
                    .map(str::to_owned)
                    .ok_or(E::InvalidInput)
            })
            .transpose()?;
        // Derive from the expected immutable revision so direct callers and
        // idempotent HTTP replays preserve the same clear-override semantics.
        let state = self.state()?;
        let previous = state
            .instances
            .get(&instance.instance_id)
            .filter(|item| item.version == expected)
            .or_else(|| {
                state
                    .instance_versions
                    .get(&instance.instance_id)
                    .and_then(|versions| versions.get(&expected))
            })
            .filter(|item| item.runtime == instance.runtime);
        instance.reasoning_native_reset = instance.runtime == AgentRuntime::Codex
            && instance.reasoning_effort.is_none()
            && previous
                .is_some_and(|item| item.reasoning_effort.is_some() || item.reasoning_native_reset);
        let mut request = serde_json::to_value(&instance).map_err(|_| E::InvalidInput)?;
        if let Some(value) = &instructions {
            request["standing_instructions"] = json!(value);
        }
        let id = instance.instance_id.clone();
        let new_model = instance.model.clone();
        let worker_identity_conflict = self.channels.values().any(|channel| {
            !channel.closed
                && channel.worker.is_some()
                && channel.context.instance.instance_id == id
                && channel.role != MessageAuthor::Coordinator
                && (channel.context.instance.runtime != instance.runtime
                    || channel.context.instance.profile != instance.profile)
        });
        let coordinator_targets = self.live_targets(&id, true);
        let mut committed: Option<(Vec<String>, AgentInstance)> = None;
        self.conversation.decide_with_visible_text_message(
            command,
            None,
            &request,
            |state| {
                let Some(previous) = state.instances.get(&id) else {
                    return Ok(None);
                };
                if state
                    .coordinator
                    .as_ref()
                    .is_none_or(|coordinator| coordinator.instance_id != id)
                    || previous.model.as_ref() == new_model.as_ref()
                {
                    return Ok(None);
                }
                let text = match (previous.model.as_deref(), new_model.as_deref()) {
                    (Some(old), Some(new)) => {
                        format!("已将模型从 {old} 切换为 {new}")
                    }
                    (None, Some(new)) => format!("已将模型切换为 {new}"),
                    (Some(old), None) => format!("已将模型从 {old} 切换为原生默认"),
                    (None, None) => return Ok(None),
                };
                Ok(Some(ChatMessage {
                    id: format!("{command}-model-switch"),
                    sequence: 0,
                    author: MessageAuthor::Lab,
                    instance_id: Some(id.clone()),
                    task_id: None,
                    run_id: None,
                    kind: MessageKind::Status,
                    text,
                    delivery: MessageDelivery::Processed,
                    turn_id: None,
                    recipient: None,
                    source_outbox: None,
                    target_run: None,
                }))
            },
            |state| {
                if state.instances.get(&id).map_or(0, |old| old.version) != expected {
                    return Err(E::VersionConflict);
                }
                let previous = state.instances.get(&id);
                // The registered session stays resumable in its private root only
                // with the same runtime and native profile source; a model or label
                // edit keeps it.
                if state
                    .coordinator
                    .as_ref()
                    .is_some_and(|c| c.instance_id == id && c.session_id.is_some())
                    && previous.is_none_or(|previous| {
                        previous.runtime != instance.runtime || previous.profile != instance.profile
                    })
                {
                    return Err(E::CoordinatorLocked);
                }
                let worker_identity_changed = previous.is_none_or(|previous| {
                    previous.runtime != instance.runtime || previous.profile != instance.profile
                });
                if worker_identity_changed && worker_identity_conflict {
                    return Err(E::WorkerInstanceBusy);
                }
                let changed: Vec<String> = previous.map_or_else(Vec::new, |previous| {
                    [
                        ("model", previous.model != instance.model),
                        (
                            "reasoning_effort",
                            previous.reasoning_effort != instance.reasoning_effort,
                        ),
                        (
                            "service_tier",
                            previous.service_tier != instance.service_tier,
                        ),
                        ("fast_mode", previous.fast_mode != instance.fast_mode),
                        ("ultracode", previous.ultracode != instance.ultracode),
                    ]
                    .into_iter()
                    .filter(|(_, changed)| *changed)
                    .map(|(name, _)| name.to_owned())
                    .collect()
                });
                instance.version = expected.checked_add(1).ok_or(E::InvalidInput)?;
                committed = Some((changed, instance.clone()));
                if let Some(previous) = state.instances.get(&id) {
                    state
                        .instance_versions
                        .entry(id.clone())
                        .or_default()
                        .insert(previous.version, previous.clone());
                }
                state
                    .instance_versions
                    .entry(id.clone())
                    .or_default()
                    .insert(instance.version, instance.clone());
                state.instances.insert(id.clone(), instance);
                if let Some(value) = &instructions {
                    match value {
                        Some(text) => {
                            state.instance_instructions.insert(id.clone(), text.clone());
                        }
                        None => {
                            state.instance_instructions.remove(&id);
                        }
                    }
                }
                Ok(())
            },
        )?;
        if let Some((changed, saved_instance)) = committed
            && !changed.is_empty()
            && !coordinator_targets.is_empty()
            && let Err(error) = self.apply_instance_settings_to_coordinators(
                command,
                &id,
                &changed,
                &saved_instance,
                &coordinator_targets,
            )
        {
            let _ = self.record_problem(&format!("保存实例设置后同步运行中主控状态失败：{error}"));
            return Err(error);
        }
        self.state()?.instances.remove(&id).ok_or(E::NotFound)
    }

    /// Removes an automatically assembled (`auto-*`) instance from the active
    /// roster when the user disables that Agent in global team preferences and
    /// the instance has no active runs, open channels, held sessions, explicit
    /// conversation selection, or coordinator role. Past versions remain in
    /// `instance_versions`.
    pub fn prune_idle_auto_instance(
        &mut self,
        command: &str,
        instance_id: &str,
    ) -> Result<bool, E> {
        if !instance_id.starts_with("auto-") {
            return Ok(false);
        }
        self.ensure_handoff_idle()?;
        let state = self.state()?;
        if !state.instances.contains_key(instance_id) {
            return Ok(false);
        }
        if !state.executor_ids.is_empty()
            || state
                .coordinator
                .as_ref()
                .is_some_and(|coordinator| coordinator.instance_id == instance_id)
        {
            return Ok(false);
        }
        let load = self.worker_load()?;
        if load.get(instance_id).copied().unwrap_or(0) > 0 {
            return Ok(false);
        }
        let held =
            self.channels.values().any(|channel| {
                !channel.closed && channel.context.instance.instance_id == instance_id
            }) || state
                .parked_sessions
                .values()
                .any(|marker| marker.worker.instance_id == instance_id)
                || state
                    .session_resume_retries
                    .values()
                    .any(|row| row.instance_id == instance_id)
                || self
                    .unconfirmed_startups
                    .values()
                    .any(|pending| pending.instance_id == instance_id);
        if held {
            return Ok(false);
        }
        let mut removed = false;
        let id = instance_id.to_owned();
        self.conversation.decide(
            command,
            None,
            &json!({"prune_idle_auto_instance": id}),
            |state| {
                if state.executor_ids.is_empty()
                    && state
                        .coordinator
                        .as_ref()
                        .is_none_or(|coordinator| coordinator.instance_id != id)
                    && let Some(previous) = state.instances.remove(&id)
                {
                    state
                        .instance_versions
                        .entry(id.clone())
                        .or_default()
                        .insert(previous.version, previous);
                    removed = true;
                }
                Ok(())
            },
        )?;
        Ok(removed)
    }

    fn apply_instance_settings_to_coordinators(
        &mut self,
        command: &str,
        instance_id: &str,
        changed: &[String],
        saved_instance: &AgentInstance,
        coordinator_targets: &[lifecycle::RestartTarget],
    ) -> Result<(), E> {
        let defaults = self
            .factory
            .resolved_native_controls_in(saved_instance, &self.registration);
        let update = prismlab_host::RuntimeSettingsUpdate {
            model: saved_instance.model.clone(),
            model_changed: changed.iter().any(|item| item == "model"),
            fallback_default_model: if saved_instance.model.is_none() {
                self.factory
                    .resolved_default_model_in(saved_instance, &self.registration)
            } else {
                None
            },
            reasoning_effort: saved_instance.reasoning_effort.clone(),
            reasoning_effort_changed: changed.iter().any(|item| item == "reasoning_effort"),
            service_tier: saved_instance.service_tier.clone(),
            service_tier_changed: changed.iter().any(|item| item == "service_tier")
                || saved_instance.runtime.as_str() == "codex"
                    && saved_instance.service_tier.is_none()
                    && changed.iter().any(|item| item == "model"),
            fallback_default_service_tier: defaults
                .as_ref()
                .and_then(|controls| controls.default_service_tier.clone()),
            fast_mode: saved_instance.fast_mode,
            fast_mode_changed: changed.iter().any(|item| item == "fast_mode")
                || saved_instance.runtime.as_str() == "claude"
                    && saved_instance.fast_mode.is_none()
                    && defaults
                        .as_ref()
                        .and_then(|controls| controls.default_fast_mode)
                        .is_some()
                    && changed.iter().any(|item| item == "model"),
            fallback_default_fast_mode: defaults
                .as_ref()
                .and_then(|controls| controls.default_fast_mode),
            ultracode: saved_instance.ultracode,
            ultracode_changed: changed.iter().any(|item| item == "ultracode")
                || saved_instance.runtime.as_str() == "claude"
                    && saved_instance.ultracode.is_none()
                    && defaults
                        .as_ref()
                        .and_then(|controls| controls.default_ultracode)
                        .is_some()
                    && changed.iter().any(|item| item == "model"),
            fallback_default_ultracode: defaults
                .as_ref()
                .and_then(|controls| controls.default_ultracode),
        };
        let mut restart_needed: BTreeMap<String, Vec<lifecycle::RestartTarget>> = BTreeMap::new();
        let mut applied_categories: BTreeSet<String> = BTreeSet::new();
        let mut recycle_warmups: Vec<String> = Vec::new();
        for target in coordinator_targets {
            let unconfirmed_summary_only = self.channels.get(&target.session_id).and_then(|a| {
                (!a.closed
                    && !a.failed
                    && !a.stopping()
                    && a.turn.is_none()
                    && !a.confirmed
                    && a.context.resume_native.is_none())
                .then_some(a.context.summary_only)
            });
            let is_unconfirmed_warmup = match unconfirmed_summary_only {
                Some(summary_only)
                    if self.factory.parks_idle(saved_instance)
                        && self.never_initialized(&target.session_id)? =>
                {
                    let mode = self.state()?.mode;
                    self.coordinator_batch(instance_id, mode, Some(summary_only))?
                        .1
                        .is_empty()
                }
                _ => false,
            };
            let result = self
                .channels
                .get_mut(&target.session_id)
                .filter(|active| !active.closed)
                .map(|active| active.channel.apply_runtime_settings(&update));
            match result {
                Some(Ok(outcome)) => {
                    let mut session_applied = BTreeSet::new();
                    let mut session_restart = BTreeSet::new();
                    for (name, changed_flag, status) in [
                        (
                            "service_tier",
                            update.service_tier_changed,
                            outcome.service_tier,
                        ),
                        ("fast_mode", update.fast_mode_changed, outcome.fast_mode),
                        ("ultracode", update.ultracode_changed, outcome.ultracode),
                        ("model", update.model_changed, outcome.model),
                        (
                            "reasoning_effort",
                            update.reasoning_effort_changed,
                            outcome.reasoning_effort,
                        ),
                    ] {
                        if !changed_flag {
                            continue;
                        }
                        if matches!(
                            status,
                            Some(
                                prismlab_host::LiveSettingStatus::AppliedNow
                                    | prismlab_host::LiveSettingStatus::NextTurn
                            )
                        ) {
                            session_applied.insert(name.to_owned());
                            applied_categories.insert(name.into());
                        } else if status.is_none() {
                            session_restart.insert(name.to_owned());
                        }
                    }
                    for category in outcome.restart_categories() {
                        session_restart.insert(category);
                    }
                    if let Some(active) = self
                        .channels
                        .get_mut(&target.session_id)
                        .filter(|active| !active.closed)
                    {
                        if !session_applied.is_empty() {
                            apply_confirmed_runtime_fields(
                                &mut active.context.instance,
                                saved_instance,
                                &session_applied,
                            );
                            for cat in &session_applied {
                                active.settings_drift.remove(cat);
                            }
                        }
                        for cat in &session_restart {
                            active.settings_drift.insert(cat.clone());
                        }
                    }
                    if !session_restart.is_empty() && is_unconfirmed_warmup {
                        recycle_warmups.push(target.session_id.clone());
                    } else {
                        for category in session_restart {
                            restart_needed
                                .entry(category)
                                .or_default()
                                .push(target.clone());
                        }
                    }
                }
                Some(Err(_)) | None => {
                    if let Some(active) = self
                        .channels
                        .get_mut(&target.session_id)
                        .filter(|active| !active.closed)
                    {
                        for category in changed {
                            active.settings_drift.insert(category.clone());
                        }
                    }
                    if is_unconfirmed_warmup {
                        recycle_warmups.push(target.session_id.clone());
                    } else {
                        for category in changed {
                            restart_needed
                                .entry(category.clone())
                                .or_default()
                                .push(target.clone());
                        }
                    }
                }
            }
        }
        // An unconfirmed 0-turn background warmup started with an older model
        // must be recycled immediately instead of sitting around with stale
        // launch args or producing passive restart markers.
        for session_id in recycle_warmups {
            let _ = self.close_channel(&session_id);
        }
        let has_stale_marker = self
            .state()?
            .restart_markers
            .get(instance_id)
            .is_some_and(|marker| !marker.native_config);
        if !restart_needed.is_empty() || (has_stale_marker && !applied_categories.is_empty()) {
            self.conversation.decide(
                &format!("{command}-runtime-settings"),
                None,
                &(instance_id, &applied_categories, &restart_needed),
                |state| {
                    if !applied_categories.is_empty()
                        && let Some(marker) = state.restart_markers.get_mut(instance_id)
                        && !marker.native_config
                    {
                        for category in &applied_categories {
                            marker.categories.remove(category);
                        }
                        if marker.categories.is_empty() {
                            state.restart_markers.remove(instance_id);
                        }
                    }
                    for (category, targets) in &restart_needed {
                        lifecycle::mark_restart(
                            state,
                            instance_id,
                            targets.clone(),
                            std::iter::once(category.clone()),
                            None,
                        );
                    }
                    Ok(())
                },
            )?;
        }
        Ok(())
    }

    /// Reconciles any runtime settings drift accumulated on a coordinator
    /// channel (for instance, while the process was booting or after a live
    /// setting rejection) as soon as it becomes ready. Returns `true` if any
    /// runtime setting drift still remains on this channel.
    fn reconcile_coordinator_settings_if_drifted(&mut self, session: &str) -> Result<bool, E> {
        let Some((instance_id, target)) = self.channels.get(session).and_then(|active| {
            (active.role == MessageAuthor::Coordinator
                && active.side_question_id.is_none()
                && !active.closed
                && !active.failed
                && !active.stopping()
                && active.ready)
                .then(|| {
                    (
                        active.context.instance.instance_id.clone(),
                        lifecycle::RestartTarget {
                            session_id: session.to_owned(),
                            attempt_id: active.context.attempt_id.clone(),
                            role: active.role,
                        },
                    )
                })
        }) else {
            return Ok(false);
        };
        let Some(saved_instance) = self.state()?.instances.get(&instance_id).cloned() else {
            return Ok(false);
        };
        let drifted = self
            .channels
            .get(session)
            .map(|active| runtime_settings_drift_categories(active, &saved_instance))
            .unwrap_or_default();
        if drifted.is_empty() {
            return Ok(false);
        }
        let command = fresh_id("reconcile-settings-")?;
        self.apply_instance_settings_to_coordinators(
            &command,
            &instance_id,
            &drifted,
            &saved_instance,
            &[target],
        )?;
        let still_drifted = self
            .channels
            .get(session)
            .filter(|active| !active.closed && !active.failed)
            .is_some_and(|active| {
                !runtime_settings_drift_categories(active, &saved_instance).is_empty()
            });
        Ok(still_drifted)
    }

    fn clear_session_runtime_restart_marker(
        &mut self,
        instance_id: &str,
        session_id: &str,
    ) -> Result<(), E> {
        let should_clear = self
            .state()?
            .restart_markers
            .get(instance_id)
            .is_some_and(|marker| {
                !marker.native_config && marker.targets.iter().any(|t| t.session_id == session_id)
            });
        if !should_clear {
            return Ok(());
        }
        let command = fresh_id("clear-recycled-restart-")?;
        self.conversation
            .decide(&command, None, &(instance_id, session_id), |state| {
                if let Some(marker) = state.restart_markers.get_mut(instance_id)
                    && !marker.native_config
                {
                    marker.targets.retain(|t| t.session_id != session_id);
                    if marker.targets.is_empty() {
                        state.restart_markers.remove(instance_id);
                    }
                }
                Ok(())
            })?;
        Ok(())
    }

    pub fn instance_instructions(&self, instance: &str) -> Result<Option<String>, E> {
        let state = self.state()?;
        if !state.instances.contains_key(instance) {
            return Err(E::NotFound);
        }
        Ok(state.instance_instructions.get(instance).cloned())
    }

    /// Changes instructions without restarting or rewriting native profiles.
    /// Existing sessions receive them on their next admitted Lab turn.
    pub fn set_instance_instructions(
        &mut self,
        command: &str,
        instance: &str,
        instructions: Option<String>,
    ) -> Result<(), E> {
        if let Some(text) = &instructions {
            valid_text(text)?;
        }
        self.conversation.decide(
            command,
            None,
            &("instance_instructions", instance, &instructions),
            |state| {
                if !state.instances.contains_key(instance) {
                    return Err(E::NotFound);
                }
                match &instructions {
                    Some(text) => {
                        state
                            .instance_instructions
                            .insert(instance.into(), text.clone());
                    }
                    None => {
                        state.instance_instructions.remove(instance);
                    }
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    pub fn select_coordinator(
        &mut self,
        command: &str,
        expected: u64,
        instance: &str,
        executors: Vec<String>,
        mode: ControlMode,
    ) -> Result<(), E> {
        if self.conversation.decision_replay(
            command,
            Some(expected),
            &(instance, &executors, mode),
        )? {
            return Ok(());
        }
        if self.legacy_empty_handoff(
            command,
            expected,
            Some(instance.into()),
            executors.clone(),
            mode,
        )? {
            return Ok(());
        }
        let current = self.state()?;
        let same_coordinator = current
            .coordinator
            .as_ref()
            .is_some_and(|coordinator| coordinator.instance_id == instance);
        let mode_changed = current.mode != mode;
        let roster_only = !mode_changed && current.executor_ids != executors && same_coordinator;
        let mode_only = same_coordinator && mode_changed && current.executor_ids == executors;
        if mode_only {
            if current.pending_handoff.is_some() {
                return Err(E::CoordinatorLocked);
            }
        } else {
            self.ensure_selection_unlocked(roster_only)?;
        }
        self.ensure_coordinator_capable(instance)?;
        let previous = current
            .coordinator
            .and_then(|coordinator| coordinator.session_id);
        let id = instance.to_owned();
        // Validate version, roster, and capacity before closing the previous channel
        // or committing the new coordinator so a close failure never leaves
        // `state.coordinator` switched while the old channel stays open.
        if current.version != expected {
            return Err(E::VersionConflict);
        }
        if !current.instances.contains_key(&id)
            || executors
                .iter()
                .any(|id| !current.instances.contains_key(id))
        {
            return Err(E::NotFound);
        }
        if executors.len() > 16
            || executors.iter().collect::<BTreeSet<_>>().len() != executors.len()
        {
            return Err(E::InvalidInput);
        }
        let selected = current.instances.get(&id).ok_or(E::NotFound)?;
        if !roster_only && !self.factory.supports_mode(selected, mode) {
            return Err(E::Unsupported);
        }
        // A mode change belongs to the existing coordinator conversation even
        // when the old channel must apply it at an idle boundary or resume,
        // unless the previous session was only pre-warmed and never ran a turn.
        let uninitialized_previous = previous
            .as_deref()
            .is_some_and(|session| self.never_initialized(session).unwrap_or(false));
        let retain_session =
            roster_only || (same_coordinator && mode_changed && !uninitialized_previous);
        if same_coordinator
            && mode_changed
            && retain_session
            && let Some(session) = previous.as_deref()
            && let Some(active) = self.channels.get(session)
            && !active.closing
            && !active.closed
            && !active.failed
        {
            active.channel.validate_control_mode(mode)?;
        }
        if !retain_session
            && let Some(session) = previous.as_ref()
            && self
                .channels
                .get(session)
                .is_some_and(|channel| !channel.closed)
            && let Err(error) = self.close_channel(session)
        {
            self.record_problem(&error.to_string())?;
            return Err(error);
        }
        // `close_channel` above may advance `state.version` while closing pending
        // permissions; CAS against the caller's `expected` was already enforced
        // before closing the channel, so commit against the current version while
        // preserving `Some(expected)` in `lab_commands` for idempotent replays.
        let commit_version = self.state()?.version;
        self.conversation.decide_with_visible_text_message_cas(
            command,
            Some(commit_version),
            Some(expected),
            &(instance, &executors, mode),
            |state| {
                if state
                    .coordinator
                    .as_ref()
                    .is_some_and(|coordinator| coordinator.instance_id == instance)
                {
                    return Ok(None);
                }
                let Some(new_instance) = state.instances.get(instance) else {
                    return Ok(None);
                };
                let text = new_instance.model.as_deref().map_or_else(
                    || format!("已将主控切换为 {}", new_instance.label),
                    |model| format!("已将主控切换为 {} · {model}", new_instance.label),
                );
                Ok(Some(ChatMessage {
                    id: format!("{command}-coordinator-switch"),
                    sequence: 0,
                    author: MessageAuthor::Lab,
                    instance_id: Some(new_instance.instance_id.clone()),
                    task_id: None,
                    run_id: None,
                    kind: MessageKind::Status,
                    text,
                    delivery: MessageDelivery::Processed,
                    turn_id: None,
                    recipient: None,
                    source_outbox: None,
                    target_run: None,
                }))
            },
            |state| {
                if !state.instances.contains_key(&id)
                    || executors.iter().any(|id| !state.instances.contains_key(id))
                {
                    return Err(E::NotFound);
                }
                if executors.len() > 16
                    || executors.iter().collect::<BTreeSet<_>>().len() != executors.len()
                {
                    return Err(E::InvalidInput);
                }
                state.coordinator = Some(Coordinator {
                    instance_id: id,
                    session_id: if retain_session {
                        previous.clone()
                    } else {
                        None
                    },
                });
                state.executor_ids = executors.clone();
                state.mode = mode;
                state.authorization.complete_initial_setup();
                Ok(())
            },
        )?;
        if same_coordinator
            && mode_changed
            && retain_session
            && let Some(session) = previous.as_deref()
            && let Some(active) = self.channels.get_mut(session)
            && !active.closed
            && !active.failed
        {
            let restart = if active.closing {
                true
            } else {
                active.channel.update_control_mode(mode).unwrap_or(true)
            };
            active.context.mode = mode;
            if restart {
                // The actor advances this close asynchronously. Until it is
                // complete, `schedule` will not write another turn to the old mode.
                active.closing = true;
            }
        }
        Ok(())
    }

    /// Freeze a local-profile edit and its selection version so HTTP retries
    /// continue the same selection after either durable commit.
    pub fn prepare_coordinator_profile(
        &mut self,
        command: &str,
        expected: u64,
        instance: &str,
        profile: Option<serde_json::Value>,
        replace_existing: bool,
    ) -> Result<u64, E> {
        let key = format!("{command}-profile-selection");
        type Saved = (u64, String, Option<AgentInstance>);
        let request: Saved = if let Some(saved) = self.conversation.tool_request::<Saved>(&key)? {
            if saved.0 != expected || saved.1 != instance {
                return Err(E::IdempotencyConflict);
            }
            saved
        } else {
            let state = self.state()?;
            if state.version != expected {
                return Err(E::VersionConflict);
            }
            let mut target = state.instances.get(instance).cloned().ok_or(E::NotFound)?;
            let edit = if (target.profile.is_none() || replace_existing) && profile.is_some() {
                target.profile = profile;
                Some(target)
            } else {
                None
            };
            (expected, instance.into(), edit)
        };
        if let Some(result) = self.conversation.begin_tool(&key, &request)? {
            return result.as_u64().ok_or(E::CorruptStore);
        }
        if let Some(target) = &request.2 {
            self.put_instance(
                &format!("{command}-local-profile"),
                target.version,
                target.clone(),
            )?;
        }
        let selection_version = self.state()?.version;
        self.conversation
            .finish_tool(&key, &serde_json::json!(selection_version))?;
        Ok(selection_version)
    }

    pub fn authorize(
        &mut self,
        command: &str,
        expected: u64,
        native: bool,
        models: bool,
        max_turns: u32,
    ) -> Result<(), E> {
        if max_turns > 10000 {
            return Err(E::InvalidInput);
        }
        self.conversation.decide(
            command,
            Some(expected),
            &(native, models, max_turns),
            |state| {
                if max_turns > 0 && max_turns < state.authorization.used_turns {
                    return Err(E::InvalidInput);
                }
                state.authorization.native_config = native;
                state.authorization.model_calls = models;
                state.authorization.max_turns = max_turns;
                state.authorization.configured = true;
                Ok(())
            },
        )?;
        Ok(())
    }

    /// Replaces the optional reported-use limits explicitly. Legacy authorize
    /// callers keep these limits; neither entry point resumes a paused Lab.
    pub fn authorize_reported_budget(
        &mut self,
        command: &str,
        expected: u64,
        native: bool,
        models: bool,
        max_turns: u32,
        update: impl Into<ReportedBudgetUpdate>,
    ) -> Result<(), E> {
        let update = update.into();
        update.validate()?;
        if max_turns > 10000 {
            return Err(E::InvalidInput);
        }
        self.conversation.decide(
            command,
            Some(expected),
            &("reported_budget", native, models, max_turns, &update),
            |state| {
                if max_turns > 0 && max_turns < state.authorization.used_turns {
                    return Err(E::InvalidInput);
                }
                state.authorization.native_config = native;
                state.authorization.model_calls = models;
                state.authorization.max_turns = max_turns;
                state.authorization.configured = true;
                update.apply(&mut state.authorization.reported_budget);
                Ok(())
            },
        )?;
        self.conversation.reconcile_cost_reservations()?;
        Ok(())
    }

    pub fn configure_without_coordinator(
        &mut self,
        command: &str,
        expected: u64,
        executors: Vec<String>,
        mode: ControlMode,
    ) -> Result<(), E> {
        let request = ("without_coordinator", &executors, mode);
        if self
            .conversation
            .decision_replay(command, Some(expected), &request)?
        {
            return Ok(());
        }
        if self.legacy_empty_handoff(command, expected, None, executors.clone(), mode)? {
            return Ok(());
        }
        let current = self.state()?;
        self.ensure_selection_unlocked(
            current.coordinator.is_none()
                && current.mode == mode
                && current.executor_ids != executors,
        )?;
        if self
            .coordinator_preview(None, executors.clone(), mode)?
            .requires_handoff
        {
            return Err(E::InvalidTransition);
        }
        let previous = self.state()?.coordinator.and_then(|c| c.session_id);
        self.conversation
            .decide(command, Some(expected), &request, |state| {
                if executors.len() > 16
                    || executors.iter().collect::<BTreeSet<_>>().len() != executors.len()
                {
                    return Err(E::InvalidInput);
                }
                if executors.iter().any(|id| !state.instances.contains_key(id)) {
                    return Err(E::NotFound);
                }
                state.coordinator = None;
                state.executor_ids = executors.clone();
                state.mode = mode;
                state.authorization.complete_initial_setup();
                Ok(())
            })?;
        if let Some(session) = previous
            && self.channels.get(&session).is_some_and(|c| !c.closed)
        {
            // A close still stopping is advanced by later ticks.
            let _ = self.close_channel(&session)?;
        }
        Ok(())
    }

    pub fn send(&mut self, command: &str, expected: u64, text: &str) -> Result<(), E> {
        valid_text(text)?;
        let state = self.state()?;
        let coordinator = state.coordinator.ok_or(E::InvalidTransition)?;
        if !state.authorization.native_config || !state.authorization.model_calls {
            return Err(E::AuthorizationRequired);
        }
        // Journal first; replay repairs a crash between the decision and append.
        self.conversation
            .decide(command, Some(expected), &("send", text), |_| Ok(()))?;
        self.conversation.append(ChatMessage {
            id: command.into(),
            sequence: 0,
            author: MessageAuthor::User,
            instance_id: None,
            task_id: None,
            run_id: None,
            kind: MessageKind::Text,
            text: text.into(),
            delivery: MessageDelivery::Queued,
            turn_id: None,
            recipient: Some(coordinator.instance_id),
            source_outbox: None,
            target_run: None,
        })?;
        Ok(())
    }

    pub fn send_with_references(
        &mut self,
        command: &str,
        expected: u64,
        text: &str,
        references: crate::ResolvedMessageReferences,
    ) -> Result<(), E> {
        if references.references.is_empty() {
            return self.send(command, expected, text);
        }
        if self.conversation.reference_send_replay(
            command,
            expected,
            text,
            &references.references,
        )? {
            return Ok(());
        }
        self.validate_user_message_references(&references.references)?;
        self.conversation
            .send_reference_message(command, expected, text, references)
    }

    pub(crate) fn validate_user_message_references(
        &self,
        references: &crate::MessageReferences,
    ) -> Result<(), E> {
        for reference in &references.file_refs {
            self.workspace_file_read_path(&reference.path)
                .map_err(|error| match error {
                    WorkspaceFileReadError::InvalidPath | WorkspaceFileReadError::NotFile => {
                        E::InvalidInput
                    }
                    WorkspaceFileReadError::Forbidden => E::MaterialPathForbidden,
                    _ => E::MaterialSourceUnreadable,
                })?;
        }
        // A named member must be in this conversation's team under the label
        // the user picked; the store's version check closes the race with a
        // team edit made after this read.
        if !references.member_refs.is_empty() {
            let state = self.state()?;
            for named in &references.member_refs {
                let instance = state
                    .instances
                    .get(&named.instance_id)
                    .ok_or(E::Forbidden)?;
                if !self.in_team(&state, &named.instance_id) {
                    return Err(E::Forbidden);
                }
                if instance.label != named.label {
                    return Err(E::ConfigurationChanged);
                }
            }
        }
        for reference in &references.evidence_refs {
            if reference.owner.project_id != self.registration.project_id
                || reference.owner.conversation_id != self.conversation_registration.conversation_id
            {
                return Err(E::Forbidden);
            }
        }
        Ok(())
    }

    pub fn control(&mut self, command: &str, expected: u64, action: &str) -> Result<(), E> {
        if !matches!(action, "pause" | "resume" | "stop") {
            return Err(E::InvalidInput);
        }
        let retry_uninitialized = if action == "resume"
            && self.channels.values().all(|channel| channel.closed)
            && self.conversation.active_turns()?.is_empty()
        {
            let current = self.state()?;
            if current.authorization.used_turns == 0
                && let Some(coordinator) = current.coordinator
                && let Some(session) = coordinator.session_id
            {
                let record = self.application.session(&session).map_err(app_error)?;
                (record.current_attempt().state
                    == prismlab_application::SessionAttemptState::Closed
                    && record.native_session_id.is_none()
                    && record.intent.instance == coordinator.instance_id)
                    .then_some(session)
            } else {
                None
            }
        } else {
            None
        };
        let stop_bindings = if action == "stop" {
            let mut bindings = self
                .channels
                .values()
                .filter(|channel| !channel.closed)
                .map(|channel| ControlBinding {
                    session_id: channel.context.session_id.clone(),
                    attempt_id: channel.context.attempt_id.clone(),
                    turn_id: channel.turn.clone(),
                })
                .collect::<Vec<_>>();
            bindings.extend(self.cold_stop_bindings(&ControlScope::Project)?);
            bindings.extend(self.mcp_stop_bindings(&ControlScope::Project)?);
            bindings
        } else {
            vec![]
        };
        self.conversation
            .decide(command, Some(expected), &("control", action), |state| {
                // The explicit resume decision may retry a startup that never
                // established a native identity or sent any user turn. Keep
                // its closed attempt and the original queued input intact.
                if let Some(session) = retry_uninitialized
                    && let Some(coordinator) = state.coordinator.as_mut()
                    && coordinator.session_id.as_ref() == Some(&session)
                {
                    coordinator.session_id = None;
                }
                state.control = if action == "pause" {
                    LabControl::Paused
                } else {
                    // Stop ends the current work, but unlike pause it leaves
                    // the conversation ready to accept and deliver new input.
                    LabControl::Active
                };
                state.paused_for_shutdown = false;
                if action == "stop" {
                    lifecycle::cancel_scheduled_restarts(state);
                    state.scoped_controls.insert(command.into(), stop_bindings);
                    for approval in state.approvals.values_mut() {
                        crate::library::invalidate_mcp_approval(
                            approval,
                            "用户停止了本对话。",
                            false,
                        );
                    }
                }
                Ok(())
            })?;
        if action == "stop" {
            self.cancel_resume_retries(command, &ControlScope::Project)?;
            self.expire_native_questions()?;
            let ids = self.channels.keys().cloned().collect::<Vec<_>>();
            for id in ids {
                if let Some(channel) = self.channels.get_mut(&id)
                    && !channel.closed
                {
                    channel.stop_requested = true;
                    channel.parking = false;
                }
                // A stopping process is not interrupted again: its close
                // continues, now or on later ticks.
                if self.channels.get(&id).is_some_and(|channel| {
                    !channel.closed
                        && (channel.failed || channel.turn.is_none() || channel.stopping())
                }) {
                    let _ = self.close_channel(&id)?;
                    continue;
                }
                let channel = self.channels.get_mut(&id).ok_or(E::NotFound)?;
                if let Some(turn) = &channel.turn
                    && !channel.closed
                    && !channel.interrupted.contains(turn)
                {
                    let write = channel.channel.interrupt(turn)?;
                    channel.control_writes.insert(write);
                    channel.interrupted.insert(turn.clone());
                }
            }
            for marker in self.state()?.parked_sessions.into_values() {
                self.stop_parked_run(command, &marker.worker.task_id, &marker.worker.run_id)?;
            }
            self.advance_unconfirmed_startups()?;
        }
        Ok(())
    }

    /// Stop targets are explicit. A scoped stop never pauses unrelated work.
    pub fn control_scoped(
        &mut self,
        command: &str,
        expected: u64,
        action: &str,
        scope: ControlScope,
    ) -> Result<(), E> {
        self.control_scoped_with_options(command, expected, action, scope, None)
    }

    pub fn control_scoped_with_options(
        &mut self,
        command: &str,
        expected: u64,
        action: &str,
        scope: ControlScope,
        notify_coordinator: Option<bool>,
    ) -> Result<(), E> {
        if scope == ControlScope::Project {
            return self.control(command, expected, action);
        }
        if action != "stop" {
            return Err(E::InvalidInput);
        }
        self.stop_scope_with_options(command, Some(expected), scope, notify_coordinator)
    }

    /// Stops the sessions of one scope. `expected` is the state version a
    /// user's request was made against; a coordinator stopping a Run it
    /// dispatched has none.
    pub(crate) fn stop_scope(
        &mut self,
        command: &str,
        expected: Option<u64>,
        scope: ControlScope,
    ) -> Result<(), E> {
        self.stop_scope_with_options(command, expected, scope, None)
    }

    pub(crate) fn stop_scope_with_options(
        &mut self,
        command: &str,
        expected: Option<u64>,
        scope: ControlScope,
        notify_coordinator: Option<bool>,
    ) -> Result<(), E> {
        let request = match notify_coordinator {
            Some(notify) => serde_json::json!(["scoped_control", "stop", &scope, notify]),
            None => serde_json::json!(["scoped_control", "stop", &scope]),
        };
        let replay = self
            .conversation
            .decision_replay(command, expected, &request)?;
        let mut bindings = self
            .channels
            .iter()
            .filter(|(_, channel)| {
                !channel.closed
                    && match &scope {
                        ControlScope::Coordinator => {
                            channel.role == MessageAuthor::Coordinator
                                && (channel.turn.is_some() || channel.compacting_approval.is_some())
                        }
                        ControlScope::Run { task_id, run_id } => channel
                            .worker
                            .as_ref()
                            .is_some_and(|w| &w.task_id == task_id && &w.run_id == run_id),
                        ControlScope::Project => false,
                    }
            })
            .map(|(id, channel)| ControlBinding {
                session_id: id.clone(),
                attempt_id: channel.context.attempt_id.clone(),
                turn_id: channel.turn.clone(),
            })
            .collect::<Vec<_>>();
        bindings.extend(self.cold_stop_bindings(&scope)?);
        bindings.extend(self.mcp_stop_bindings(&scope)?);
        let parked = match &scope {
            ControlScope::Run { task_id, run_id } => {
                self.state()?.parked_sessions.values().any(|marker| {
                    &marker.worker.task_id == task_id && &marker.worker.run_id == run_id
                })
            }
            _ => false,
        };
        if bindings.is_empty() && !parked && !replay {
            return Err(E::InvalidTransition);
        }
        self.conversation
            .decide(command, expected, &request, |state| {
                state.scoped_controls.insert(command.into(), bindings);
                if scope == ControlScope::Coordinator {
                    lifecycle::cancel_scheduled_restarts(state);
                }
                if let ControlScope::Run { run_id, .. } = &scope {
                    match notify_coordinator {
                        Some(false) => {
                            state.silent_run_exits.insert(run_id.clone());
                        }
                        Some(true) => {
                            state.silent_run_exits.remove(run_id);
                        }
                        None => {}
                    }
                }
                for approval in state.approvals.values_mut() {
                    if crate::library::mcp_in_scope(approval, &scope) {
                        crate::library::invalidate_mcp_approval(
                            approval,
                            "用户或主控停止了发起请求的工作范围。",
                            false,
                        );
                    }
                }
                Ok(())
            })?;
        let bindings = self
            .state()?
            .scoped_controls
            .remove(command)
            .ok_or(E::CorruptStore)?;
        self.cancel_resume_retries(command, &scope)?;
        self.expire_native_questions()?;
        for binding in bindings {
            let Some((binding_matches, compacting)) =
                self.channels.get(&binding.session_id).map(|channel| {
                    (
                        !channel.closed
                            && channel.context.attempt_id == binding.attempt_id
                            && channel.turn == binding.turn_id,
                        channel.compacting_approval.is_some(),
                    )
                })
            else {
                continue;
            };
            if !binding_matches {
                continue;
            }
            if scope == ControlScope::Coordinator && compacting {
                self.settle_pending_compaction(
                    &binding.session_id,
                    "failed",
                    "用户已停止上下文压缩，当前上下文已保留。",
                )?;
            }
            let channel = self
                .channels
                .get_mut(&binding.session_id)
                .ok_or(E::NotFound)?;
            channel.stop_requested = true;
            channel.parking = false;
            if channel.failed || channel.turn.is_none() || channel.stopping() {
                let _ = self.close_channel(&binding.session_id)?;
            } else if let Some(turn) = channel.turn.clone()
                && !channel.interrupted.contains(&turn)
            {
                let write = channel.channel.interrupt(&turn)?;
                channel.control_writes.insert(write);
                channel.interrupted.insert(turn);
            }
        }
        if let ControlScope::Run { task_id, run_id } = &scope {
            self.stop_parked_run(command, task_id, run_id)?;
        }
        self.advance_unconfirmed_startups()?;
        Ok(())
    }

    pub fn stoppable_scopes(&self) -> Vec<ControlScope> {
        let mut scopes = self
            .channels
            .values()
            .filter(|c| {
                !c.closed
                    && (c.worker.is_some()
                        || c.role == MessageAuthor::Coordinator
                            && (c.turn.is_some() || c.compacting_approval.is_some()))
            })
            .map(|c| match &c.worker {
                Some(w) => ControlScope::Run {
                    task_id: w.task_id.clone(),
                    run_id: w.run_id.clone(),
                },
                None => ControlScope::Coordinator,
            })
            .collect::<Vec<_>>();
        if let Ok(state) = self.state() {
            for approval in state
                .approvals
                .values()
                .filter(|approval| crate::library::mcp_call_unfinished(approval))
            {
                let scope = match (approval.task_id.as_ref(), approval.payload["run"].as_str()) {
                    (Some(task), Some(run)) => ControlScope::Run {
                        task_id: task.clone(),
                        run_id: run.into(),
                    },
                    _ => ControlScope::Coordinator,
                };
                if !scopes.contains(&scope) {
                    scopes.push(scope);
                }
            }
            for marker in state.parked_sessions.values() {
                let scope = ControlScope::Run {
                    task_id: marker.worker.task_id.clone(),
                    run_id: marker.worker.run_id.clone(),
                };
                if !scopes.contains(&scope) {
                    scopes.push(scope);
                }
            }
            for row in state.session_resume_retries.values() {
                let scope = row
                    .worker
                    .as_ref()
                    .map_or(ControlScope::Coordinator, |worker| ControlScope::Run {
                        task_id: worker.task_id.clone(),
                        run_id: worker.run_id.clone(),
                    });
                if !scopes.contains(&scope) {
                    scopes.push(scope);
                }
            }
        }
        for pending in self.unconfirmed_startups.values() {
            let scope = pending
                .worker
                .as_ref()
                .map_or(ControlScope::Coordinator, |worker| ControlScope::Run {
                    task_id: worker.task_id.clone(),
                    run_id: worker.run_id.clone(),
                });
            if !scopes.contains(&scope) {
                scopes.push(scope);
            }
        }
        scopes
    }

    pub fn answer(
        &mut self,
        command: &str,
        id: &str,
        text: &str,
        coordinator: Option<&str>,
    ) -> Result<(), E> {
        if self
            .state()?
            .questions
            .get(id)
            .is_some_and(|question| question.native.is_some())
        {
            return self.answer_native_question(command, id, Some(text), coordinator);
        }
        valid_text(text)?;
        if !self
            .conversation
            .decision_replay(command, None, &("answer", id, text, coordinator))?
        {
            self.ensure_handoff_idle()?;
        }
        let question = self.state()?.questions.remove(id).ok_or(E::NotFound)?;
        if coordinator.is_some() && question.run_id.is_none() && question.native.is_none() {
            return Err(E::Forbidden);
        }
        if !question.options.is_empty()
            && !question.allow_custom
            && !question.options.iter().any(|option| option.label == text)
        {
            return Err(E::InvalidInput);
        }
        let cancelled = if let Some(task) = &question.task_id {
            self.application
                .task(&TaskId::new(task.clone()).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?
                .task
                .control()
                == TaskControl::Cancelled
        } else {
            false
        };
        let answered_at_ms = now_millis()?;
        self.conversation
            .decide(command, None, &("answer", id, text, coordinator), |state| {
                let question = state.questions.get_mut(id).ok_or(E::NotFound)?;
                let answered_by = coordinator
                    .map(|id| format!("coordinator:{id}"))
                    .unwrap_or_else(|| "user".into());
                let effective =
                    question.answer.is_none() && question.closed_reason.is_none() && !cancelled;
                if effective {
                    question.answer = Some(text.into());
                    question.answered_by = Some(answered_by.clone());
                }
                question.answers.push(QuestionAnswer {
                    command_id: command.into(),
                    text: text.into(),
                    answered_by,
                    answered_at_ms,
                    effective,
                });
                Ok(())
            })?;
        let question = self.state()?.questions.remove(id).ok_or(E::NotFound)?;
        let effective = question
            .answers
            .iter()
            .find(|a| a.command_id == command)
            .map(|a| a.effective)
            // A v1 saved answer has no audit timestamp. Its matching replay
            // still repairs delivery without inventing a historical timestamp.
            .unwrap_or_else(|| {
                question.answer.as_deref() == Some(text)
                    && question.answered_by.as_deref()
                        == Some(
                            coordinator
                                .map(|id| format!("coordinator:{id}"))
                                .as_deref()
                                .unwrap_or("user"),
                        )
            });
        self.project_lab_answer(&question, command, text, coordinator, effective)
    }

    pub fn tick(&mut self) -> Result<(), E> {
        if self.scheduler_idle() {
            return Ok(());
        }
        self.idle_tick = None;
        let external = self.application.read_generation().map_err(app_error)?.1;
        if self
            .observed_application_data_version
            .is_some_and(|previous| previous != external)
        {
            self.external_application_generation =
                self.external_application_generation.wrapping_add(1);
        }
        self.observed_application_data_version = Some(external);
        #[cfg(test)]
        {
            self.full_tick_count += 1;
        }
        self.startup_budget = Some(1);
        let result = self.tick_inner();
        self.startup_budget = None;
        result?;
        if self.can_checkpoint_idle()? {
            // Idle fallback also observes writes from a separate SQLite
            // connection; owner writes invalidate immediately in memory.
            self.observed_feed_rev = self.conversation.feed_rev()?;
            self.idle_tick = Some(IdleTick {
                conversation_writes: self.conversation.local_write_count(),
                application_writes: self.application.write_generation,
                checked_at: Instant::now(),
            });
        }
        Ok(())
    }

    /// No SQL or state cloning. Callers can skip feed publication until this
    /// token changes; a full tick observes out-of-band feed revisions too.
    pub fn feed_change_token(&self) -> (u64, u64, u64, u64) {
        (
            self.conversation.local_write_count(),
            self.application_write_generation(),
            self.observed_feed_rev,
            self.native_commands_generation,
        )
    }

    /// True only while the last complete idle check is still current. Public
    /// Application mutations and every ConversationStore write break it before
    /// the next tick, including mutations through the exposed store handles.
    pub fn scheduler_idle(&self) -> bool {
        !self.evicted
            && !self.shutdown_requested
            && !self.handoff_fence.load(Ordering::SeqCst)
            && self.channels.values().all(|channel| {
                channel.closed && channel.turn.is_none() && channel.retained.is_empty()
            })
            && self.unconfirmed_startups.is_empty()
            && self.mcp_pending_outcomes.is_empty()
            && self.return_gather.is_none()
            && self.idle_tick.as_ref().is_some_and(|idle| {
                idle.checked_at.elapsed() < IDLE_TICK_INTERVAL
                    && idle.conversation_writes == self.conversation.local_write_count()
                    && idle.application_writes == self.application.write_generation
            })
    }

    fn can_checkpoint_idle(&self) -> Result<bool, E> {
        if self.evicted
            || self.shutdown_requested
            || self.handoff_fence.load(Ordering::SeqCst)
            || self.channels.values().any(|channel| {
                !channel.closed || channel.turn.is_some() || !channel.retained.is_empty()
            })
            || !self.unconfirmed_startups.is_empty()
            || !self.mcp_pending_outcomes.is_empty()
            || self.return_gather.is_some()
            || !self.held_wakes.is_empty()
        {
            return Ok(false);
        }
        let state = self.state()?;
        if state.pending_handoff.is_some()
            || !state.pending_compactions.is_empty()
            || !state.session_resume_retries.is_empty()
            || !state.worker_resumes.is_empty()
            || !state.input_redeliveries.is_empty()
            || !state.session_recoveries.is_empty()
            || state.coordinator_session_recovery.is_some()
            || !state.context_reground_pending.is_empty()
            || state.summary_reports.values().any(|report| {
                matches!(
                    report.status,
                    crate::SummaryReportStatus::AwaitingResult
                        | crate::SummaryReportStatus::Pending
                )
            })
            || state.restarts.values().any(|restart| {
                matches!(
                    restart.state,
                    RestartState::Scheduled | RestartState::Restarting
                )
            })
            || state.coordinator_retry.as_ref().is_some_and(|retry| {
                !matches!(
                    retry.phase,
                    crate::CoordinatorRetryPhase::Exhausted | crate::CoordinatorRetryPhase::Blocked
                )
            })
            || state
                .executor_retries
                .values()
                .any(|retry| retry.due_ms.is_some())
            || state
                .side_questions
                .values()
                .any(|question| question.status == crate::SideQuestionStatus::Asking)
            || state.approvals.values().any(|approval| {
                crate::library::mcp_call_unfinished(approval)
                    || (approval.payload["resolved"] != true
                        && approval.payload["invalidated"] != true
                        && ((approval.decision.is_none()
                            && (approval.payload["automatic"] == true
                                || approval.payload["fine_auto_pending"] == true
                                || approval.payload["lab_bridge_auto"] == true
                                || approval.payload["auto_denied_invalid_args"] == true))
                            || matches!(
                                approval.payload["response_delivery"].as_str(),
                                Some("not_queued" | "queued" | "reconcile")
                            )))
            })
            || state.questions.values().any(|question| {
                question.native.as_ref().is_some_and(|native| {
                    native.response_delivery == crate::NativeQuestionDelivery::Saved
                })
            })
            || self.conversation.has_scheduler_work()?
            || self.exit_input_view()?.effective_pending_inputs > 0
            || !self
                .application
                .pending_run_turn_admissions()
                .map_err(app_error)?
                .is_empty()
            || !self
                .application
                .pending_fact_page(None, 1)
                .map_err(app_error)?
                .items
                .is_empty()
        {
            return Ok(false);
        }
        for kind in [
            prismlab_application::MessageKind::Execute,
            prismlab_application::MessageKind::AdoptRevision,
            prismlab_application::MessageKind::Stop,
            prismlab_application::MessageKind::Feedback,
        ] {
            if !self
                .application
                .queued_page(kind, None, None, 1)
                .map_err(app_error)?
                .items
                .is_empty()
            {
                return Ok(false);
            }
        }
        for delivery in [
            prismlab_application::DeliveryState::Claimed,
            prismlab_application::DeliveryState::Writing,
            prismlab_application::DeliveryState::Written,
            prismlab_application::DeliveryState::Reconcile,
        ] {
            if !self
                .application
                .outbox_page(delivery, None, 1)
                .map_err(app_error)?
                .items
                .is_empty()
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(crate) fn take_startup_permit(&mut self) -> Result<(), E> {
        if let Some(remaining) = &mut self.startup_budget {
            if *remaining == 0 {
                return Err(E::Busy);
            }
            *remaining -= 1;
        }
        Ok(())
    }

    fn tick_inner(&mut self) -> Result<(), E> {
        // Rebuilt below by the wakes this tick holds; a paused or exhausted
        // conversation shows no stale reason.
        self.held_wakes.clear();
        // A display write that failed last tick is not lost silently.
        self.flush_feed()?;
        self.reconcile_mcp_calls()?;
        self.reconcile_input_redeliveries()?;
        self.reconcile_session_recovery_results()?;
        // Ledger repair alone neither wakes channels nor restores authorization.
        // It must run even when a pending input exhausts a Run or the Lab pauses.
        crate::run_admission::reconcile_pending(&mut self.application, &self.conversation)?;
        self.notify_due_native_quota()?;
        if self.state()?.pending_handoff.is_some() {
            // Under the fence only a close in progress (the old coordinator's)
            // advances; the handoff completes on the user's retried request.
            return self.advance_closes();
        }
        self.reconcile_lab_answers()?;
        self.repair_denial_reason_returns()?;
        let ids = self.channels.keys().cloned().collect::<Vec<_>>();
        for id in ids {
            // A stopping channel's output arrives with its shutdown reports.
            if self
                .channels
                .get(&id)
                .is_some_and(|c| c.failed || c.closed || c.stopping())
            {
                continue;
            }
            let active = self.channels.get_mut(&id).ok_or(E::NotFound)?;
            let events = active.channel.poll(32)?;
            // Frames that become no event still show the process is talking:
            // a long file being generated streams for minutes without one.
            if let Some(at) = active.channel.last_output() {
                active.last_event = active.last_event.max(at);
            }
            if active.channel.needs_mode_restart() {
                active.closing = true;
            }
            self.observe_tool_projection(&id)?;
            self.observe_native_menu(&id)?;
            self.channels
                .get_mut(&id)
                .ok_or(E::NotFound)?
                .retained
                .extend(events);
            while let Some(event) = self
                .channels
                .get(&id)
                .and_then(|channel| channel.retained.front().cloned())
            {
                let side_question = match self.channels.get(&id).map(ActiveChannel::channel_role) {
                    Some(ChannelRole::SideQuestion { exchange_id }) => Some(exchange_id),
                    _ => None,
                };
                if side_question.is_some() {
                    self.channels
                        .get_mut(&id)
                        .ok_or(E::NotFound)?
                        .retained
                        .pop_front();
                }
                let result = match side_question.as_deref() {
                    Some(exchange_id) => self.side_question_event(&id, exchange_id, event.clone()),
                    None => self.event(&id, event.clone()),
                };
                if let Err(error) = result {
                    let active = self.channels.get_mut(&id).ok_or(E::NotFound)?;
                    if side_question.is_some() {
                        active.retained.push_front(event);
                    }
                    active.failed = true;
                    return Err(error);
                }
                if side_question.is_none() {
                    self.channels
                        .get_mut(&id)
                        .ok_or(E::NotFound)?
                        .retained
                        .pop_front();
                }
            }
            // One write and one revision per changed display record per tick.
            self.flush_feed()?;
        }
        self.advance_context_compaction_timeouts()?;
        self.close_finished_workers()?;
        self.advance_closes()?;
        self.advance_unconfirmed_startups()?;
        self.reconcile_member_source_intents()?;
        // Before scheduling: a due restart precedes the next turn. It starts
        // processes only, so it also runs while the Project is paused.
        self.process_restarts()?;
        self.retire_dead_deliveries()?;
        self.stop_tasks()?;
        self.finish_stopped_parked_sessions()?;
        self.notice_quiet_executors()?;
        self.retry_lead_turn()?;
        self.retry_executor_turns()?;
        self.expire_native_questions()?;
        self.reconcile_facts()?;
        self.collect_feedback()?;
        self.collect_revision_inputs()?;
        self.reconcile_run_dispatch_inputs()?;
        self.retry_session_resumes()?;
        // Completing a previously admitted decision does not consume a new
        // model turn. This recovery also runs at the last authorized turn.
        self.recover_summary_decisions()?;
        self.recover_current_inputs()?;
        self.process_scheduled_checks()?;
        // Receipt recovery is local and remains available while paused;
        // undecided execution still observes the ordinary admission gates.
        self.reconcile_rule_exceptions()?;
        let state = self.state()?;
        if state.control != LabControl::Active || self.shutdown_requested {
            self.release_idle_admissions()?;
            return Ok(());
        }
        if !state.authorization.native_config || !state.authorization.model_calls {
            return Ok(());
        }
        // An Automatic-mode request that arrived while the Lab could not
        // approve it (for example while paused) is approved once it can be.
        self.retry_automatic_approvals()?;
        self.retry_fine_permissions()?;
        self.deliver_saved_native_answers()?;
        if state.authorization.turns_exhausted() {
            return Ok(());
        }
        if state.authorization.reported_budget.enabled()
            && self.conversation.reported_budget()?.blocked()
        {
            return Ok(());
        }
        if let Some(coordinator) = state.coordinator {
            self.schedule_coordinator(coordinator, state.mode)?;
        }
        if !self.execution_permitted()? {
            return Ok(());
        }
        for (session, worker) in self.state()?.worker_resumes {
            let worker = self.member_worker_for_input(&worker)?;
            if let Some(reason) = self.worker_input_hold(&worker)? {
                self.held_wakes.insert(worker.run_id.clone(), reason);
                self.note_member_worker_hold(&worker, reason)?;
                continue;
            }
            if self.channels.get(&session).is_some_and(|c| !c.closed) {
                continue;
            }
            let record = self.application.session(&session).map_err(app_error)?;
            if record.current_attempt().state != prismlab_application::SessionAttemptState::Closed {
                continue;
            }
            // The user confirmed this resume, so it may use the slot kept for
            // the user's own input. A held resume stays requested.
            if self.executor_slots_used() >= self.executor_slot_limit(true)? {
                self.held_wakes
                    .insert(worker.run_id.clone(), "input_parallel_limit");
                continue;
            }
            let instance = self.worker_admission_instance(&worker.instance_id, Some(&worker))?;
            if let Some(reason) = self.prepare_process_capacity(&instance, true)? {
                self.held_wakes.insert(worker.run_id.clone(), reason);
                continue;
            }
            match self.resume_channel(&session, Some(worker.clone()), false) {
                Ok(()) => {}
                Err(error) if error.independent_review_hold_reason().is_some() => {
                    self.note_member_worker_hold(&worker, error.code())?;
                    continue;
                }
                Err(E::MemberAssignmentRequired) => {
                    self.note_member_worker_hold(&worker, "member_assignment")?;
                    continue;
                }
                Err(E::MemberAssignmentSourcePending) => {
                    self.note_member_worker_hold(&worker, "member_source_pending")?;
                    continue;
                }
                Err(E::Busy) => {
                    self.held_wakes.insert(
                        worker.run_id.clone(),
                        self.admission_reason(&instance, true, true)?
                            .unwrap_or_else(|| self.session_capacity_reason()),
                    );
                    continue;
                }
                Err(error @ (E::Storage | E::CorruptStore)) => return Err(error),
                Err(error) => {
                    self.failed_queued_resume(&session, &worker, error)?;
                    continue;
                }
            }
            self.conversation.decide(
                &format!("{}-recovery-started", record.current_attempt().id),
                None,
                &session,
                |state| {
                    state.worker_resumes.remove(&session);
                    Ok(())
                },
            )?;
        }
        self.resume_parked_sessions()?;
        // First turns of sessions that already took a slot when they started;
        // then input for existing sessions, the user's own input first; then
        // new launches. Every turn except a first turn counts toward the
        // parallel limit; input the user wrote may use one slot above it.
        let first_turns = self
            .channels
            .iter()
            .filter(|(_, c)| c.worker.is_some() && c.first_turn_pending && !c.closed)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        for session in first_turns {
            if !self.execution_permitted()? {
                break;
            }
            self.schedule(&session)?;
        }
        let mut wakes = vec![];
        for (id, channel) in &self.channels {
            let Some(worker) = &channel.worker else {
                continue;
            };
            if channel.first_turn_pending
                || !channel.ready
                || channel.turn.is_some()
                || channel.closed
                || channel.failed
                || channel.closing
                || channel.stopping()
            {
                continue;
            }
            // Only an ordering key: the gate in `schedule` decides from the
            // actual batch. Input that is only a revision has no queued row.
            let (user, oldest) = self
                .conversation
                .queued_input_key(&channel.context.instance.instance_id, &worker.run_id)?
                .unwrap_or((false, u64::MAX));
            wakes.push((std::cmp::Reverse(user), oldest, id.clone()));
        }
        wakes.sort();
        for (_, _, session) in wakes {
            if !self.execution_permitted()? {
                break;
            }
            self.schedule(&session)?;
        }
        let mut unstarted = vec![];
        for assignment in self.worker_assignments()? {
            let assignment = self.member_worker_for_input(&assignment)?;
            if !self.execution_permitted()? {
                break;
            }
            if assignment.session_id.is_none() {
                if let Some(reason) = self.worker_input_hold(&assignment)? {
                    self.held_wakes.insert(assignment.run_id.clone(), reason);
                    self.note_member_worker_hold(&assignment, reason)?;
                } else {
                    unstarted.push(assignment);
                }
            }
        }
        let mut occupied = self.executor_slots_used();
        for assignment in unstarted {
            // Beyond the parallel limit, or with the session table full, an
            // assignment stays queued and starts in a later tick. Capacity is
            // tested before the launch so that every launch error is reported.
            if occupied >= self.parallel_limit()? || !self.execution_permitted()? {
                break;
            }
            let instance =
                self.worker_admission_instance(&assignment.instance_id, Some(&assignment))?;
            if let Some(reason) = self.prepare_process_capacity(&instance, true)? {
                self.held_wakes.insert(assignment.run_id.clone(), reason);
                continue;
            }
            match self.try_start_channel(
                &assignment.instance_id,
                MessageAuthor::Executor,
                Some(assignment.clone()),
                false,
            ) {
                Ok(Ok(session)) => {
                    occupied += 1;
                    self.schedule(&session)?;
                }
                // One member that cannot be launched ends its own Run and is
                // reported to the coordinator; the others keep working.
                Ok(Err(refusal)) => self.end_unlaunched_run(&assignment, refusal)?,
                Err(error) if error.independent_review_hold_reason().is_some() => {
                    self.note_member_worker_hold(&assignment, error.code())?;
                }
                Err(E::MemberAssignmentRequired) => {
                    self.note_member_worker_hold(&assignment, "member_assignment")?;
                }
                Err(E::MemberAssignmentSourcePending) => {
                    self.note_member_worker_hold(&assignment, "member_source_pending")?;
                }
                Err(E::Busy) => {
                    self.held_wakes.insert(
                        assignment.run_id.clone(),
                        self.admission_reason(&instance, true, true)?
                            .unwrap_or_else(|| self.session_capacity_reason()),
                    );
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub(crate) fn eligible_inputs(
        &self,
        instance: &str,
        run: Option<&str>,
    ) -> Result<Vec<ChatMessage>, E> {
        let mut messages = vec![];
        let mut task_controls = BTreeMap::new();
        let mut after = None;
        loop {
            let page = self.conversation.pending_for_after(
                instance,
                run,
                after,
                crate::wake::PENDING_WINDOW as u16,
            )?;
            let exhausted = page.len() < crate::wake::PENDING_WINDOW;
            // Advance over held inputs too. The cursor is local to this
            // decision, so resuming a Task still starts at its oldest input.
            after = page.last().map(|message| message.sequence);
            for message in page {
                if !self.scheduled_check_input_allowed(&message)? {
                    continue;
                }
                if let Some(task) = &message.task_id {
                    let control = match task_controls.get(task) {
                        Some(control) => *control,
                        None => {
                            let control = self
                                .application
                                .task(&TaskId::new(task).map_err(|_| E::CorruptStore)?)
                                .map_err(app_error)?
                                .task
                                .control();
                            task_controls.insert(task.clone(), control);
                            control
                        }
                    };
                    if control != TaskControl::Active
                        && !(control == TaskControl::Cancelled
                            && run.is_none()
                            && self.material_comment_handling_for(&message, instance)?)
                    {
                        continue;
                    }
                }
                messages.push(message);
                if messages.len() == crate::wake::PENDING_WINDOW {
                    return Ok(messages);
                }
            }
            if exhausted {
                break;
            }
        }
        Ok(messages)
    }

    pub(crate) fn execution_permitted(&self) -> Result<bool, E> {
        let state = self.state()?;
        Ok(!self.shutdown_requested
            && state.control == LabControl::Active
            && state.authorization.native_config
            && state.authorization.model_calls
            && !state.authorization.turns_exhausted()
            && (!state.authorization.reported_budget.enabled()
                || !self.conversation.reported_budget()?.blocked()))
    }

    pub(crate) fn coordinator_batch(
        &self,
        instance: &str,
        mode: ControlMode,
        fixed_mode: Option<bool>,
    ) -> Result<(bool, Vec<ChatMessage>), E> {
        // Progress-only feedback does not start a turn by itself (`wake`).
        // 2026-12-03 user decision: both Automatic and Fine modes wake the
        // live coordinator session directly when executor feedback arrives
        // instead of killing it to restart in tool-free `SummaryOnly` mode.
        // Fine mode still enforces native tool approvals and Lab dispatch/
        // revision approvals on every action the coordinator takes. Only an
        // already-open unconfirmed `SummaryOnly` channel (`fixed_mode == Some(true)`)
        // stays on the structured summary path.
        let _ = mode;
        if fixed_mode != Some(true) {
            // Direct user text is selected first, so a burst of executor
            // returns cannot push it to a later turn; the batch is then read
            // in queue order.
            let direct = self.conversation.pending_direct(instance)?;
            let mut candidates = direct.clone();
            candidates.extend(
                self.eligible_inputs(instance, None)?
                    .into_iter()
                    .filter(|m| !direct.iter().any(|d| d.id == m.id)),
            );
            let mut batch =
                self.wake_batch(self.coordinator_retry_candidates(instance, candidates)?)?;
            batch.sort_by_key(|m| m.sequence);
            return Ok((false, self.coordinator_retry_inputs(instance, batch)?));
        }
        let direct = self.conversation.pending_direct(instance)?;
        if fixed_mode == Some(false) || fixed_mode.is_none() && !direct.is_empty() {
            let direct = self.coordinator_retry_candidates(instance, direct)?;
            return Ok((false, self.coordinator_retry_inputs(instance, direct)?));
        }
        Ok((
            true,
            self.coordinator_retry_inputs(
                instance,
                self.wake_batch(
                    self.coordinator_retry_candidates(
                        instance,
                        self.eligible_inputs(instance, None)?
                            .into_iter()
                            .filter(|m| {
                                !(m.author == MessageAuthor::User
                                    && m.kind == MessageKind::Text
                                    && m.task_id.is_none()
                                    && m.run_id.is_none()
                                    && m.source_outbox.is_none())
                            })
                            .collect(),
                    )?,
                )?,
            )?,
        ))
    }

    fn schedule_coordinator(
        &mut self,
        coordinator: Coordinator,
        mode: ControlMode,
    ) -> Result<(), E> {
        let state = self.state()?;
        if coordinator
            .session_id
            .as_ref()
            .is_some_and(|session| state.session_resume_retries.contains_key(session))
        {
            return Ok(());
        }
        if let Some(session) = &coordinator.session_id
            && self.restart_barrier(session)?
        {
            return Ok(());
        }
        if let Some(session) = &coordinator.session_id
            && self
                .channels
                .get(session)
                .is_some_and(|c| c.turn.is_some() && !c.closed)
        {
            return Ok(());
        }
        let fixed_start = coordinator
            .session_id
            .as_ref()
            .and_then(|session| self.channels.get(session))
            .filter(|c| !c.closed && !c.failed && !c.confirmed && c.context.resume_native.is_none())
            .map(|c| c.context.summary_only);
        let (summary_only, messages) =
            self.coordinator_batch(&coordinator.instance_id, mode, fixed_start)?;
        let Some(first) = messages.first() else {
            return Ok(());
        };
        if self.usage_reservation_hold(&coordinator.instance_id, None)? {
            return Ok(());
        }
        if self.needs_coordinator_wakeup_confirmation(&messages)? {
            self.return_gather = None;
            return Ok(());
        }
        // The coordinator is idle; gather close-by returns before its next turn.
        let actionable = self.actionable_inputs(&messages)?;
        let gather = self.track_returns(first.sequence, actionable.len());
        self.return_gather = Some(gather);
        if self.holds_returns(&gather, &actionable)? {
            return Ok(());
        }
        let needs_process = coordinator.session_id.as_ref().is_none_or(|session| {
            self.channels
                .get(session)
                .is_none_or(|channel| channel.closed || channel.failed)
        });
        let admission_instance = coordinator
            .session_id
            .as_ref()
            .and_then(|session| self.channels.get(session))
            .filter(|channel| !channel.closed)
            .map(|channel| channel.context.instance.clone())
            .map_or_else(
                || self.worker_admission_instance(&coordinator.instance_id, None),
                Ok,
            )?;
        let capacity = if needs_process {
            self.prepare_process_capacity(&admission_instance, false)?
        } else {
            self.admission_reason(&admission_instance, false, true)?
        };
        if capacity.is_some() {
            return Ok(());
        }
        let state = self.state()?;
        let instance = state
            .instances
            .get(&coordinator.instance_id)
            .ok_or(E::NotFound)?;
        let existing_summary = coordinator
            .session_id
            .as_ref()
            .and_then(|s| self.channels.get(s))
            .is_some_and(|c| !c.closed && !c.failed && c.context.summary_only);
        if summary_only && !existing_summary && !self.factory.supports_summary_only(instance) {
            self.conversation.append(ChatMessage {
                id: format!("summary-unavailable-{}", first.sequence), sequence: 0,
                author: MessageAuthor::Lab, instance_id: Some(instance.instance_id.clone()),
                // No Run: this asks the user to act in the main conversation, and the main
                // feed omits undelivered Run-bound Lab status (the Run card carries that).
                task_id: first.task_id.clone(), run_id: None, kind: MessageKind::Status,
                text: "此实例尚不支持受限纯总结；反馈已保存待处理，未以有工具的精细模式自动续轮。可以查看材料，或给主控发送明确的直接指令；直接输入仍受精细工具审批约束。".into(),
                delivery: MessageDelivery::Processed, turn_id: None, recipient: None, source_outbox: None, target_run: None,
            })?;
            return Ok(());
        }
        let session = if let Some(session) = coordinator.session_id {
            let instance_snapshot = instance.clone();
            let restart_deferred = state
                .restarts
                .get(&instance_snapshot.instance_id)
                .is_some_and(|request| request.state == RestartState::Deferred);
            if !restart_deferred {
                let has_runtime_marker = state
                    .restart_markers
                    .get(&instance_snapshot.instance_id)
                    .is_some_and(|marker| {
                        !marker.native_config
                            && marker.targets.iter().any(|t| t.session_id == session)
                    });
                let (live_idle, is_ready, initial_drift) = self
                    .channels
                    .get(&session)
                    .map(|c| {
                        let idle = !c.closed && !c.failed && !c.stopping() && c.turn.is_none();
                        let drift = idle
                            && (has_runtime_marker
                                || !runtime_settings_drift_categories(c, &instance_snapshot)
                                    .is_empty());
                        (idle, c.ready, drift)
                    })
                    .unwrap_or((false, false, false));
                if live_idle && initial_drift {
                    if is_ready {
                        let _ = self.reconcile_coordinator_settings_if_drifted(&session)?;
                    }
                    let never_init = self.never_initialized(&session)?;
                    let still_drifted = self
                        .channels
                        .get(&session)
                        .filter(|c| !c.closed && !c.failed && !c.stopping() && c.turn.is_none())
                        .map(|c| {
                            let drift = !runtime_settings_drift_categories(c, &instance_snapshot)
                                .is_empty();
                            let can_recycle = self.factory.parks_idle(&instance_snapshot)
                                && (never_init
                                    || (c.confirmed
                                        && self.factory.exact_resume(&instance_snapshot)));
                            (drift, can_recycle)
                        });
                    if matches!(still_drifted, Some((true, true))) {
                        let closure = self.close_channel(&session)?;
                        self.clear_session_runtime_restart_marker(
                            &instance_snapshot.instance_id,
                            &session,
                        )?;
                        if closure == Closure::Stopping || !self.execution_permitted()? {
                            return Ok(());
                        }
                    }
                }
            }
            let switch = self.channels.get(&session).is_some_and(|c| {
                !c.closed && !c.failed && !c.stopping() && c.context.summary_only != summary_only
            });
            if switch
                && (self.close_channel(&session)? == Closure::Stopping
                    || !self.execution_permitted()?)
            {
                return Ok(());
            }
            if self
                .channels
                .get(&session)
                .is_none_or(|c| c.failed || c.closed)
            {
                if self.recovery()?.is_some() {
                    return Ok(());
                }
                let has_session_recovery = self
                    .recovery_items()?
                    .iter()
                    .any(|recovery| recovery.session_id == session);
                let settled_legacy_launch =
                    has_session_recovery && self.settle_prelaunch_reconcile_ghost(&session)?;
                if (!settled_legacy_launch
                    && self
                        .recovery_items()?
                        .iter()
                        .any(|recovery| recovery.session_id == session))
                    || self.coordinator_stopping()
                {
                    return Ok(());
                }
                let started = if self.never_initialized(&session)? {
                    self.launch_coordinator_creation(Some(session.clone()), summary_only)
                        .map(|_| ())
                } else {
                    self.resume_coordinator(&session, summary_only)
                };
                match started {
                    Err(E::Busy) => return Ok(()),
                    Err(error) if self.state()?.pending_compactions.contains_key(&session) => {
                        self.settle_pending_compaction(
                            &session,
                            "failed",
                            "主控会话无法精确恢复，已保留原上下文。",
                        )?;
                        if matches!(error, E::Storage | E::CorruptStore) {
                            return Err(error);
                        }
                        return Ok(());
                    }
                    result => result?,
                }
            }
            session
        } else {
            if self.coordinator_stopping() {
                return Ok(());
            }
            match self.start_channel(
                &coordinator.instance_id,
                MessageAuthor::Coordinator,
                None,
                summary_only,
            ) {
                Err(E::Busy) => return Ok(()),
                result => result?,
            }
        };
        self.schedule(&session)
    }

    /// Close only the legacy Reconcile rows written by the failed-launch
    /// branches below. The audit command ID identifies that exact path; a
    /// Reconcile state by itself never proves that process ownership ended.
    fn settle_prelaunch_reconcile_ghost(&mut self, session: &str) -> Result<bool, E> {
        let record = self.application.session(session).map_err(app_error)?;
        let attempt = record.current_attempt().clone();
        if attempt.state != prismlab_application::SessionAttemptState::Reconcile
            || !self
                .application
                .session_audit(session)
                .map_err(app_error)?
                .iter()
                .any(|audit| {
                    audit.operation == "mark_interrupted"
                        && audit.command_id == format!("{}-failed", attempt.id)
                })
        {
            return Ok(false);
        }

        let active_process = self
            .channels
            .get(session)
            .is_some_and(|channel| !channel.closed);
        let active_turn = self
            .conversation
            .active_turns()?
            .iter()
            .any(|turn| turn.session_id == session);
        let confirmed_ready = self
            .conversation
            .attempt_observation(&attempt.id)?
            .is_some_and(|observation| observation.confirmed);
        let creation_with_history = matches!(
            &attempt.kind,
            prismlab_application::SessionAttemptKind::Creation
        ) && record.native_session_id.is_none()
            && self.conversation.session_has_turns(session)?;
        let state = self.state()?;
        let startup_unconfirmed = self.unconfirmed_startups.contains_key(session)
            || state
                .session_startup_failures
                .get(session)
                .is_some_and(|failure| failure.attempt_id == attempt.id);
        let uncertain_mcp = crate::library::session_mcp_uncertain(&state, session);
        let live_run = if let Some(binding) = &attempt.run_binding {
            let task_id = TaskId::new(binding.task.clone()).map_err(|_| E::CorruptStore)?;
            let task = self.application.task(&task_id).map_err(app_error)?.task;
            task.runs()
                .iter()
                .find(|run| run.id.as_str() == binding.run)
                .is_none_or(|run| run.is_live())
        } else {
            false
        };
        let pending_effect = state.pending_compactions.contains_key(session)
            || state.pending_handoff.is_some()
                && state
                    .coordinator
                    .as_ref()
                    .and_then(|coordinator| coordinator.session_id.as_deref())
                    == Some(session)
            || state
                .session_recoveries
                .values()
                .any(|recovery| recovery.request.session_id == session)
            || state.parked_sessions.contains_key(session)
            || state.approvals.values().any(|approval| {
                approval.instance_id == record.intent.instance && approval.decision.is_none()
            })
            || state.questions.values().any(|question| {
                question.instance_id == record.intent.instance
                    && question.answer.is_none()
                    && question.closed_reason.is_none()
            })
            || state.side_questions.values().any(|exchange| {
                exchange.session_id.as_deref() == Some(session)
                    && exchange.status == SideQuestionStatus::Asking
            });
        if active_process
            || active_turn
            || confirmed_ready
            || creation_with_history
            || startup_unconfirmed
            || uncertain_mcp
            || live_run
            || pending_effect
        {
            return Ok(false);
        }

        self.session_command(
            format!("{}-close-unstarted", attempt.id),
            session,
            SessionCommand::CloseAttempt {
                attempt: attempt.id,
                evidence: "The legacy failed-launch audit identifies an attempt rejected before a channel was handed to Lab. No live process, confirmed native readiness, active turn, unresolved Run, startup-closure hold, or uncertain MCP effect remains; the registered session identity is retained and no input is replayed.".into(),
            },
            false,
        )?;
        Ok(true)
    }

    pub(crate) fn add_principal(&self, key: String, role: Role) -> Result<(), E> {
        self.principals.write().map_err(|_| E::Storage)?.insert(
            key,
            Principal {
                project: self.registration.project_id.clone(),
                subject: "lab-channel".into(),
                role,
            },
        );
        Ok(())
    }

    pub(crate) fn require_user_credential(&self, credential: &str) -> Result<(), E> {
        let principals = self.principals.read().map_err(|_| E::Storage)?;
        let principal = principals.get(credential).ok_or(E::Forbidden)?;
        if principal.project != self.registration.project_id || principal.role != Role::User {
            return Err(E::Forbidden);
        }
        Ok(())
    }

    pub(crate) fn session_command(
        &mut self,
        id: String,
        session: &str,
        command: SessionCommand,
        decision: bool,
    ) -> Result<(), E> {
        let version = if decision {
            Some(
                self.application
                    .session(session)
                    .map(|s| s.version)
                    .unwrap_or(0),
            )
        } else {
            None
        };
        self.application
            .execute_session(
                &self.dispatcher,
                SessionCommandRequest {
                    id,
                    session_id: session.into(),
                    expected_version: version,
                    command,
                },
            )
            .map_err(app_error)?;
        Ok(())
    }

    fn start_channel(
        &mut self,
        instance: &str,
        role: MessageAuthor,
        worker: Option<WorkerAssignment>,
        summary_only: bool,
    ) -> Result<String, E> {
        self.try_start_channel(instance, role, worker, summary_only)?
            .map_err(|refusal| refusal.error)
    }

    /// `start_channel`, with a launch that was refused before any process
    /// existed returned apart from other errors, so that the caller can end
    /// that one Run instead of failing the whole tick.
    fn try_start_channel(
        &mut self,
        instance: &str,
        role: MessageAuthor,
        worker: Option<WorkerAssignment>,
        summary_only: bool,
    ) -> Result<Result<String, LaunchRefusal>, E> {
        if !self.execution_permitted()? {
            return Err(E::InvalidTransition);
        }
        self.launch_new_channel(instance, role, worker, summary_only)
    }

    /// A conversation holds at most 16 open native sessions.
    pub(crate) fn session_table_full(&self) -> bool {
        self.channels
            .values()
            .filter(|channel| !channel.closed)
            .count()
            + self.unconfirmed_startups.len()
            >= crate::team::MAX_OPEN_SESSIONS
    }

    /// Executor sessions that are starting or in a turn.
    pub(crate) fn executor_slots_used(&self) -> usize {
        self.channels
            .values()
            .filter(|channel| channel.worker.is_some() && channel.occupies_slot())
            .count()
    }

    /// How many executor turns may run once `user_input` is known: one slot
    /// above the user's limit is kept for input the user wrote to that executor.
    pub(crate) fn executor_slot_limit(&self, user_input: bool) -> Result<usize, E> {
        Ok(self.parallel_limit()? + usize::from(user_input))
    }

    /// Launches a new Lab session without the active-Lab/budget gate. Callers
    /// other than `start_channel` must check authorization and send no input.
    /// The inner error is a launch the native side refused: the registered
    /// session attempt is closed, and no process remains owned by this Lab.
    fn launch_new_channel(
        &mut self,
        instance: &str,
        role: MessageAuthor,
        worker: Option<WorkerAssignment>,
        summary_only: bool,
    ) -> Result<Result<String, LaunchRefusal>, E> {
        self.launch_new_channel_inner(instance, role, worker, summary_only, None)
    }

    pub(crate) fn launch_side_question_channel(
        &mut self,
        instance: &str,
        source_session_id: &str,
        source_native_session: &str,
        exchange_id: &str,
    ) -> Result<Result<String, LaunchRefusal>, E> {
        self.launch_new_channel_inner(
            instance,
            MessageAuthor::Lab,
            None,
            true,
            Some((source_session_id, source_native_session, exchange_id)),
        )
    }

    fn launch_new_channel_inner(
        &mut self,
        instance: &str,
        role: MessageAuthor,
        worker: Option<WorkerAssignment>,
        summary_only: bool,
        side_question: Option<(&str, &str, &str)>,
    ) -> Result<Result<String, LaunchRefusal>, E> {
        let worker = worker
            .map(|worker| self.member_worker_for_input(&worker))
            .transpose()?;
        if let Some(worker) = &worker {
            if worker.instance_id != instance {
                return Err(E::CorruptStore);
            }
            self.authorize_member_worker_input(worker)?;
        }
        let (instance, mode, restricted_builtin_tools, frozen_tools) =
            self.worker_configuration(instance, worker.as_ref())?;
        if self
            .prepare_process_capacity(&instance, worker.is_some() && self.execution_permitted()?)?
            .is_some()
        {
            return Err(E::Busy);
        }
        if let Some(worker) = &worker {
            self.application
                .check_work_dependencies(
                    &TaskId::new(&worker.task_id).map_err(|_| E::InvalidInput)?,
                )
                .map_err(app_error)?;
        }
        self.take_startup_permit()?;
        let session = fresh_id("session-")?;
        let attempt = fresh_id("attempt-")?;
        let permit = self.admissions.reserve(
            format!(
                "{}:{}:{attempt}",
                self.registration.project_id, self.conversation_registration.conversation_id
            ),
            &self.registration.project_id,
            &instance,
            worker.is_some() && self.execution_permitted()?,
        )?;
        let token = if side_question.is_some() {
            String::new()
        } else {
            self.mint_bridge_token()?
        };
        let private = pinned_profile_directory(
            &self.runtime_registration(),
            &instance,
            frozen_tools.as_ref(),
        );
        let checked_version = self.factory.runtime_version_checked(&instance);
        let runtime_version = checked_version
            .as_ref()
            .cloned()
            .unwrap_or_else(|_| "unprobed".into());
        let launch =
            self.factory
                .launch_observation_in(&instance, false, &self.registration.workspace);
        let context = ChannelContext {
            project: self.runtime_registration(),
            instance: instance.clone(),
            session_id: session.clone(),
            attempt_id: attempt.clone(),
            private_state: private.clone(),
            resume_native: None,
            bridge_url: if side_question.is_some() {
                String::new()
            } else {
                self.bridge_url.clone()
            },
            bridge_token: token,
            mode,
            summary_only,
            runtime_version: runtime_version.clone(),
            restricted_builtin_tools,
            frozen_tools,
            launch,
        };
        self.add_principal(
            format!("session-{attempt}"),
            Role::SessionRuntime {
                session: session.clone(),
                attempt: attempt.clone(),
                instance: instance.instance_id.clone(),
            },
        )?;
        let binding = worker.as_ref().map(|w| {
            // Keep the Run's immutable dispatched revision in the session binding
            // even if a pre-launch revision promoted `w.revision` for delivery.
            let revision = TaskId::new(&w.task_id)
                .ok()
                .and_then(|task_id| self.application.task(&task_id).ok())
                .and_then(|view| {
                    view.task
                        .runs()
                        .iter()
                        .find(|r| r.id.as_str() == w.run_id)
                        .map(|r| r.dispatched_revision.get())
                })
                .unwrap_or(w.revision);
            SessionRunBinding {
                task: w.task_id.clone(),
                run: w.run_id.clone(),
                revision,
            }
        });
        self.session_command(
            format!("{attempt}-prepare"),
            &session,
            SessionCommand::Prepare(SessionIntent {
                project: self.registration.project_id.clone(),
                instance: instance.instance_id.clone(),
                runtime: instance.runtime.as_str().into(),
                runtime_version,
                private_state_dir: private,
                creation_attempt: attempt.clone(),
                run_binding: binding,
            }),
            true,
        )?;
        self.session_command(
            format!("{attempt}-begin"),
            &session,
            SessionCommand::BeginCreation,
            true,
        )?;
        if role == MessageAuthor::Coordinator {
            self.conversation
                .decide(&format!("{session}-bind"), None, &session, |state| {
                    lifecycle::bind_coordinator_session(state, &session, &instance.instance_id)
                })?;
        }
        self.register_worker_runtime(worker.as_ref())?;
        let started = checked_version
            .and_then(|_| self.observe_launch(&context, worker.as_ref()))
            .and_then(|()| match side_question {
                Some((_, source_native_session, _)) => self
                    .factory
                    .start_side_question(&context, source_native_session),
                None => self.factory.start(&context),
            });
        let channel = match started {
            Ok(channel) => channel,
            Err(error) => {
                if let E::StartupClosureUnconfirmed(id) = error {
                    self.retain_unconfirmed_startup(&context, worker.as_ref(), permit, id)?;
                    return Ok(Err(LaunchRefusal {
                        session,
                        attempt,
                        error,
                    }));
                }
                self.session_command(
                    format!("{attempt}-not-started"),
                    &session,
                    SessionCommand::CloseAttempt {
                        attempt: attempt.clone(),
                        evidence: "Native launch returned an error before a channel was handed to Lab; any owned startup process was confirmed closed, and no Lab input was sent. The registered session identity is retained for a later attempt.".into(),
                    },
                    false,
                )?;
                return Ok(Err(LaunchRefusal {
                    session,
                    attempt,
                    error,
                }));
            }
        };
        let mut active = ActiveChannel::new(channel, context, role, worker);
        if let Some((source_session, source_native, exchange_id)) = side_question {
            active.side_question_id = Some(exchange_id.to_owned());
            active.side_question_source_session_id = Some(source_session.to_owned());
            active.side_question_source_native_session_id = Some(source_native.to_owned());
        }
        active.admission = Some(permit);
        self.channels.insert(session.clone(), active);
        self.observe_tool_projection(&session)?;
        Ok(Ok(session))
    }

    fn observe_tool_projection(&mut self, session: &str) -> Result<(), E> {
        let active = self.channels.get(session).ok_or(E::NotFound)?;
        if let Some(headers) = active.channel.header_observation() {
            self.conversation
                .record_header_capture(&active.context.attempt_id, headers)?;
        }
        if let Some(set) = &active.context.frozen_tools {
            self.conversation.record_pinned_resources(
                &active.context.attempt_id,
                set,
                active.channel.pinned_report(),
                crate::activity_store::now_ms(),
            )?;
        }
        if let Some(projection) = active.channel.tool_projection() {
            self.conversation.record_tool_projection(
                &active.context.attempt_id,
                projection,
                crate::activity_store::now_ms(),
            )?;
        }
        Ok(())
    }

    /// Records this attempt's launch facts before its process starts
    /// (CONFIG DESIGN §6.2). A failure is handled like a failed start.
    pub(crate) fn observe_launch(
        &mut self,
        context: &ChannelContext,
        worker: Option<&WorkerAssignment>,
    ) -> Result<(), E> {
        self.conversation.record_attempt(&AttemptObservation {
            attempt_id: context.attempt_id.clone(),
            session_id: context.session_id.clone(),
            instance_id: context.instance.instance_id.clone(),
            runtime: context.instance.runtime.clone(),
            runtime_version: context.runtime_version.clone(),
            task_id: worker.map(|worker| worker.task_id.clone()),
            run_id: worker.map(|worker| worker.run_id.clone()),
            resumed: context.resume_native.is_some(),
            launch: context.launch.clone(),
            observed_at_ms: crate::activity_store::now_ms(),
            confirmed: false,
            observed_model: None,
            observed_effort: None,
            observed_provider: None,
            confirmed_at_ms: None,
            tool_evidence: None,
            header_capture: None,
        })?;
        if let Some(set) = &context.frozen_tools {
            self.conversation.record_pinned_resources(
                &context.attempt_id,
                set,
                None,
                crate::activity_store::now_ms(),
            )?;
        }
        Ok(())
    }

    fn resume_coordinator(&mut self, session: &str, summary_only: bool) -> Result<(), E> {
        self.resume_channel(session, None, summary_only)
    }

    pub(crate) fn resume_channel(
        &mut self,
        session: &str,
        worker: Option<WorkerAssignment>,
        summary_only: bool,
    ) -> Result<(), E> {
        if !self.execution_permitted()? {
            return Err(E::InvalidTransition);
        }
        self.relaunch_channel(session, worker, summary_only)
    }

    /// Cold-resumes the exact registered native session, without the
    /// active-Lab/budget gate. Callers other than `resume_channel` must check
    /// authorization and send no input.
    fn relaunch_channel(
        &mut self,
        session: &str,
        worker: Option<WorkerAssignment>,
        summary_only: bool,
    ) -> Result<(), E> {
        if self
            .conversation
            .active_turns()?
            .iter()
            .any(|turn| turn.session_id == session)
        {
            return Err(E::InvalidTransition);
        }
        let record = self.application.session(session).map_err(app_error)?;
        if record.current_attempt().state != prismlab_application::SessionAttemptState::Closed {
            return Err(E::InvalidTransition);
        }
        let worker = worker
            .map(|worker| self.member_worker_for_input(&worker))
            .transpose()?;
        if let Some(worker) = &worker {
            if worker.instance_id != record.intent.instance {
                return Err(E::CorruptStore);
            }
            self.authorize_member_worker_input(worker)?;
        }
        let (instance, mode, restricted_builtin_tools, frozen_tools) =
            self.worker_configuration(&record.intent.instance, worker.as_ref())?;
        if self
            .prepare_process_capacity(&instance, worker.is_some() && self.execution_permitted()?)?
            .is_some()
        {
            return Err(E::Busy);
        }
        self.take_startup_permit()?;
        let native = record
            .native_session_id
            .clone()
            .ok_or(E::InvalidTransition)?;
        if frozen_tools.as_ref().is_some_and(|set| {
            record.intent.private_state_dir
                != pinned_profile_directory(&self.runtime_registration(), &instance, Some(set))
        }) || (frozen_tools.is_none()
            && !self.session_root_compatible(
                &self.state()?,
                &record.intent.private_state_dir,
                &instance,
            ))
        {
            return Err(E::InvalidTransition);
        }
        self.factory.check_resume_model(
            &instance,
            &record.intent.private_state_dir,
            session,
            &native,
            &self.registration.workspace,
        )?;
        let attempt = fresh_id("attempt-")?;
        let permit = self.admissions.reserve(
            format!(
                "{}:{}:{attempt}",
                self.registration.project_id, self.conversation_registration.conversation_id
            ),
            &self.registration.project_id,
            &instance,
            worker.is_some() && self.execution_permitted()?,
        )?;
        let verification = fresh_id("verification-")?;
        let identity = record.identity().ok_or(E::InvalidTransition)?;
        self.session_command(format!("{verification}-verify"),session,SessionCommand::VerifyResume{verification_id:verification.clone(),identity,evidence:"Exact registered identity and unchanged private profile; prior owned attempt has persisted process/stream closure.".into()},false)?;
        let checked_version = self.factory.runtime_version_checked(&instance);
        let runtime_version = checked_version
            .as_ref()
            .cloned()
            .unwrap_or_else(|_| "unprobed".into());
        self.session_command(
            format!("{attempt}-resume"),
            session,
            SessionCommand::BeginResume {
                attempt: attempt.clone(),
                verification_id: verification,
                runtime_version: runtime_version.clone(),
                run_binding: if worker.is_some() {
                    record.current_attempt().run_binding.clone()
                } else {
                    None
                },
            },
            true,
        )?;
        self.add_principal(
            format!("session-{attempt}"),
            Role::SessionRuntime {
                session: session.into(),
                attempt: attempt.clone(),
                instance: instance.instance_id.clone(),
            },
        )?;
        self.resume_retry_started(
            session,
            &record.current_attempt().id,
            &attempt,
            worker.as_ref(),
        )?;
        let mut launch =
            self.factory
                .launch_observation_in(&instance, true, &self.registration.workspace);
        launch.registered_resume_provider = self
            .conversation
            .attempt_observation(&record.current_attempt().id)?
            .filter(|observation| {
                observation.confirmed
                    && observation.session_id == session
                    && observation.attempt_id == record.current_attempt().id
                    && observation.instance_id == instance.instance_id
                    && observation.runtime == instance.runtime
            })
            .and_then(|observation| observation.observed_provider);
        let context = ChannelContext {
            project: self.runtime_registration(),
            instance,
            session_id: session.into(),
            attempt_id: attempt,
            private_state: record.intent.private_state_dir,
            resume_native: Some(native),
            bridge_url: self.bridge_url.clone(),
            bridge_token: self.mint_bridge_token()?,
            mode,
            summary_only,
            runtime_version,
            restricted_builtin_tools,
            frozen_tools,
            launch,
        };
        self.register_worker_runtime(worker.as_ref())?;
        let started = checked_version
            .and_then(|_| self.observe_launch(&context, worker.as_ref()))
            .and_then(|()| self.factory.start(&context));
        let channel = match started {
            Ok(channel) => channel,
            Err(error) => {
                if let E::StartupClosureUnconfirmed(id) = error {
                    self.retain_unconfirmed_startup(&context, worker.as_ref(), permit, id)?;
                    return Err(error);
                }
                self.session_command(
                    format!("{}-not-started", context.attempt_id),
                    session,
                    SessionCommand::CloseAttempt {
                        attempt: context.attempt_id.clone(),
                        evidence: "Exact native-session resume returned an error before a channel was handed to Lab; any owned startup process was confirmed closed, and no Lab input was sent. The existing registered session identity is retained.".into(),
                    },
                    false,
                )?;
                return Err(error);
            }
        };
        let role = if worker.is_some() {
            MessageAuthor::Executor
        } else {
            MessageAuthor::Coordinator
        };
        let mut active = ActiveChannel::new(channel, context, role, worker);
        active.admission = Some(permit);
        self.channels.insert(session.into(), active);
        self.observe_tool_projection(session)?;
        Ok(())
    }

    fn schedule(&mut self, session: &str) -> Result<(), E> {
        if !self.execution_permitted()? || self.restart_barrier(session)? {
            return Ok(());
        }
        // A Run waiting for the Lab's continuation keeps its backoff: other
        // input for it goes along with the continuation (`turn_errors`).
        if let Some(run) = self
            .channels
            .get(session)
            .and_then(|active| active.worker.as_ref())
            .map(|worker| worker.run_id.clone())
            && self.executor_retry_waiting(&run)?
        {
            return Ok(());
        }
        let poisoned_idle = self.channels.get(session).is_some_and(|active| {
            active.role == MessageAuthor::Coordinator
                && active.ready
                && active.confirmed
                && active.turn.is_none()
                && !active.closed
                && !active.channel.ready()
        });
        if poisoned_idle {
            if self.state()?.pending_compactions.contains_key(session) {
                self.settle_pending_compaction(
                    session,
                    "failed",
                    "主控原生会话已失效，已保留当前上下文。",
                )?;
            }
            let _ = self.close_channel(session)?;
            return Ok(());
        }
        let (
            role,
            worker,
            compacting_approval,
            compacting_started_at,
            confirmed,
            compaction_supported,
        ) = {
            let active = self.channels.get(session).ok_or(E::InvalidTransition)?;
            if !active.ready
                || active.turn.is_some()
                || active.failed
                || active.closing
                || active.closed
            {
                return Ok(());
            }
            (
                active.role,
                active.worker.clone(),
                active.compacting_approval.clone(),
                active.compacting_started_at,
                active.confirmed,
                active.channel.supports_compaction(),
            )
        };
        if role == MessageAuthor::Coordinator
            && let Some(pending) = self.state()?.pending_compactions.get(session).cloned()
        {
            if let Some(compacting_approval) = compacting_approval.as_deref() {
                if compacting_started_at.is_some_and(|started_at| {
                    crate::context_compaction::compaction_timed_out(started_at, Instant::now())
                }) {
                    self.settle_pending_compaction_for(
                        session,
                        Some(compacting_approval),
                        "failed",
                        "上下文压缩超时，已保留当前上下文。",
                    )?;
                    let _ = self.close_channel(session)?;
                    return Ok(());
                }
                return Ok(());
            }
            if !confirmed {
                return Ok(());
            }
            if !compaction_supported {
                self.settle_pending_compaction(
                    session,
                    "unsupported",
                    "当前主控运行时不支持主动压缩上下文，已保留当前上下文。",
                )?;
            } else {
                match self
                    .channels
                    .get_mut(session)
                    .ok_or(E::NotFound)?
                    .channel
                    .compact()
                {
                    Ok(write_id) => {
                        let active = self.channels.get_mut(session).ok_or(E::NotFound)?;
                        active
                            .compaction_writes
                            .insert(write_id, pending.approval_id.clone());
                        active.compacting_approval = Some(pending.approval_id);
                        active.compacting_started_at = Some(Instant::now());
                        return Ok(());
                    }
                    Err(E::Busy) => return Ok(()),
                    Err(E::Unsupported) => self.settle_pending_compaction(
                        session,
                        "unsupported",
                        "当前主控运行时不支持主动压缩上下文，已保留当前上下文。",
                    )?,
                    Err(_) => {
                        self.settle_pending_compaction(
                            session,
                            "failed",
                            "上下文压缩未能启动，已保留当前上下文。",
                        )?;
                        let _ = self.close_channel(session)?;
                        return Ok(());
                    }
                }
            }
        }
        let revision_input = self.prepare_revision_turn(session)?;
        if let Some(worker) = &worker {
            let task_id = TaskId::new(&worker.task_id).map_err(|_| E::InvalidInput)?;
            let task = self.application.task(&task_id).map_err(app_error)?.task;
            if task.control() != TaskControl::Active
                || task.current_revision().number.get() != worker.revision
                || task
                    .runs()
                    .iter()
                    .find(|run| run.id.as_str() == worker.run_id)
                    .is_none_or(|run| !run.is_live() || run.review_closed)
            {
                return Ok(());
            }
            if let Some(reason) = self.worker_input_hold(worker)? {
                self.held_wakes.insert(worker.run_id.clone(), reason);
                self.note_member_worker_hold(worker, reason)?;
                return Ok(());
            }
            match self.authorize_member_worker_input(worker) {
                Ok(()) => {}
                Err(error) if error.independent_review_hold_reason().is_some() => {
                    self.note_member_worker_hold(worker, error.code())?;
                    return Ok(());
                }
                Err(E::MemberAssignmentRequired) => {
                    self.note_member_worker_hold(worker, "member_assignment")?;
                    return Ok(());
                }
                Err(E::MemberAssignmentSourcePending) => {
                    self.note_member_worker_hold(worker, "member_source_pending")?;
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
        }
        let (active_role, active_instance, active_mode, active_summary_only, active_worker) = {
            let active = self.channels.get(session).ok_or(E::InvalidTransition)?;
            (
                active.role,
                active.context.instance.instance_id.clone(),
                active.context.mode,
                active.context.summary_only,
                active.worker.clone(),
            )
        };
        let pending = if active_role == MessageAuthor::Coordinator {
            let (summary, messages) =
                self.coordinator_batch(&active_instance, active_mode, Some(active_summary_only))?;
            if summary != active_summary_only {
                return Ok(());
            }
            messages
        } else {
            let pending = self.eligible_inputs(
                &active_instance,
                active_worker.as_ref().map(|w| w.run_id.as_str()),
            )?;
            match &active_worker {
                Some(worker) => self.first_run_dispatch_inputs(worker, pending)?,
                None => pending,
            }
        };
        let mut messages = revision_input.into_iter().collect::<Vec<_>>();
        for message in pending {
            if messages.iter().any(|m| m.id == message.id) {
                continue;
            }
            if let Some(source) = message.source_outbox {
                let outbox = self.application.outbox(source).map_err(app_error)?;
                if matches!(
                    outbox.message.kind,
                    prismlab_application::MessageKind::Execute
                        | prismlab_application::MessageKind::AdoptRevision
                ) && active_worker
                    .as_ref()
                    .is_some_and(|w| w.revision != outbox.message.revision)
                {
                    continue;
                }
            }
            if let Some(task) = &message.task_id {
                let control = self
                    .application
                    .task(&TaskId::new(task.clone()).map_err(|_| E::CorruptStore)?)
                    .map_err(app_error)?
                    .task
                    .control();
                if control != TaskControl::Active
                    && !(control == TaskControl::Cancelled
                        && active_role == MessageAuthor::Coordinator
                        && self.material_comment_handling_for(&message, &active_instance)?)
                {
                    continue;
                }
            }
            messages.push(message);
            // The coordinator batch is already bounded (`wake`).
            if active_role != MessageAuthor::Coordinator && messages.len() == 16 {
                break;
            }
        }
        if active_role == MessageAuthor::Coordinator {
            self.prepare_member_input_sources(&messages)?;
            self.conversation.bound_member_batch(&mut messages)?;
        }
        self.conversation.bound_reference_batch(&mut messages)?;
        if messages.is_empty() {
            return Ok(());
        }
        let active = self.channels.get(session).ok_or(E::InvalidTransition)?;
        if let Some(reason) = self.usage_reservation_reason(
            &active.context.instance.instance_id,
            active.worker.as_ref(),
        )? {
            if let Some(worker) = &active.worker {
                self.held_wakes.insert(worker.run_id.clone(), reason);
            }
            return Ok(());
        }
        // A later turn of an executor session needs a free slot, like a launch;
        // its first turn used the slot taken at the start. Held input stays
        // queued and unclaimed, so nothing is lost.
        if let Some(worker) = &active.worker
            && !active.first_turn_pending
        {
            let user_input = messages
                .iter()
                .any(|m| m.author == MessageAuthor::User && m.kind == MessageKind::Text);
            if self.executor_slots_used() >= self.executor_slot_limit(user_input)? {
                self.held_wakes
                    .insert(worker.run_id.clone(), "input_parallel_limit");
                return Ok(());
            }
            self.held_wakes.remove(&worker.run_id);
        }
        // A workspace restore of this Project holds back new turns of every
        // conversation; the input stays queued for a later tick. The permit
        // lives until this function returns, past `active.turn = Some(..)`,
        // so a restore that got the gate sees every turn admitted before it.
        let snapshot_root = crate::time_travel::snapshot_root(&self.registration.private_state);
        let restore_permit = match crate::time_travel::TurnStartPermit::try_acquire(&snapshot_root)
        {
            Ok(permit) => permit,
            Err(restore) => {
                self.status_message_once(
                    session,
                    &format!("{session}-workspace-restore-{}", restore.hold_id),
                    "工作区正在恢复快照，这一轮将在恢复完成后开始。",
                )?;
                return Ok(());
            }
        };
        if let Some(permit) = &active.admission
            && let Some(reason) = permit.begin_work()?
        {
            if let Some(worker) = &active.worker {
                self.held_wakes.insert(worker.run_id.clone(), reason);
            }
            return Ok(());
        }
        // Read before the turn is admitted: nothing is claimed yet if it fails.
        // A delegating coordinator also reads which models it may choose.
        let team = if active.role == MessageAuthor::Coordinator && !active.context.summary_only {
            self.coordinator_team()?
        } else {
            self.team()?
        };
        let worker = active.worker.clone();
        let pricing = self.usage_admission(session, worker.as_ref())?;
        let has_prior_turns = self.conversation.session_has_turns(session)?;
        let id = fresh_id("turn-")?;
        let turn = ChatTurn {
            id: id.clone(),
            instance_id: active.context.instance.instance_id.clone(),
            session_id: session.into(),
            attempt_id: active.context.attempt_id.clone(),
            role: active.role,
            task_id: worker.as_ref().map(|w| w.task_id.clone()),
            run_id: worker.as_ref().map(|w| w.run_id.clone()),
            revision: worker.as_ref().map(|w| w.revision),
            messages: messages.iter().map(|m| m.id.clone()).collect(),
            redelivered: vec![],
            continuation_of: if active.role == MessageAuthor::Coordinator {
                self.coordinator_continuation_of(
                    session,
                    &active.context.instance.instance_id,
                    &messages,
                )?
            } else {
                None
            },
            auto_continued_by: None,
            state: TurnState::Writing,
            native_turn_id: None,
            summary_only: active.context.summary_only,
            last_activity_at_ms: None,
            context: None,
        };
        if let Some(worker) = &worker {
            self.application
                .admit_pending_run_turn(
                    &TaskId::new(&worker.task_id).map_err(|_| E::InvalidInput)?,
                    &worker.run_id,
                    &id,
                    self.conversation.store_id(),
                )
                .map_err(app_error)?;
        }
        let admission: Result<_, E> = (|| {
            self.conversation
                .freeze_member_turn_source(&turn, &messages)?;
            if turn.summary_only {
                // Targets are frozen and the turn budget is consumed atomically.
                let (report, scope) = self.prepare_summary(&turn, &messages)?;
                self.conversation
                    .begin_priced_summary_turn(&turn, report, &pricing)?;
                Ok(Some(scope))
            } else {
                self.conversation
                    .begin_priced_admitted_turn(&turn, &pricing)?;
                Ok(None)
            }
        })();
        let summary_scope = match admission {
            Ok(scope) => scope,
            Err(error) => {
                crate::run_admission::reconcile_pending(&mut self.application, &self.conversation)?;
                if let Some(permit) = self
                    .channels
                    .get(session)
                    .and_then(|active| active.admission.as_ref())
                {
                    permit.end_work()?;
                }
                return Err(error);
            }
        };
        crate::time_travel::capture_auto_pre_turn_snapshot_fail_soft(
            &restore_permit,
            &self.registration.workspace,
            &snapshot_root,
            &self.conversation_registration.conversation_id,
            &id,
        );
        let mut send_attempted = false;
        let sent = (|| -> Result<(), E> {
            // Successful inputs are finalized next tick or on open. A failed marker
            // write must not create a new stop between this commit and native send.
            let mut tickets = vec![];
            for message in &messages {
                if let Some(outbox) = message.source_outbox {
                    let now = now_millis()?;
                    let claim = self
                        .application
                        .claim_message(&self.dispatcher, outbox, fresh_id("claim-")?, now, 60_000)
                        .map_err(app_error)?;
                    if self
                        .application
                        .outbox(outbox)
                        .map_err(app_error)?
                        .message
                        .kind
                        == prismlab_application::MessageKind::Feedback
                    {
                        self.application
                            .route_feedback(
                                &self.dispatcher,
                                &claim,
                                &prismlab_application::FeedbackTarget {
                                    session: session.into(),
                                    attempt: turn.attempt_id.clone(),
                                    turn: id.clone(),
                                },
                            )
                            .map_err(app_error)?;
                    }
                    tickets.push(
                        self.application
                            .begin_delivery(&self.dispatcher, &claim, now)
                            .map_err(app_error)?,
                    );
                }
            }
            // Progress records travel as a compact summary, not as full inputs.
            // Other executor feedback reaches a coordinator that has tools as a
            // bounded return card; a summary-only turn cannot read further, so it
            // keeps the full text.
            let carding = turn.role == MessageAuthor::Coordinator && !turn.summary_only;
            let mut inputs = vec![];
            let mut progress = vec![];
            for message in &messages {
                match self.progress_note(message)? {
                    Some(note) if turn.role == MessageAuthor::Coordinator => progress.push(note),
                    _ if carding => inputs.push(self.coordinator_input(message)?),
                    _ => inputs.push(message.clone()),
                }
            }
            let raw_native_slash = (turn.role == MessageAuthor::Coordinator
                && !turn.summary_only
                && progress.is_empty()
                && messages.len() == 1
                && messages[0].author == MessageAuthor::User
                && messages[0].source_outbox.is_none()
                && prismlab_host::is_native_slash_command(&messages[0].text))
            .then(|| messages[0].text.trim().to_owned());
            let mut board = None;
            let active_needs_initial_guidance = self
                .channels
                .get(session)
                .is_some_and(|active| active.needs_initial_guidance);
            let text = if let Some(raw_command) = raw_native_slash.as_deref() {
                let mut command_text = raw_command.to_owned();
                let refs = self.conversation.message_reference_context(&inputs)?;
                if !refs.trim().is_empty() {
                    command_text.push('\n');
                    command_text.push_str(refs.trim_start_matches('\n'));
                }
                command_text
            } else {
                let reground = self.reground_prompt(&turn)?;
                let include_full_guidance =
                    !has_prior_turns || reground.is_some() || active_needs_initial_guidance;
                let mut text = turn_prompt(
                    &turn,
                    &inputs,
                    &progress,
                    &self.state()?,
                    &team,
                    include_full_guidance,
                );
                if let Some(context) = reground {
                    crate::prompts::append_reground(&mut text, &context);
                }
                text.push_str(&self.conversation.message_reference_context(&inputs)?);
                text.push_str(&format!(
                    "\nConversation scope: {}\n",
                    json!({"project_id":self.registration.project_id,"conversation_id":self.conversation_registration.conversation_id,"conversation_name":self.conversation_registration.name,"shared_catalog":self.shared_catalog.is_some()})
                ));
                if include_full_guidance {
                    text.push_str("Tasks/messages/approvals/budgets/native sessions belong to this conversation. Teams share the workspace files, not private conversation state or authority; assign file owners. Share only published material versions; import grants no work or frozen-input change.\n");
                }
                if include_full_guidance
                    && turn.role == MessageAuthor::Coordinator
                    && !turn.summary_only
                    && self.shared_catalog.is_some()
                {
                    text.push_str("Shared catalog: lab_project_materials finds publications; lab_publish_material publishes an exact version; lab_import_material creates a local ID. Read with lab_material_read before task selection.\n");
                }
                text.push_str(&self.material_context(&turn)?);
                if !turn.summary_only
                    && let Some(worker) = &worker
                {
                    text.push_str(&self.independent_review_context(worker)?);
                }
                // The open tasks of this conversation as one stage token each, or only
                // what changed since this session's previous turn. A summary turn
                // cannot act on it. The board informs; a failure to build it leaves it
                // out and the next turn sends it in full.
                if turn.role == MessageAuthor::Coordinator && !turn.summary_only {
                    let previous = self.channels.get(session).and_then(|c| c.board.as_ref());
                    if let Ok((context, mark)) =
                        self.board_context(&turn.instance_id, &messages, previous)
                    {
                        text.push_str(&context);
                        board = Some(mark);
                    }
                }
                if !turn.summary_only
                    && self
                        .channels
                        .get(session)
                        .is_some_and(|active| active.context.mode == ControlMode::Fine)
                    && let Some(worker) = &worker
                {
                    text.push_str(&self.fine_context(worker)?);
                }
                if let Some(scope) = summary_scope {
                    text.push_str(&scope);
                }
                if let Some(worker) = &worker
                    && let Some(snapshot) = self
                        .application
                        .run_customization(
                            &TaskId::new(&worker.task_id).map_err(|_| E::InvalidInput)?,
                            &worker.run_id,
                        )
                        .map_err(app_error)?
                        .execution_snapshot
                {
                    text.push_str(&format!(
                        "\nTask role (user-configured): {}\n{}\n",
                        snapshot.role.label, snapshot.role.instructions
                    ));
                }
                text
            };
            let active = self.channels.get_mut(session).ok_or(E::InvalidTransition)?;
            active.turn = Some(id.clone());
            active.idle_since = None;
            active.first_turn_pending = false;
            if raw_native_slash.is_some() {
                if !has_prior_turns {
                    active.needs_initial_guidance = true;
                }
            } else {
                active.needs_initial_guidance = false;
                if turn.role == MessageAuthor::Coordinator && !turn.summary_only {
                    active.board = board;
                }
            }
            active.reported = false;
            active.quiet_noticed = false;
            active.last_event = Instant::now();
            active.turn_began = active.last_event;
            active.progressed = active.last_event;
            active.answered = false;
            active.lab_continuation = messages.iter().any(|message| {
                message
                    .id
                    .starts_with(crate::turn_errors::RETRY_NOTE_PREFIX)
                    && !message
                        .id
                        .starts_with(crate::turn_errors::RETRY_WAIT_PREFIX)
            });
            // A stop ends the turn it was asked for. Input sent to the same
            // session afterwards is new work, judged by its own outcome.
            active.stop_requested = false;
            active.pending.insert(
                id.clone(),
                PendingFrame {
                    tickets,
                    written: false,
                    accepted: false,
                },
            );
            send_attempted = true;
            if active.channel.send_turn(&id, &text).is_err() {
                return Err(E::InvalidTransition);
            }
            Ok(())
        })();
        if let Err(error) = sent {
            // Every failure after durable admission preserves the consumed
            // input under its original turn. Never let a later tick silently
            // start another turn while this delivery remains uncertain.
            // If preparation failed before `send_turn` was ever attempted, no
            // native bytes could have been written, so release the reservation.
            let active = self.channels.get_mut(session).ok_or(E::NotFound)?;
            active.turn = Some(id.clone());
            active.failed = true;
            if !send_attempted {
                self.conversation
                    .release_cost_reservation(&id, CostReservationRelease::NotWritten)?;
            }
            self.conversation
                .update_turn(&id, TurnState::Reconcile, None)?;
            if !matches!(
                error,
                E::Busy | E::Storage | E::CorruptStore | E::StartupClosureUnconfirmed(_)
            ) {
                self.record_channel_problem(
                    session,
                    &format!("{id}-send-failed"),
                    &format!(
                        "原生轮次输入未能完成发送（错误码：{}）；该轮次已保留待核对。",
                        error.code()
                    ),
                )?;
                if turn.role == MessageAuthor::Executor {
                    return Ok(());
                }
            }
            return Err(error);
        }
        Ok(())
    }

    pub(crate) fn settle_pending_compaction(
        &mut self,
        session: &str,
        result: &str,
        reason: &str,
    ) -> Result<(), E> {
        let approval_id = self
            .state()?
            .pending_compactions
            .get(session)
            .map(|pending| pending.approval_id.clone())
            .or_else(|| {
                self.channels
                    .get(session)
                    .and_then(|active| active.compacting_approval.clone())
            });
        self.settle_pending_compaction_for(session, approval_id.as_deref(), result, reason)
    }

    pub(crate) fn settle_pending_compaction_for(
        &mut self,
        session: &str,
        expected_approval: Option<&str>,
        result: &str,
        reason: &str,
    ) -> Result<(), E> {
        let pending = self
            .state()?
            .pending_compactions
            .get(session)
            .filter(|pending| {
                expected_approval.is_none_or(|expected| pending.approval_id == expected)
            })
            .cloned();
        if let Some(pending) = &pending {
            let key = format!("{}-context-compaction-{result}", pending.approval_id);
            self.conversation
                .decide(&key, None, &(session, result, reason), |state| {
                    if state
                        .pending_compactions
                        .get(session)
                        .is_some_and(|current| current.approval_id == pending.approval_id)
                    {
                        state.pending_compactions.remove(session);
                        let approval = state
                            .approvals
                            .get_mut(&pending.approval_id)
                            .ok_or(E::CorruptStore)?;
                        approval.payload["context_action_result"] = json!(result);
                        approval.payload["context_action_reason"] = json!(reason);
                    }
                    Ok(())
                })?;
        }
        let approval_id = expected_approval
            .map(str::to_owned)
            .or_else(|| pending.map(|pending| pending.approval_id));
        if let Some(active) = self.channels.get_mut(session) {
            if let Some(approval_id) = &approval_id {
                active
                    .compaction_writes
                    .retain(|_, approval| approval != approval_id);
            }
            if approval_id.as_deref().is_some_and(|approval_id| {
                active.compacting_approval.as_deref() == Some(approval_id)
            }) {
                active.compacting_approval = None;
                active.compacting_started_at = None;
            }
        }
        Ok(())
    }

    fn settle_compaction_on_channel_close(&mut self, session: &str, reason: &str) -> Result<(), E> {
        let in_flight = self
            .channels
            .get(session)
            .and_then(|channel| channel.compacting_approval.clone());
        let pending = self
            .state()?
            .pending_compactions
            .get(session)
            .map(|pending| pending.approval_id.clone());
        let approval_id = in_flight.or(pending);
        if let Some(approval_id) = approval_id {
            self.settle_pending_compaction_for(
                session,
                Some(approval_id.as_str()),
                "failed",
                reason,
            )?;
        }
        Ok(())
    }

    fn ensure_new_coordinator_reground(&mut self, session: &str) -> Result<(), E> {
        let Some(active) = self.channels.get(session) else {
            return Ok(());
        };
        if active.context.resume_native.is_some() || active.side_question_id.is_some() {
            return Ok(());
        }
        let state = self.state()?;
        let is_replacement = state
            .session_recovery_results
            .values()
            .any(|recovery| recovery.replacement_session_id.as_deref() == Some(session));
        if !is_replacement {
            return Ok(());
        }
        let already_recorded = state
            .context_reground_pending
            .get(session)
            .is_some_and(|marker| marker.reason == ContextRegroundReason::NewCoordinatorSession)
            || state.context_reground_deliveries.values().any(|delivery| {
                delivery.session_id == session
                    && delivery.reason == ContextRegroundReason::NewCoordinatorSession
            });
        if !already_recorded {
            self.record_context_reground(session, ContextRegroundReason::NewCoordinatorSession)?;
        }
        Ok(())
    }

    pub(crate) fn event(&mut self, session: &str, event: ChannelEvent) -> Result<(), E> {
        if !matches!(
            event,
            ChannelEvent::AssistantText { .. }
                | ChannelEvent::ToolObserved { .. }
                | ChannelEvent::ToolOutput { .. }
                | ChannelEvent::Reasoning { .. }
                | ChannelEvent::PlanUpdated { .. }
                | ChannelEvent::ContextUsage { .. }
        ) {
            // Every other effect, such as a turn end, sees the display
            // records that native events produced before it.
            self.flush_feed()?;
        }
        // Output, tool use and an acknowledged input answer the turn. Other
        // frames do not: an Agent whose upstream is dead keeps reporting its
        // own state. Once a turn is answered, any frame counts as life (`tick`).
        if match &event {
            ChannelEvent::AssistantText { text, .. } => !text.is_empty(),
            ChannelEvent::ToolObserved { .. }
            | ChannelEvent::ToolOutput { .. }
            | ChannelEvent::Reasoning { .. }
            | ChannelEvent::PlanUpdated { .. }
            | ChannelEvent::InputAccepted { .. }
            | ChannelEvent::TurnStarted { .. }
            | ChannelEvent::PermissionRequested { .. }
            | ChannelEvent::QuestionRequested { .. } => true,
            _ => false,
        } && let Some(channel) = self.channels.get_mut(session)
        {
            channel.last_event = Instant::now();
            channel.progressed = channel.last_event;
            channel.answered = channel.turn.is_some();
        }
        // SessionChannel associates permission/interrupt writes with the active
        // turn too. The actual write ID, not that shared turn label, determines
        // which durable receipt may be settled.
        let event = match event {
            ChannelEvent::WriteCompleted {
                write_id,
                turn_key: Some(turn),
                outcome,
            } => {
                let active = self.channels.get(session).ok_or(E::NotFound)?;
                let control = active.permission_writes.contains_key(&write_id)
                    || active.question_writes.contains_key(&write_id)
                    || active.stop_tickets.contains_key(&write_id)
                    || active.control_writes.contains(&write_id);
                ChannelEvent::WriteCompleted {
                    write_id,
                    turn_key: if control { None } else { Some(turn) },
                    outcome,
                }
            }
            event => event,
        };
        match event {
            ChannelEvent::InputReady => {
                self.channels.get_mut(session).ok_or(E::NotFound)?.ready = true;
                self.ensure_new_coordinator_reground(session)?;
                self.restart_input_ready(session)?;
                let _ = self.reconcile_coordinator_settings_if_drifted(session)?;
            }
            ChannelEvent::McpStartupStatus {
                native_session,
                name,
                status,
            } => {
                let active = self.channels.get(session).ok_or(E::NotFound)?;
                let record = self.application.session(session).map_err(app_error)?;
                if active.confirmed
                    && !active.failed
                    && active.context.instance.runtime == AgentRuntime::Codex
                    && record.current_attempt().id == active.context.attempt_id
                    && record.native_session_id.as_deref() == Some(native_session.as_str())
                {
                    self.conversation.record_mcp_startup(
                        &active.context.attempt_id,
                        &name,
                        status,
                        crate::activity_store::now_ms(),
                    )?;
                }
            }
            ChannelEvent::PiSkillsReported {
                native_session,
                report,
            } => {
                let active = self.channels.get(session).ok_or(E::NotFound)?;
                let record = self.application.session(session).map_err(app_error)?;
                if active.confirmed
                    && !active.failed
                    && record.current_attempt().id == active.context.attempt_id
                    && record.native_session_id.as_deref() == Some(native_session.as_str())
                {
                    self.conversation.record_pi_skills(
                        &active.context.attempt_id,
                        report,
                        crate::activity_store::now_ms(),
                    )?;
                }
            }
            ChannelEvent::NativeQuotaUpdated {
                native_session,
                update,
            } => {
                self.observe_native_quota(session, &native_session, update)?;
            }
            ChannelEvent::NativeBackgroundUpdated {
                native_session,
                update,
            } => {
                let active = self.channels.get(session).ok_or(E::NotFound)?;
                let record = self.application.session(session).map_err(app_error)?;
                if active.confirmed
                    && !active.closed
                    && active.context.instance.runtime == AgentRuntime::Claude
                    && record.current_attempt().id == active.context.attempt_id
                    && record.native_session_id.as_deref() == Some(native_session.as_str())
                {
                    self.conversation.record_native_background(
                        &active.context.attempt_id,
                        update,
                        crate::activity_store::now_ms(),
                    )?;
                }
            }
            ChannelEvent::Ready { native_session, .. } => {
                let (newly_confirmed, context, is_side_question) = {
                    let active = self.channels.get(session).ok_or(E::NotFound)?;
                    (
                        !active.confirmed,
                        active.context.clone(),
                        active.side_question_id.is_some(),
                    )
                };
                let resumed = context.resume_native.is_some();
                let receipt = SessionReceipt {
                    identity: SessionIdentity {
                        project: self.registration.project_id.clone(),
                        session: session.into(),
                        instance: context.instance.instance_id.clone(),
                        runtime: context.instance.runtime.as_str().into(),
                        private_state_dir: context.private_state,
                        native_session_id: native_session.as_str().into(),
                    },
                    attempt: context.attempt_id.clone(),
                    runtime_version: context.runtime_version,
                };
                self.session_command(
                    format!("{}-confirmed", context.attempt_id),
                    session,
                    if resumed {
                        SessionCommand::ConfirmResumed(receipt)
                    } else {
                        SessionCommand::ConfirmCreated(receipt)
                    },
                    false,
                )?;
                let reported = self
                    .channels
                    .get(session)
                    .and_then(|active| active.channel.native_model())
                    .unwrap_or_default();
                self.conversation.confirm_attempt_with_effort(
                    &context.attempt_id,
                    reported.model.as_deref(),
                    reported.provider.as_deref(),
                    reported.reasoning_effort.as_deref(),
                    crate::activity_store::now_ms(),
                )?;
                self.channels.get_mut(session).ok_or(E::NotFound)?.ready = true;
                self.channels.get_mut(session).ok_or(E::NotFound)?.confirmed = true;
                if newly_confirmed && resumed && !is_side_question {
                    self.record_context_reground(session, ContextRegroundReason::Resumed)?;
                } else if newly_confirmed {
                    self.ensure_new_coordinator_reground(session)?;
                }
                self.observe_native_menu(session)?;
                let _ = self.reconcile_coordinator_settings_if_drifted(session)?;
                self.resume_retry_ready(session, &context.attempt_id)?;
                if self.state()?.session_startup_failures.contains_key(session) {
                    self.conversation.decide(
                        &format!("{}-startup-restored", context.attempt_id),
                        None,
                        &session,
                        |state| {
                            state.session_startup_failures.remove(session);
                            Ok(())
                        },
                    )?;
                }
                let accepted = self
                    .channels
                    .get(session)
                    .ok_or(E::NotFound)?
                    .pending
                    .iter()
                    .filter(|(_, frame)| frame.accepted)
                    .map(|(id, _)| id.clone())
                    .collect::<Vec<_>>();
                for turn in accepted {
                    self.ack_frame(session, &turn)?;
                }
            }
            event @ (ChannelEvent::SteeringWriteCompleted { .. }
            | ChannelEvent::SteeringAccepted { .. }
            | ChannelEvent::SteeringRejected { .. }) => {
                self.current_input_event(session, event)?;
            }
            ChannelEvent::InputAccepted {
                turn_key,
                native_turn,
            } => {
                self.conversation
                    .update_turn(&turn_key, TurnState::Accepted, native_turn)?;
                self.worker_fact(session, &turn_key, "delivery", FactKind::Delivery)?;
                self.delivered_material_context(&turn_key)?;
                self.channels
                    .get_mut(session)
                    .ok_or(E::NotFound)?
                    .pending
                    .get_mut(&turn_key)
                    .ok_or(E::CorruptStore)?
                    .accepted = true;
                if self.channels.get(session).is_some_and(|c| c.confirmed) {
                    self.ack_frame(session, &turn_key)?;
                }
            }
            ChannelEvent::TurnStarted {
                turn_key,
                native_turn,
            } => {
                // A start first seen after a stop was requested is the Agent
                // acknowledging the cancelled request (ACP reports receipt
                // and start only with the prompt's result), not work
                // beginning. The turn record follows the protocol; the Run is
                // not reported to its coordinator as started.
                let cancelled = self
                    .channels
                    .get(session)
                    .is_some_and(|channel| channel.stop_requested);
                self.conversation
                    .update_turn(&turn_key, TurnState::Running, native_turn)?;
                if !cancelled {
                    self.worker_fact(session, &turn_key, "started", FactKind::Started)?;
                }
            }
            ChannelEvent::AssistantText {
                turn_key,
                message_id,
                text,
                delta,
            } => {
                let turn = self.conversation.turn(&turn_key)?;
                if turn.summary_only {
                    // JSON fragments and text snapshots are not management
                    // results and must not leak into the ordinary chat stream.
                    if !text.is_empty() {
                        self.feed.observe(session, &turn_key);
                    }
                    return Ok(());
                }
                self.buffer_text(session, turn, &message_id, text, delta);
            }
            ChannelEvent::FinalResult {
                turn_key,
                outcome,
                result,
            } => {
                self.receive_summary_result(session, &turn_key, outcome, result)?;
            }
            ChannelEvent::TurnError { turn_key, error } => {
                self.receive_turn_error(session, &turn_key, &error)?;
            }
            ChannelEvent::TurnEnded {
                turn_key,
                outcome,
                usage,
            } => {
                if let Some(usage) = usage {
                    self.save_priced_usage(session, &turn_key, &usage)?;
                }
                self.finish_display_streams(session, &turn_key)?;
                self.finish_summary_without_result(&turn_key)?;
                self.invalidate_turn_permissions(&turn_key)?;
                self.conversation.update_turn(
                    &turn_key,
                    match outcome {
                        ChannelTurnOutcome::Completed => TurnState::Completed,
                        ChannelTurnOutcome::Failed => TurnState::Failed,
                        ChannelTurnOutcome::Interrupted => TurnState::Interrupted,
                    },
                    None,
                )?;
                if outcome != ChannelTurnOutcome::Completed {
                    self.invalidate_mcp_turn(&turn_key, "发起请求的原生轮次失败或被中断。")?;
                }
                self.release_turn_activities(&turn_key);
                let worker = self.channels.get(session).and_then(|c| c.worker.clone());
                let reported = self.channels.get(session).is_some_and(|c| c.reported);
                if worker.is_none() {
                    if outcome == ChannelTurnOutcome::Completed
                        && let Some(lead) = self.channels.get(session)
                    {
                        // The coordinator answered: its assistant works, also
                        // as an executor in a session of its own.
                        self.recent_failures
                            .clear(&lead.context.instance.instance_id);
                        let instance = lead.context.instance.instance_id.clone();
                        self.follow_up_lost_returns(&instance)?;
                    }
                    // A failed turn may never have reached the model: the
                    // next turn sends the full task board again.
                    if outcome == ChannelTurnOutcome::Failed
                        && let Some(lead) = self.channels.get_mut(session)
                    {
                        lead.board = None;
                    }
                }
                self.channels.get_mut(session).ok_or(E::NotFound)?.turn = None;
                self.channels
                    .get_mut(session)
                    .ok_or(E::NotFound)?
                    .idle_since = Some(Instant::now());
                if let Some(permit) = self
                    .channels
                    .get(session)
                    .and_then(|active| active.admission.as_ref())
                {
                    permit.end_work()?;
                }
                if let Some(worker) = worker {
                    if outcome == ChannelTurnOutcome::Completed {
                        // It works again: an earlier failure no longer counts.
                        self.recent_failures.clear(&worker.instance_id);
                    }
                    let task = self
                        .application
                        .task(&TaskId::new(worker.task_id.clone()).map_err(|_| E::InvalidInput)?)
                        .map_err(app_error)?
                        .task;
                    let submitted = task.submissions().iter().any(|s| {
                        s.run_id.as_str() == worker.run_id && s.revision.get() == worker.revision
                    });
                    let waiting = self.state()?.questions.values().any(|q| {
                        q.run_id.as_deref() == Some(&worker.run_id)
                            && q.answer.is_none()
                            && q.closed_reason.is_none()
                    });
                    let continuing =
                        self.settle_executor_retry(session, &turn_key, &worker, outcome)?;
                    // A completed turn can be waiting for a peer, not only a
                    // lab_question. Keep unsubmitted runs idle without inventing
                    // a reminder turn; actual messages drive further work.
                    if continuing {
                        // A passing upstream failure keeps the session open
                        // and idle (no parallel slot) for the Lab's
                        // continuation; its coordinator was told it waits.
                    } else if outcome != ChannelTurnOutcome::Completed
                        || (submitted
                            && !waiting
                            && (task.status() == prismlab_domain::TaskStatus::Completed
                                || task.control() == prismlab_domain::TaskControl::Cancelled
                                || task
                                    .runs()
                                    .iter()
                                    .find(|run| run.id.as_str() == worker.run_id)
                                    .is_none_or(|run| !run.is_live() || run.review_closed)))
                    {
                        self.channels.get_mut(session).ok_or(E::NotFound)?.closing = true;
                    } else if !submitted && !waiting && !reported {
                        // It said nothing through the Lab and will not go on
                        // by itself: its coordinator is told, and decides.
                        self.note_unreported_turn(&turn_key, &worker)?;
                    }
                }
                if outcome == ChannelTurnOutcome::Interrupted {
                    let claims = self
                        .channels
                        .get(session)
                        .ok_or(E::NotFound)?
                        .stop_tickets
                        .values()
                        .map(|ticket| ticket.claim().clone())
                        .collect::<Vec<_>>();
                    if let Some(worker) = self
                        .channels
                        .get(session)
                        .and_then(|channel| channel.worker.as_ref())
                    {
                        for claim in claims {
                            self.application
                                .acknowledge_native(&format!("runtime-{}", worker.run_id), &claim)
                                .map_err(app_error)?;
                        }
                    }
                }
            }
            ChannelEvent::WriteCompleted {
                turn_key: Some(turn),
                outcome,
                ..
            } => {
                let no_receipt = matches!(outcome, WriteOutcome::NotWritten)
                    && self
                        .channels
                        .get(session)
                        .and_then(|channel| channel.pending.get(&turn))
                        .is_some_and(|frame| !frame.accepted && !frame.written);
                if no_receipt {
                    self.conversation
                        .release_cost_reservation(&turn, CostReservationRelease::NotWritten)?;
                }
                if let Some(frame) = self
                    .channels
                    .get(session)
                    .ok_or(E::NotFound)?
                    .pending
                    .get(&turn)
                {
                    for ticket in &frame.tickets {
                        self.application
                            .finish_write(
                                ticket,
                                match outcome {
                                    WriteOutcome::Written { bytes } => {
                                        prismlab_application::WriteReceipt::Written {
                                            bytes: bytes as u64,
                                        }
                                    }
                                    WriteOutcome::NotWritten => {
                                        prismlab_application::WriteReceipt::NotWritten
                                    }
                                    WriteOutcome::Indeterminate {
                                        bytes_confirmed, ..
                                    } => prismlab_application::WriteReceipt::Indeterminate {
                                        bytes_confirmed: bytes_confirmed as u64,
                                    },
                                },
                            )
                            .map_err(app_error)?;
                    }
                }
                if let Some(frame) = self
                    .channels
                    .get_mut(session)
                    .ok_or(E::NotFound)?
                    .pending
                    .get_mut(&turn)
                {
                    frame.written = true;
                }
                if !matches!(outcome, WriteOutcome::Written { .. }) {
                    self.conversation
                        .update_turn(&turn, TurnState::Reconcile, None)?;
                    self.channels.get_mut(session).ok_or(E::NotFound)?.failed = true;
                    self.record_channel_problem(
                        session,
                        &format!("{turn}-input-write-unconfirmed"),
                        "原生输入写入未得到确定成功回执；该轮次已保留待核对。",
                    )?;
                }
                self.prune_frame(session, &turn)?;
            }
            ChannelEvent::PermissionRequested {
                turn_key,
                request_id,
                tool_item_id,
                kind,
                payload,
            } => {
                let turn = self.conversation.turn(&turn_key)?;
                let id = format!("{turn_key}:{request_id}");
                let summary_only = turn.summary_only;
                let mut fine_rule = if !summary_only {
                    self.fine_permission_match(session, &turn_key, &kind, &payload)?
                } else {
                    None
                };
                let PermissionDisplay {
                    summary,
                    allow_available,
                    high_risk,
                    risk_warnings,
                    known_lab_invalid_args,
                } = if kind == "Edit" && fine_rule.is_some() {
                    PermissionDisplay {
                        summary: format!(
                            "Edit\n文件：{}\n按本任务已批准的编辑范围单次放行。",
                            payload["file_path"].as_str().ok_or(E::CorruptStore)?
                        ),
                        allow_available: true,
                        high_risk: false,
                        risk_warnings: Vec::new(),
                        known_lab_invalid_args: false,
                    }
                } else {
                    permission_summary_classified(&kind, &payload)
                };
                let allow_available = allow_available && !summary_only;
                if !allow_available || high_risk {
                    fine_rule = None;
                }
                // Automatic mode starts every Agent without native approval
                // prompts (2026-10-25 user decision); a request that still
                // arrives is approved once by the Lab below, not shown.
                let automatic = !summary_only
                    && self.channels.get(session).is_some_and(|active| {
                        active.context.mode == ControlMode::Automatic
                            && !active.context.summary_only
                    });
                let lab_bridge_auto = !summary_only
                    && !automatic
                    && allow_available
                    && !high_risk
                    && is_auto_allowed_lab_bridge_tool(&kind);
                let auto_denied_invalid_args =
                    !summary_only && !automatic && known_lab_invalid_args;
                let auto_deny_reason = if auto_denied_invalid_args {
                    json!(summary.clone())
                } else {
                    serde_json::Value::Null
                };
                self.conversation
                    .decide(&format!("{id}-observed"), None, &(&kind,&summary), |state| {
                        state.approvals.insert(
                            id.clone(),
                            Approval {
                                id: id.clone(),
                                task_id: turn.task_id,
                                instance_id: turn.instance_id,
                                kind: kind.clone(),
                                summary: summary.clone(),
                                payload: json!({"session":session,"request_id":request_id,"turn":turn_key,"run":turn.run_id,"revision":turn.revision,"allow_available":allow_available,"high_risk":high_risk,"risk_warnings":risk_warnings,"automatic":automatic,"lab_bridge_auto":lab_bridge_auto,"auto_denied_invalid_args":auto_denied_invalid_args,"auto_deny_reason":auto_deny_reason,"tool_item_id":tool_item_id,"fine_auto_pending":fine_rule.is_some(),"fine_rule":fine_rule}),
                                decision: None,
                            },
                        );
                        Ok(())
                    })?;
                if !summary_only && let Some(item) = tool_item_id {
                    let turn = self.conversation.turn(&turn_key)?;
                    self.buffer_tool(session, &turn, &item, |entry| {
                        entry.anchor_approval(&id, &kind)
                    })?;
                    self.flush_feed()?;
                    self.conversation
                        .anchor_final_activity(&format!("act:{turn_key}:{item}"), &id)?;
                }
                if summary_only {
                    self.approve(&format!("{id}-summary-deny"), &id, false)?;
                } else if automatic {
                    self.auto_approve_permission(&id)?;
                } else if lab_bridge_auto {
                    self.auto_approve_lab_bridge_permission(&id)?;
                } else if auto_denied_invalid_args {
                    self.auto_deny_invalid_lab_permission(&id)?;
                } else if fine_rule.is_some() {
                    self.apply_fine_permission(&id)?;
                }
            }
            ChannelEvent::QuestionRequested {
                turn_key,
                request_id,
                question,
                input,
            } => {
                self.observe_native_question(session, &turn_key, &request_id, &question, input)?;
            }
            ChannelEvent::QuestionClosed {
                turn_key,
                request_id,
            } => {
                self.close_native_question(&format!("{turn_key}:question:{request_id}"))?;
            }
            ChannelEvent::QuestionUnsupported { .. } => {
                self.channels.get_mut(session).ok_or(E::NotFound)?.closing = true;
                self.native_question_problem(session, "此原生用户提问的形态无法完整安全展示；未代替用户作答。正在关闭本轮进程，请核对后恢复并重新提问。")?;
            }
            ChannelEvent::QuestionStopFailed { turn_key } => {
                if self
                    .channels
                    .get(session)
                    .is_some_and(|channel| channel.turn.as_deref() == Some(&turn_key))
                {
                    self.channels.get_mut(session).ok_or(E::NotFound)?.closing = true;
                    self.status_message(session, "停止已请求，但原生提问的取消答复未能确定送达；正在关闭受管理进程，轮次结果保留待核对。")?;
                }
            }
            ChannelEvent::PermissionResolved {
                turn_key,
                request_id,
            } => {
                let id = format!("{turn_key}:{request_id}");
                self.conversation
                    .decide(&format!("{id}-resolved"), None, &id, |state| {
                        if let Some(approval) = state.approvals.get_mut(&id) {
                            approval.payload["resolved"] = json!(true);
                        }
                        Ok(())
                    })?;
            }
            // Tool facts become structured activities attributed to the turn
            // that observed the native item, never chat messages. A
            // SummaryOnly turn has no activities, as it has no chat text.
            ChannelEvent::ToolObserved {
                turn_key,
                item_id,
                name,
                completed,
                payload,
                duration_ms,
            } => {
                let turn = self.conversation.turn(&turn_key)?;
                if !turn.summary_only {
                    let now = crate::activity_store::now_ms();
                    self.buffer_tool(session, &turn, &item_id, |entry| {
                        entry.observe(&name, completed, &payload, duration_ms, now)
                    })?;
                } else {
                    self.feed.observe(session, &turn_key);
                }
            }
            ChannelEvent::ToolOutput {
                turn_key,
                item_id,
                name,
                text,
                delta,
            } => {
                let turn = self.conversation.turn(&turn_key)?;
                if !turn.summary_only {
                    self.buffer_tool(session, &turn, &item_id, |entry| {
                        entry.output(&name, &text, delta)
                    })?;
                } else if !text.is_empty() {
                    self.feed.observe(session, &turn_key);
                }
            }
            ChannelEvent::Reasoning {
                turn_key,
                item_id,
                text,
                delta,
                completed,
            } => {
                let turn = self.conversation.turn(&turn_key)?;
                if matches!(
                    turn.state,
                    TurnState::Writing | TurnState::Accepted | TurnState::Running
                ) {
                    if turn.summary_only {
                        if !text.trim().is_empty() {
                            self.feed.observe(session, &turn_key);
                        }
                    } else {
                        let now = crate::activity_store::now_ms();
                        self.buffer_activity(
                            session,
                            &turn,
                            format!("act-reasoning:{turn_key}:{item_id}"),
                            |entry| entry.reasoning(&text, delta, completed, now),
                        )?;
                    }
                }
            }
            ChannelEvent::PlanUpdated { turn_key, steps } => {
                let turn = self.conversation.turn(&turn_key)?;
                if matches!(
                    turn.state,
                    TurnState::Writing | TurnState::Accepted | TurnState::Running
                ) {
                    if turn.summary_only {
                        if !steps.is_empty() {
                            self.feed.observe(session, &turn_key);
                        }
                    } else {
                        let now = crate::activity_store::now_ms();
                        self.buffer_activity(
                            session,
                            &turn,
                            format!("act-plan:{turn_key}"),
                            |entry| entry.update_plan(&steps, now),
                        )?;
                    }
                }
            }
            ChannelEvent::UsageUpdated { turn_key, usage } => {
                self.save_priced_usage(session, &turn_key, &usage)?;
            }
            ChannelEvent::ContextUsage {
                turn_key,
                used_tokens,
                window_tokens,
            } => {
                // Display only: a session report outside any turn belongs to
                // the session's latest turn; budgets never read it.
                let turn = match turn_key {
                    Some(turn) => Some(turn),
                    None => self.conversation.latest_session_turn(session)?,
                };
                if let Some(turn) = turn {
                    self.conversation.observe_turn_context(
                        &turn,
                        session,
                        ContextReading {
                            used_tokens,
                            window_tokens,
                            observed_at_ms: crate::activity_store::now_ms(),
                        },
                    )?;
                }
            }
            ChannelEvent::ContextCompacted { turn_key } => {
                let compacting_approval = self
                    .channels
                    .get(session)
                    .and_then(|channel| channel.compacting_approval.clone());
                self.observe_context_compacted(session, turn_key)?;
                if let Some(approval) = compacting_approval {
                    self.settle_pending_compaction_for(
                        session,
                        Some(approval.as_str()),
                        "compacted",
                        "主控上下文已压缩；下一轮将重新读取当前任务与计划。",
                    )?;
                } else {
                    self.settle_pending_compaction(
                        session,
                        "compacted",
                        "主控上下文已压缩；下一轮将重新读取当前任务与计划。",
                    )?;
                }
            }
            ChannelEvent::CompactionFailed { reason: _ } => {
                let compacting_approval = self
                    .channels
                    .get(session)
                    .and_then(|channel| channel.compacting_approval.clone());
                if let Some(approval) = compacting_approval.as_deref() {
                    self.settle_pending_compaction_for(
                        session,
                        Some(approval),
                        "failed",
                        "上下文压缩失败，已保留原上下文。",
                    )?;
                } else {
                    self.settle_pending_compaction(
                        session,
                        "failed",
                        "上下文压缩失败，已保留原上下文。",
                    )?;
                }
                if self.channels.get(session).is_some_and(|channel| {
                    channel.role == MessageAuthor::Coordinator && channel.turn.is_none()
                }) {
                    let _ = self.close_channel(session)?;
                }
            }
            ChannelEvent::WriteCompleted {
                write_id,
                turn_key: None,
                outcome,
            } => {
                let compaction = self
                    .channels
                    .get_mut(session)
                    .ok_or(E::NotFound)?
                    .compaction_writes
                    .remove(&write_id);
                if compaction.is_none() {
                    self.native_answer_written(session, write_id, &outcome)?;
                } else if !matches!(outcome, WriteOutcome::Written { .. }) {
                    self.settle_pending_compaction_for(
                        session,
                        compaction.as_deref(),
                        "failed",
                        "上下文压缩指令未能写入原生进程，已保留原上下文。",
                    )?;
                    let _ = self.close_channel(session)?;
                }
                if compaction.is_none() {
                    if let Some(approval) = self
                        .channels
                        .get(session)
                        .ok_or(E::NotFound)?
                        .permission_writes
                        .get(&write_id)
                        .cloned()
                    {
                        let written = matches!(outcome, WriteOutcome::Written { .. });
                        // Native write counters restart with the process. The
                        // approval includes its turn, so cold resumes cannot reuse
                        // a prior attempt's durable receipt identity.
                        self.conversation.decide(
                            &format!("{approval}-write-{write_id}"),
                            None,
                            &(approval.as_str(), written),
                            |state| {
                                let approval =
                                    state.approvals.get_mut(&approval).ok_or(E::CorruptStore)?;
                                approval.payload["response_delivery"] =
                                    json!(if written { "written" } else { "reconcile" });
                                Ok(())
                            },
                        )?;
                        if !written {
                            self.channels.get_mut(session).ok_or(E::NotFound)?.failed = true;
                            self.record_channel_problem(
                                session,
                                &format!("{approval}-write-{write_id}-unconfirmed"),
                                "原生权限答复写入结果不确定；请停止并核对该原生进程后恢复。",
                            )?;
                        }
                    }
                    if let Some(ticket) = self
                        .channels
                        .get(session)
                        .ok_or(E::NotFound)?
                        .stop_tickets
                        .get(&write_id)
                    {
                        self.application
                            .finish_write(
                                ticket,
                                match outcome {
                                    WriteOutcome::Written { bytes } => {
                                        prismlab_application::WriteReceipt::Written {
                                            bytes: bytes as u64,
                                        }
                                    }
                                    WriteOutcome::NotWritten => {
                                        prismlab_application::WriteReceipt::NotWritten
                                    }
                                    WriteOutcome::Indeterminate {
                                        bytes_confirmed, ..
                                    } => prismlab_application::WriteReceipt::Indeterminate {
                                        bytes_confirmed: bytes_confirmed as u64,
                                    },
                                },
                            )
                            .map_err(app_error)?;
                    }
                    if !matches!(outcome, WriteOutcome::Written { .. })
                        && self.channels.get(session).is_some_and(|channel| {
                            channel.stop_tickets.contains_key(&write_id)
                                || channel.control_writes.contains(&write_id)
                        })
                    {
                        self.channels.get_mut(session).ok_or(E::NotFound)?.failed = true;
                        self.record_channel_problem(
                        session,
                        &format!("stop-write-{write_id}-unconfirmed"),
                        "停止请求写入结果未确认；请再次停止该会话以关闭受管理进程并核对实际状态。",
                    )?;
                    }
                }
            }
            ChannelEvent::ProcessExited(exit) => {
                self.settle_pending_compaction(
                    session,
                    "failed",
                    "主控进程在上下文压缩完成前退出，已保留原上下文。",
                )?;
                self.channels
                    .get_mut(session)
                    .ok_or(E::NotFound)?
                    .process_exited = true;
                let context = self
                    .channels
                    .get(session)
                    .ok_or(E::NotFound)?
                    .context
                    .clone();
                let resume_startup = self.resume_startup_exited(session)?;
                if let Some(worker) = self
                    .channels
                    .get(session)
                    .filter(|c| !c.parking && !resume_startup)
                    .and_then(|c| c.worker.clone())
                {
                    // A continuation still waiting cannot reach this process:
                    // its failure is reported first, so the exit folds into it.
                    self.executor_retry_exited(session, &worker.run_id)?;
                    // Exit code 0 is not proof of a successful turn. A native
                    // error remains a failure; a missing terminal (including a
                    // failure held for a lost stop receipt) remains unknown.
                    let latest = self
                        .conversation
                        .latest_run_turn(&worker.task_id, &worker.run_id)?
                        .filter(|turn| {
                            turn.session_id == session && turn.attempt_id == context.attempt_id
                        });
                    let failed =
                        latest.is_some() && self.conversation.latest_turn_failed(session)?;
                    // The exit code of a process the Lab itself is ending says
                    // nothing about the Agent: a requested stop is an
                    // interruption, and a session closed after its turn is
                    // judged by that turn.
                    let (lab_closing, stop_requested) = self
                        .channels
                        .get(session)
                        .map_or((false, false), |c| (c.stopping(), c.stop_requested));
                    let kind = if failed {
                        FactKind::Exited(prismlab_application::Exit::Failed)
                    } else if stop_requested {
                        FactKind::Exited(prismlab_application::Exit::Interrupted)
                    } else if !exit.success && !lab_closing {
                        FactKind::Exited(prismlab_application::Exit::Failed)
                    } else {
                        match latest.map(|turn| turn.state) {
                            Some(TurnState::Completed) => FactKind::Exited(prismlab_application::Exit::Succeeded),
                            Some(TurnState::Interrupted) => FactKind::Exited(prismlab_application::Exit::Interrupted),
                            _ => FactKind::Observation {
                                category: "native_exit_unconfirmed".into(),
                                detail: "原生进程已退出，但本次尝试没有已确认的轮次终态；保留待核对，不视为执行成功，也不自动重试。".into(),
                            },
                        }
                    };
                    self.record_worker_fact(
                        &worker,
                        &format!("{}-exit", context.attempt_id),
                        kind,
                    )?;
                }
                self.channels.get_mut(session).ok_or(E::NotFound)?.closing = true;
            }
            ChannelEvent::StartupFailed { code, error } => {
                self.settle_pending_compaction(
                    session,
                    "failed",
                    "主控会话未能启动，已保留原上下文。",
                )?;
                let error = error.as_ref().map(TurnError::from_native);
                let channel = self.channels.get(session).ok_or(E::NotFound)?;
                let attempt = channel.context.attempt_id.clone();
                let worker = channel.worker.clone();
                let instance = channel.context.instance.instance_id.clone();
                let mode = channel.context.mode;
                let summary_only = channel.context.summary_only;
                let mut has_live_coordinator_turn = false;
                if worker.is_none()
                    && let Some(turn_id) = channel.turn.as_deref()
                {
                    let turn = self.conversation.turn(turn_id)?;
                    if turn.session_id == session
                        && turn.role == MessageAuthor::Coordinator
                        && !matches!(
                            turn.state,
                            TurnState::Completed
                                | TurnState::Interrupted
                                | TurnState::Failed
                                | TurnState::Abandoned
                        )
                    {
                        for message_id in &turn.messages {
                            let message = self.conversation.message(message_id)?;
                            if message.author == MessageAuthor::User
                                && message.kind == MessageKind::Text
                                && message.task_id.is_none()
                                && message.run_id.is_none()
                                && message.source_outbox.is_none()
                            {
                                has_live_coordinator_turn = true;
                                break;
                            }
                        }
                    }
                }
                let has_queued_coordinator_work = worker.is_none()
                    && !self
                        .coordinator_batch(&instance, mode, Some(summary_only))?
                        .1
                        .is_empty();
                self.channels.get_mut(session).ok_or(E::NotFound)?.failed = true;
                self.session_command(
                    format!("{attempt}-startup-failed"),
                    session,
                    SessionCommand::MarkInterrupted {
                        attempt: attempt.clone(),
                        reason: crate::diagnostics::startup_failure_message(code).into(),
                    },
                    false,
                )?;
                self.conversation.decide(
                    &format!("{attempt}-startup-failure"),
                    None,
                    &(session, &attempt, code),
                    |state| {
                        state.session_startup_failures.insert(
                            session.into(),
                            SessionStartupFailure {
                                attempt_id: attempt.clone(),
                                code: code.into(),
                                error: error.clone(),
                            },
                        );
                        Ok(())
                    },
                )?;
                let saved = self
                    .state()?
                    .session_startup_failures
                    .get(session)
                    .cloned()
                    .ok_or(E::CorruptStore)?;
                let detail = match &saved.error {
                    Some(error) => format!(
                        "{}（{} / {}）{}",
                        crate::diagnostics::startup_failure_message(code),
                        error.code,
                        error.category,
                        error
                            .message
                            .as_deref()
                            .map(|message| format!(
                                "\n{}（已脱敏{}）：\n{message}",
                                if error.source == "local" {
                                    "Lab 诊断"
                                } else {
                                    "原生原因"
                                },
                                if error.truncated { "、已截断" } else { "" }
                            ))
                            .unwrap_or_default(),
                    ),
                    None => crate::diagnostics::startup_failure_message(code).into(),
                };
                let auto_restore = self.arm_resume_retry(session, code)?;
                if !auto_restore
                    && self
                        .state()?
                        .session_resume_retries
                        .get(session)
                        .is_some_and(|row| {
                            row.failed_attempt_id == attempt
                                || row.started_attempt_id.as_deref() == Some(attempt.as_str())
                        })
                {
                    self.remove_resume_retry(session, code)?;
                }
                if let Some(worker) = worker {
                    self.record_worker_fact(
                        &worker,
                        &format!("{attempt}-startup-observed"),
                        FactKind::Observation {
                            category: "native_startup_failed".into(),
                            detail: format!(
                                "{}{}",
                                detail,
                                if auto_restore {
                                    "Lab 将按记录的退避继续恢复登记的同一会话。"
                                } else {
                                    ""
                                }
                            ),
                        },
                    )?;
                } else if !auto_restore
                    && (has_live_coordinator_turn || has_queued_coordinator_work)
                {
                    self.status_message_once(
                        session,
                        &format!("{attempt}-startup-failure-notice"),
                        &detail,
                    )?;
                }
            }
            ChannelEvent::LiveSettingRejected { categories, reason } => {
                if let Some(active) = self.channels.get_mut(session).filter(|c| !c.closed) {
                    for category in &categories {
                        active.settings_drift.insert(category.clone());
                    }
                }
                if let Some((instance_id, target)) = self.channels.get(session).and_then(|c| {
                    (!c.closed).then(|| {
                        (
                            c.context.instance.instance_id.clone(),
                            lifecycle::RestartTarget {
                                session_id: session.into(),
                                attempt_id: c.context.attempt_id.clone(),
                                role: c.role,
                            },
                        )
                    })
                }) && !categories.is_empty()
                {
                    let command = fresh_id("live-setting-rejected-")?;
                    self.conversation
                        .decide(&command, None, &(session, &categories), |state| {
                            lifecycle::mark_restart(
                                state,
                                &instance_id,
                                vec![target.clone()],
                                categories.iter().cloned(),
                                None,
                            );
                            Ok(())
                        })?;
                }
                let detail = match reason {
                    Some(reason) if !reason.trim().is_empty() => format!(
                        "运行中动态应用新设置被原生运行时拒绝，已标记为需要重启生效：{reason}"
                    ),
                    _ => "运行中动态应用新设置被原生运行时拒绝，已标记为需要重启生效。".into(),
                };
                self.status_message(session, &detail)?;
            }
            ChannelEvent::RuntimeModelUpdated(report) => {
                if let Some(attempt) = self
                    .channels
                    .get(session)
                    .map(|active| active.context.attempt_id.clone())
                {
                    self.conversation.confirm_attempt_with_effort(
                        &attempt,
                        report.model.as_deref(),
                        report.provider.as_deref(),
                        report.reasoning_effort.as_deref(),
                        crate::activity_store::now_ms(),
                    )?;
                }
                self.observe_native_menu(session)?;
            }
            ChannelEvent::NativeCommandsUpdated { commands } => {
                if let Some(instance_id) = self
                    .channels
                    .get(session)
                    .map(|active| active.context.instance.instance_id.clone())
                {
                    let sanitized = prismlab_host::sanitize_native_commands(commands);
                    if self.native_commands.get(&instance_id) != Some(&sanitized) {
                        self.native_commands.insert(instance_id, sanitized);
                        self.native_commands_generation =
                            self.native_commands_generation.wrapping_add(1);
                    }
                }
            }
            ChannelEvent::Diagnostic { code } => {
                let channel = self.channels.get_mut(session).ok_or(E::NotFound)?;
                if let Some(message) = channel.diagnostics.observe(channel.turn.as_deref(), code) {
                    self.status_message(session, message)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn worker_fact(
        &mut self,
        session: &str,
        turn: &str,
        suffix: &str,
        kind: FactKind,
    ) -> Result<(), E> {
        if let Some(worker) = self.channels.get(session).and_then(|c| c.worker.clone()) {
            let task = self
                .application
                .task(&TaskId::new(worker.task_id.clone()).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?
                .task;
            let run = task
                .runs()
                .iter()
                .find(|run| run.id.as_str() == worker.run_id)
                .ok_or(E::CorruptStore)?;
            // Each input has its own ChatTurn receipts. Delivery and start are
            // durable Run facts: a later answer or message is not a new run.
            if matches!(kind, FactKind::Delivery) && run.delivered
                || matches!(kind, FactKind::Started) && run.started
            {
                return Ok(());
            }
            self.record_worker_fact(&worker, &format!("{turn}-{suffix}"), kind)?;
        }
        Ok(())
    }
    fn register_worker_runtime(&self, worker: Option<&WorkerAssignment>) -> Result<(), E> {
        if let Some(worker) = worker {
            self.add_principal(
                format!("runtime-{}", worker.run_id),
                Role::Runtime {
                    task: worker.task_id.clone(),
                    run: worker.run_id.clone(),
                    instance: worker.instance_id.clone(),
                },
            )?;
        }
        Ok(())
    }
    pub(crate) fn record_worker_fact(
        &mut self,
        worker: &WorkerAssignment,
        id: &str,
        kind: FactKind,
    ) -> Result<(), E> {
        let named_failure = matches!(&kind, FactKind::Exited(prismlab_application::Exit::Failed));
        let credential = format!("runtime-{}", worker.run_id);
        self.add_principal(
            credential.clone(),
            Role::Runtime {
                task: worker.task_id.clone(),
                run: worker.run_id.clone(),
                instance: worker.instance_id.clone(),
            },
        )?;
        let revision = if matches!(&kind, FactKind::Adoption { .. } | FactKind::Submitted(_)) {
            worker.revision
        } else {
            // Run-level lifecycle facts keep the immutable dispatched binding;
            // later revision inputs have separate turn/adoption receipts.
            self.application
                .task(&TaskId::new(&worker.task_id).map_err(|_| E::InvalidInput)?)
                .map_err(app_error)?
                .task
                .runs()
                .iter()
                .find(|r| r.id.as_str() == worker.run_id)
                .ok_or(E::NotFound)?
                .dispatched_revision
                .get()
        };
        self.application
            .execute(
                &credential,
                CommandRequest {
                    id: id.into(),
                    task_id: TaskId::new(worker.task_id.clone()).map_err(|_| E::InvalidInput)?,
                    expected_version: None,
                    command: Command::RecordFact(Fact {
                        run_id: worker.run_id.clone(),
                        revision,
                        instance_id: worker.instance_id.clone(),
                        kind,
                    }),
                },
            )
            .map_err(app_error)?;
        if named_failure {
            self.named_run_failed(id, worker)?;
        }
        Ok(())
    }
    fn reconcile_facts(&mut self) -> Result<(), E> {
        let state = self.state()?;
        let coordinator = state.coordinator.map(|coordinator| coordinator.instance_id);
        let mut after = None;
        loop {
            let page = self
                .application
                .pending_fact_page(after.as_deref(), 256)
                .map_err(app_error)?;
            after = page.next_after;
            for inbox in page.items {
                let id = inbox.id;
                let view = self.application.task(&inbox.task_id).map_err(app_error)?;
                let owner = view.task.coordinator().map(|id| id.as_str());
                if owner.is_some_and(|id| coordinator.as_deref() != Some(id))
                    || !state.instances.contains_key(&inbox.fact.instance_id)
                {
                    continue;
                }
                let credential = self.task_action_credential(owner)?;
                self.application
                    .execute(
                        &credential,
                        CommandRequest {
                            id: format!("reconcile-{id}-{}", view.version),
                            task_id: view.task.id().clone(),
                            expected_version: Some(view.version),
                            command: Command::ReconcileFact {
                                inbox_id: id.clone(),
                            },
                        },
                    )
                    .map_err(app_error)?;
            }
            if after.is_none() {
                break;
            }
        }
        Ok(())
    }
    pub(crate) fn status_message(&mut self, session: &str, text: &str) -> Result<(), E> {
        self.append_status_message(session, fresh_id("status-")?, text)
    }

    pub(crate) fn status_message_once(
        &mut self,
        session: &str,
        id: &str,
        text: &str,
    ) -> Result<(), E> {
        match self.conversation.message(id) {
            Ok(_) => return Ok(()),
            Err(E::NotFound) => {}
            Err(error) => return Err(error),
        }
        self.append_status_message(session, id.into(), text)
    }

    fn append_status_message(&mut self, session: &str, id: String, text: &str) -> Result<(), E> {
        self.conversation.append(ChatMessage {
            id,
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: self
                .channels
                .get(session)
                .map(|c| c.context.instance.instance_id.clone()),
            task_id: self
                .channels
                .get(session)
                .and_then(|c| c.worker.as_ref().map(|w| w.task_id.clone())),
            run_id: self
                .channels
                .get(session)
                .and_then(|c| c.worker.as_ref().map(|w| w.run_id.clone())),
            kind: MessageKind::Status,
            text: text.into(),
            delivery: MessageDelivery::Processed,
            turn_id: self.channels.get(session).and_then(|c| c.turn.clone()),
            recipient: None,
            source_outbox: None,
            target_run: None,
        })?;
        Ok(())
    }
    fn collect_feedback(&mut self) -> Result<(), E> {
        let mut after = Some(self.feedback_mirrored_through);
        loop {
            let page = self
                .application
                .queued_page(
                    prismlab_application::MessageKind::Feedback,
                    None,
                    after,
                    256,
                )
                .map_err(app_error)?;
            after = page.next_after;
            for record in page.items {
                if record.message.kind != prismlab_application::MessageKind::Feedback {
                    continue;
                }
                let recipient = match record.message.recipient {
                    prismlab_application::Recipient::Instance(recipient) => {
                        let task = self
                            .application
                            .task(&TaskId::new(&record.message.task).map_err(|_| E::CorruptStore)?)
                            .map_err(app_error)?
                            .task;
                        Some(
                            task.coordinator()
                                .map(|id| id.as_str().to_owned())
                                .unwrap_or(recipient),
                        )
                    }
                    prismlab_application::Recipient::User => None,
                };
                let id = format!("feedback-{}", record.id);
                if self.conversation.message_exists(&id)? {
                    if recipient.is_none() {
                        self.application
                            .retire_mirrored_feedback(&self.dispatcher, record.id, now_millis()?)
                            .map_err(app_error)?;
                    }
                    self.feedback_mirrored_through = record.id;
                    continue;
                }
                let user_only = recipient.is_none();
                self.conversation.append(ChatMessage {
                    id,
                    sequence: 0,
                    author: MessageAuthor::Lab,
                    instance_id: Some(record.message.executor),
                    task_id: Some(record.message.task),
                    run_id: Some(record.message.run),
                    kind: MessageKind::Status,
                    text: serde_json::to_string(&record.message.command)
                        .map_err(|_| E::InvalidInput)?,
                    delivery: if recipient.is_some() {
                        MessageDelivery::Queued
                    } else {
                        MessageDelivery::Processed
                    },
                    turn_id: None,
                    recipient,
                    source_outbox: Some(record.id),
                    target_run: None,
                })?;
                if user_only {
                    self.application
                        .retire_mirrored_feedback(&self.dispatcher, record.id, now_millis()?)
                        .map_err(app_error)?;
                }
                self.feedback_mirrored_through = record.id;
            }
            if after.is_none() {
                break;
            }
        }
        Ok(())
    }
    /// Runs per instance that wait for an executor session or occupy one now:
    /// a dispatch awaiting the user's approval, a queued assignment, a
    /// starting session, or a session in a turn.
    pub(crate) fn worker_load(&self) -> Result<BTreeMap<String, usize>, E> {
        let mut runs = BTreeSet::new();
        for assignment in self.worker_assignments()? {
            runs.insert((assignment.instance_id, assignment.run_id));
        }
        // Counted so that several dispatches proposed in one Fine-mode turn
        // spread over the team instead of all choosing the same member. The
        // key is the Run the approval will create.
        for approval in self.state()?.approvals.values() {
            if approval.kind == "dispatch"
                && approval.decision.is_none()
                && let Some(run) = approval.payload["run"].as_str()
            {
                runs.insert((approval.instance_id.clone(), run.to_owned()));
            }
        }
        for channel in self.channels.values() {
            if let Some(worker) = &channel.worker
                && channel.occupies_slot()
            {
                runs.insert((worker.instance_id.clone(), worker.run_id.clone()));
            }
        }
        let mut load = BTreeMap::new();
        for (instance, _) in runs {
            *load.entry(instance).or_insert(0) += 1;
        }
        Ok(load)
    }

    /// Why Runs wait, by Run: `paused`, `budget`, `parallel_limit` or
    /// `sessions` for a dispatched Run whose input is ready and that has no
    /// session yet, and `input_parallel_limit` (or `sessions` for a held
    /// recovery resume) for an open Run whose new input waits for a slot. A
    /// Run absent here is either started or starts at the next tick.
    pub fn queue_reasons(&self) -> Result<BTreeMap<String, &'static str>, E> {
        let mut waiting = vec![];
        let mut result = BTreeMap::new();
        for assignment in self.worker_assignments()? {
            if let Some(reason) = self.member_worker_input_hold(&assignment)? {
                result.insert(assignment.run_id.clone(), reason);
                continue;
            }
            if assignment.session_id.is_none() && self.worker_input_available(&assignment)? {
                waiting.push(assignment.run_id);
            }
        }
        let reason = if waiting.is_empty() {
            None
        } else if !self.execution_permitted()? {
            if self.state()?.control != LabControl::Active || self.shutdown_requested {
                Some("paused")
            } else {
                Some("budget")
            }
        } else if self.executor_slots_used() >= self.parallel_limit()? {
            Some("parallel_limit")
        } else if self.session_table_full() {
            Some(self.session_capacity_reason())
        } else {
            None
        };
        if let Some(reason) = reason {
            result.extend(waiting.into_iter().map(|run| (run, reason)));
        }
        let state = self.state()?;
        let workers = self
            .channels
            .values()
            .filter_map(|channel| {
                (!channel.closed && channel.turn.is_none())
                    .then_some(channel.worker.as_ref())
                    .flatten()
            })
            .chain(state.worker_resumes.values())
            .chain(
                state
                    .parked_sessions
                    .values()
                    .map(|session| &session.worker),
            )
            .chain(
                state
                    .session_resume_retries
                    .values()
                    .filter_map(|retry| retry.worker.as_ref()),
            );
        for worker in workers {
            if let Some(reason) = self.member_worker_input_hold(worker)? {
                result.insert(worker.run_id.clone(), reason);
            }
        }
        for (run, reason) in &self.held_wakes {
            result.entry(run.clone()).or_insert(*reason);
        }
        Ok(result)
    }

    pub(crate) fn worker_assignments(&self) -> Result<Vec<WorkerAssignment>, E> {
        let mut result = vec![];
        let unresolved = self.conversation.active_turns()?;
        let mut task_cache = BTreeMap::new();
        let mut after = None;
        loop {
            let page = self
                .application
                .queued_page(prismlab_application::MessageKind::Execute, None, after, 256)
                .map_err(app_error)?;
            after = page.next_after;
            for record in page.items {
                if record.message.kind != prismlab_application::MessageKind::Execute {
                    continue;
                }
                if unresolved.iter().any(|turn| {
                    turn.run_id.as_deref() == Some(&record.message.run)
                        && turn.state == TurnState::Reconcile
                }) {
                    continue;
                }
                if !task_cache.contains_key(&record.message.task) {
                    let task = self
                        .application
                        .task(&TaskId::new(&record.message.task).map_err(|_| E::InvalidInput)?)
                        .map_err(app_error)?
                        .task;
                    task_cache.insert(record.message.task.clone(), task);
                }
                let task = task_cache
                    .get(&record.message.task)
                    .ok_or(E::CorruptStore)?;
                if task.control() != TaskControl::Active {
                    continue;
                }
                let run = task
                    .runs()
                    .iter()
                    .find(|run| run.id.as_str() == record.message.run)
                    .ok_or(E::CorruptStore)?;
                if !run.is_live() {
                    continue;
                }
                let session = self
                    .channels
                    .iter()
                    .find(|(_, active)| {
                        !active.closed
                            && active.worker.as_ref().is_some_and(|worker| {
                                worker.run_id == record.message.run
                                    && worker.task_id == record.message.task
                            })
                    })
                    .map(|(session, _)| session.clone());
                if session.is_none()
                    && self
                        .application
                        .run_started(&record.message.task, &record.message.run)
                        .map_err(app_error)?
                {
                    continue;
                }
                result.push(WorkerAssignment {
                    task_id: record.message.task,
                    run_id: record.message.run,
                    instance_id: record.message.executor,
                    revision: record.message.revision,
                    authorization_id: run.authorization_id.as_str().into(),
                    session_id: session,
                });
            }
            if after.is_none() {
                break;
            }
        }
        Ok(result)
    }

    /// Close idle worker processes once their task is accepted, cancelled, or
    /// their Run has been closed for rework. Workers waiting for review stay
    /// resident until accepted, stopped, or reclaimed under capacity pressure
    /// (2026-12-03 user decision).
    fn close_finished_workers(&mut self) -> Result<(), E> {
        let state = self.state()?;
        let mut to_close = vec![];
        for (session, active) in &self.channels {
            if active.closed
                || active.failed
                || active.closing
                || active.stopping()
                || active.turn.is_some()
            {
                continue;
            }
            let Some(worker) = active.worker.as_ref() else {
                continue;
            };
            let task = self
                .application
                .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?
                .task;
            let finished = task.status() == prismlab_domain::TaskStatus::Completed
                || task.control() == prismlab_domain::TaskControl::Cancelled
                || task
                    .runs()
                    .iter()
                    .find(|run| run.id.as_str() == worker.run_id)
                    .is_none_or(|run| !run.is_live() || run.review_closed);
            if !finished {
                continue;
            }
            let waiting = state.questions.values().any(|q| {
                q.run_id.as_deref() == Some(&worker.run_id)
                    && q.answer.is_none()
                    && q.closed_reason.is_none()
            });
            if !waiting {
                to_close.push(session.clone());
            }
        }
        for session in to_close {
            if let Some(active) = self.channels.get_mut(&session) {
                active.closing = true;
            }
        }
        Ok(())
    }

    fn stop_tasks(&mut self) -> Result<(), E> {
        let mut after = None;
        loop {
            let page = self
                .application
                .queued_page(prismlab_application::MessageKind::Stop, None, after, 256)
                .map_err(app_error)?;
            after = page.next_after;
            for record in page.items {
                if record.message.kind != prismlab_application::MessageKind::Stop {
                    continue;
                }
                let Some(session) = self
                    .channels
                    .iter()
                    .find(|(_, channel)| {
                        !channel.closed
                            && channel.worker.as_ref().is_some_and(|worker| {
                                worker.task_id == record.message.task
                                    && worker.run_id == record.message.run
                            })
                    })
                    .map(|(id, _)| id.clone())
                else {
                    self.stop_parked_run(
                        &format!("stop-outbox-{}", record.id),
                        &record.message.task,
                        &record.message.run,
                    )?;
                    continue;
                };
                let active = self.channels.get(&session).ok_or(E::NotFound)?;
                if active.closing || !active.stop_tickets.is_empty() {
                    continue;
                }
                let Some(turn) = active.turn.clone() else {
                    let active = self.channels.get_mut(&session).ok_or(E::NotFound)?;
                    active.stop_requested = true;
                    active.parking = false;
                    active.closing = true;
                    let _ = self.close_channel(&session)?;
                    continue;
                };
                let now = now_millis()?;
                let claim = match self.application.claim_message(
                    &self.dispatcher,
                    record.id,
                    fresh_id("stop-claim-")?,
                    now,
                    60_000,
                ) {
                    Ok(claim) => claim,
                    Err(ApplicationError::DeliveryBlocked) => continue,
                    Err(error) => return Err(app_error(error)),
                };
                let ticket = self
                    .application
                    .begin_delivery(&self.dispatcher, &claim, now)
                    .map_err(app_error)?;
                let active = self.channels.get_mut(&session).ok_or(E::NotFound)?;
                match active.channel.interrupt(&turn) {
                    Ok(write) => {
                        active.stop_requested = true;
                        active.parking = false;
                        active.interrupted.insert(turn);
                        active.stop_tickets.insert(write, ticket);
                    }
                    Err(error) => {
                        self.application
                            .finish_write(&ticket, prismlab_application::WriteReceipt::NotWritten)
                            .map_err(app_error)?;
                        return Err(error);
                    }
                }
            }
            if after.is_none() {
                break;
            }
        }
        Ok(())
    }

    /// One bounded step of closing a channel. An incomplete report keeps the
    /// channel `Stopping` (retained, no input or bridge calls) for later
    /// steps until the close budget runs out; only then, or on a termination
    /// or wait error, is it marked failed for explicit reconciliation. An
    /// A real turn is never relabelled: a complete close leaves it `Reconcile`.
    /// Disposable side-question turns are settled before closure instead.
    pub(crate) fn close_channel(&mut self, session: &str) -> Result<Closure, E> {
        let budget = self.close_budget;
        let active = self.channels.get_mut(session).ok_or(E::NotFound)?;
        if active.closed {
            return Ok(Closure::Closed);
        }
        active.closing = true;
        let since = *active.stopping_since.get_or_insert_with(Instant::now);
        let step_started = Instant::now();
        // A report is bounded by the channel; drain additional ready batches.
        for _ in 0..64 {
            let report = self
                .channels
                .get_mut(session)
                .ok_or(E::NotFound)?
                .channel
                .shutdown_step(Duration::from_millis(5));
            let report = match report {
                Ok(report) => report,
                Err(error) => {
                    self.settle_compaction_on_channel_close(
                        session,
                        "主控会话关闭时未能确认上下文压缩，已保留当前上下文。",
                    )?;
                    self.abort_side_question_on_close(session)?;
                    return Err(error);
                }
            };
            self.channels
                .get_mut(session)
                .ok_or(E::NotFound)?
                .retained
                .extend(report.events);
            while let Some(event) = self
                .channels
                .get(session)
                .and_then(|channel| channel.retained.front().cloned())
            {
                let role = self.channels.get(session).map(ActiveChannel::channel_role);
                let side_question = matches!(role, Some(ChannelRole::SideQuestion { .. }));
                if side_question {
                    self.channels
                        .get_mut(session)
                        .ok_or(E::NotFound)?
                        .retained
                        .pop_front();
                }
                let result = match role {
                    Some(ChannelRole::SideQuestion { exchange_id }) => {
                        self.side_question_event(session, &exchange_id, event.clone())
                    }
                    _ => self.event(session, event.clone()),
                };
                if let Err(error) = result {
                    if side_question {
                        self.channels
                            .get_mut(session)
                            .ok_or(E::NotFound)?
                            .retained
                            .push_front(event);
                    }
                    return Err(error);
                }
                if !side_question {
                    self.channels
                        .get_mut(session)
                        .ok_or(E::NotFound)?
                        .retained
                        .pop_front();
                }
            }
            self.flush_feed()?;
            // More output is ready: only the last batch of a call decides.
            if report.batch_limit_reached {
                if step_started.elapsed() >= Duration::from_millis(5) {
                    break;
                }
                continue;
            }
            self.abort_side_question_on_close(session)?;
            let already_exited = report.complete
                && self
                    .channels
                    .get(session)
                    .is_some_and(|active| active.process_exited);
            if report.wait_error.is_some() || report.termination_error.is_some() && !already_exited
            {
                // A definite failure: waiting longer cannot confirm closure.
                self.settle_compaction_on_channel_close(
                    session,
                    "主控会话关闭时未能确认上下文压缩，已保留当前上下文。",
                )?;
                let active = self.channels.get_mut(session).ok_or(E::NotFound)?;
                active.stopping_since = None;
                active.failed = true;
                return Err(E::InvalidTransition);
            }
            if report.complete {
                self.settle_compaction_on_channel_close(
                    session,
                    "主控会话已关闭，未能确认上下文压缩，已保留当前上下文。",
                )?;
                let context = self
                    .channels
                    .get(session)
                    .ok_or(E::NotFound)?
                    .context
                    .clone();
                if let Some(turn) = self
                    .channels
                    .get(session)
                    .and_then(|channel| channel.turn.clone())
                {
                    self.conversation
                        .update_turn(&turn, TurnState::Reconcile, None)?;
                }
                self.session_command(format!("{}-closed",context.attempt_id),session,SessionCommand::CloseAttempt { attempt:context.attempt_id.clone(), evidence:"Owned process and streams fully closed without termination or wait error.".into() },false)?;
                if let Some(worker) = self
                    .channels
                    .get(session)
                    .filter(|active| active.stop_requested && !active.parking)
                    .and_then(|active| active.worker.clone())
                    && self
                        .application
                        .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
                        .map_err(app_error)?
                        .task
                        .runs()
                        .iter()
                        .any(|run| run.id.as_str() == worker.run_id && run.is_live())
                {
                    self.record_worker_fact(
                        &worker,
                        &format!("{}-confirmed-stop-exit", context.attempt_id),
                        FactKind::Exited(prismlab_application::Exit::Interrupted),
                    )?;
                }
                let invalidate_mcp = self.channels.get(session).is_some_and(|active| {
                    active.turn.is_some() || active.stop_requested && !active.parking
                });
                let current_state = self.state()?;
                let needs_permission_close =
                    current_state.approvals.values().any(|approval| {
                        approval.payload["session"] == session
                            && (approval.kind != "mcp_call"
                                && approval.payload["invalidated"] != json!(true)
                                || approval.kind == "mcp_call"
                                    && invalidate_mcp
                                    && approval.payload["invalidated"] != json!(true))
                    }) || current_state.questions.values().any(|question| {
                        question.native.as_ref().is_some_and(|native| {
                            native.binding.session_id == session
                                && native.binding.attempt_id == context.attempt_id
                        }) && question.closed_reason.is_none()
                    });
                if needs_permission_close {
                    self.conversation.decide(
                        &format!("{session}-{}-permissions-closed", context.attempt_id),
                        None,
                        &session,
                        |state| {
                            for approval in state.approvals.values_mut() {
                                if approval.payload["session"] == session {
                                    if approval.kind != "mcp_call" {
                                        approval.payload["invalidated"] = json!(true);
                                    } else if invalidate_mcp {
                                        crate::library::invalidate_mcp_approval(
                                            approval,
                                            "发起会话被停止或仍有未确认结束的轮次。",
                                            false,
                                        );
                                    }
                                }
                            }
                            for question in state.questions.values_mut() {
                                if question.native.as_ref().is_some_and(|native| {
                                    native.binding.session_id == session
                                        && native.binding.attempt_id == context.attempt_id
                                }) && question.closed_reason.is_none()
                                {
                                    question.closed_reason =
                                        Some("原生进程已关闭，不能继续回答此请求。".into());
                                }
                            }
                            Ok(())
                        },
                    )?;
                }
                self.persist_parked_session(session)?;
                let active = self.channels.get_mut(session).ok_or(E::NotFound)?;
                active.closed = true;
                active.failed = true;
                active.stopping_since = None;
                active.admission = None;
                active.release_closed();
                return Ok(Closure::Closed);
            }
            break;
        }
        self.abort_side_question_on_close(session)?;
        if since.elapsed() < budget {
            return Ok(Closure::Stopping);
        }
        self.settle_compaction_on_channel_close(
            session,
            "主控会话关闭超时，未能确认上下文压缩，已保留当前上下文。",
        )?;
        let active = self.channels.get_mut(session).ok_or(E::NotFound)?;
        active.stopping_since = None;
        active.failed = true;
        Err(E::InvalidTransition)
    }

    /// Advances every close in progress, and starts the ones that events
    /// requested, in this tick. A restart past its durable intent owns the
    /// close of its old process (`process_restarts`).
    fn advance_closes(&mut self) -> Result<(), E> {
        let closing = self
            .channels
            .iter()
            .filter(|(_, c)| {
                c.stopping()
                    || (c.closing || c.channel.needs_mode_restart()) && !c.closed && !c.failed
            })
            .map(|(id, c)| (id.clone(), c.context.attempt_id.clone()))
            .collect::<Vec<_>>();
        if closing.is_empty() {
            return Ok(());
        }
        let state = self.state()?;
        let ids = closing
            .into_iter()
            .filter(|(id, attempt)| !lifecycle::restart_owns_close(&state, id, attempt))
            .map(|(id, _)| id)
            .collect::<Vec<_>>();
        for id in ids {
            let _ = self.close_channel(&id)?;
        }
        Ok(())
    }

    /// Whether a coordinator process, of any session, is still confirming its
    /// closure. No other coordinator process starts until it is confirmed.
    fn coordinator_stopping(&self) -> bool {
        self.channels
            .values()
            .any(|c| c.role == MessageAuthor::Coordinator && c.stopping())
    }
    pub(crate) fn invalidate_turn_permissions(&mut self, turn: &str) -> Result<(), E> {
        self.conversation
            .decide(&format!("{turn}-permissions-ended"), None, &turn, |state| {
                for approval in state.approvals.values_mut() {
                    if approval.kind != "mcp_call" && approval.payload["turn"] == turn {
                        approval.payload["invalidated"] = json!(true);
                    }
                }
                for question in state.questions.values_mut() {
                    if question
                        .native
                        .as_ref()
                        .is_some_and(|native| native.binding.turn_id.as_deref() == Some(turn))
                        && question.closed_reason.is_none()
                    {
                        question.closed_reason =
                            Some("原生轮次已结束，不能继续回答此请求。".into());
                    }
                }
                Ok(())
            })?;
        Ok(())
    }
    /// Lab exit. No later tick advances a close, so every channel that is
    /// still stopping is asked again until it closes or its budget runs out.
    pub fn shutdown(&mut self) -> Result<(), E> {
        let mut error = self.pause_for_shutdown().err();
        let mut pending = self
            .channels
            .iter()
            .filter(|(_, channel)| !channel.closed)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        while !pending.is_empty() {
            let mut stopping = vec![];
            for id in pending {
                match self.close_channel(&id) {
                    Ok(Closure::Closed) => {}
                    Ok(Closure::Stopping) => stopping.push(id),
                    Err(problem) => {
                        error.get_or_insert(problem);
                    }
                }
            }
            pending = stopping;
            if !pending.is_empty() {
                std::thread::sleep(CLOSE_RETRY_INTERVAL);
            }
        }
        let startup_close_started = Instant::now();
        while !self.unconfirmed_startups.is_empty()
            && startup_close_started.elapsed() < self.close_budget
        {
            if let Err(problem) = self.advance_unconfirmed_startups() {
                error.get_or_insert(problem);
                break;
            }
            if !self.unconfirmed_startups.is_empty() {
                std::thread::sleep(CLOSE_RETRY_INTERVAL);
            }
        }
        if let Some(pending) = self.unconfirmed_startups.values().next() {
            error.get_or_insert(E::StartupClosureUnconfirmed(pending.closure_id));
        }
        // Closing can yield final Run facts and submissions. Keep their durable
        // feedback queued while paused; do not wake a coordinator to consume it.
        for result in [self.reconcile_facts(), self.collect_feedback()] {
            if let Err(problem) = result {
                error.get_or_insert(problem);
            }
        }
        error.map_or(Ok(()), Err)
    }

    /// Releases file-backed SQLite connections and any conversation lease after
    /// an evicted conversation has been shut down so its files can be deleted
    /// on Windows even if legacy router state still holds an Arc clone.
    pub fn detach_storage(&mut self) -> Result<(), E> {
        self.evicted = true;
        self._conversation_lease.take();
        let conversation = self.conversation.detach_storage();
        let application = self.application.detach_storage().map_err(app_error);
        conversation.and(application)
    }

    pub fn pause_for_shutdown(&mut self) -> Result<(), E> {
        self.shutdown_requested = true;
        if self.state()?.control != LabControl::Paused {
            self.conversation
                .decide(&fresh_id("service-pause-")?, None, &"shutdown", |state| {
                    state.control = LabControl::Paused;
                    // Only this exit's own pause; a pause the user set stays theirs.
                    state.paused_for_shutdown = true;
                    Ok(())
                })?;
        }
        Ok(())
    }

    /// Empty in-memory channels do not prove that a prior owned process ended.
    /// A Closed attempt remains confirmed even if its input result is unknown;
    /// input reconciliation and process closure are independent facts.
    pub fn shutdown_reconciliation_pending(&self) -> Result<bool, E> {
        for turn in self.conversation.active_turns()? {
            let session = self
                .application
                .session(&turn.session_id)
                .map_err(app_error)?;
            let attempt = session
                .attempts
                .iter()
                .find(|a| a.id == turn.attempt_id)
                .ok_or(E::CorruptStore)?;
            if !matches!(
                attempt.state,
                prismlab_application::SessionAttemptState::Closed
                    | prismlab_application::SessionAttemptState::Planned
            ) {
                return Ok(true);
            }
        }
        let mut after = None;
        loop {
            let page = self
                .application
                .session_page(after.as_deref(), 256)
                .map_err(app_error)?;
            after = page.next_after;
            if page.items.iter().any(|session| {
                !matches!(
                    session.current_attempt().state,
                    prismlab_application::SessionAttemptState::Closed
                        | prismlab_application::SessionAttemptState::Planned
                )
            }) {
                return Ok(true);
            }
            if after.is_none() {
                return Ok(false);
            }
        }
    }
    /// An executor's uncertain channel keeps its own recovery boundary.
    /// Only a coordinator channel failure pauses the entire conversation.
    fn record_channel_problem(&mut self, session: &str, key: &str, text: &str) -> Result<(), E> {
        let active = self.channels.get(session).ok_or(E::NotFound)?;
        if active.role != MessageAuthor::Executor {
            return self.record_problem(text);
        }
        let id = format!("{}-{key}", active.context.attempt_id);
        let worker = active.worker.clone();
        let turn = active.turn.clone();
        if let Some(turn) = turn {
            self.conversation
                .update_turn(&turn, TurnState::Reconcile, None)?;
        }
        self.status_message_once(session, &id, text)?;
        if let Some(worker) = worker {
            self.record_worker_fact(
                &worker,
                &id,
                FactKind::Observation {
                    category: "native_channel_unconfirmed".into(),
                    detail: text.into(),
                },
            )?;
        }
        Ok(())
    }

    pub fn record_problem(&mut self, text: &str) -> Result<(), E> {
        let state = self.state()?;
        if state.control == LabControl::Paused {
            return Ok(());
        }
        let id = fresh_id("problem-")?;
        self.conversation.decide(&id, None, &text, |state| {
            state.control = LabControl::Paused;
            Ok(())
        })?;
        self.conversation.append(ChatMessage {
            id,
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: None,
            task_id: None,
            run_id: None,
            kind: MessageKind::Status,
            text: text.into(),
            delivery: MessageDelivery::Failed,
            turn_id: None,
            recipient: None,
            source_outbox: None,
            target_run: None,
        })?;
        Ok(())
    }

    pub(crate) fn ack_frame(&mut self, session: &str, turn: &str) -> Result<(), E> {
        let active = self.channels.get(session).ok_or(E::NotFound)?;
        let claims = active
            .pending
            .get(turn)
            .ok_or(E::NotFound)?
            .tickets
            .iter()
            .map(|t| (t.claim().clone(), t.message().kind))
            .collect::<Vec<_>>();
        let credential = format!("session-{}", active.context.attempt_id);
        let worker = active.worker.clone();
        for (claim, kind) in claims {
            if kind == prismlab_application::MessageKind::Feedback {
                self.application
                    .acknowledge_feedback(&credential, &claim, turn)
                    .map_err(app_error)?;
            } else if let Some(worker) = &worker {
                self.application
                    .acknowledge_native(&format!("runtime-{}", worker.run_id), &claim)
                    .map_err(app_error)?;
            }
        }
        self.prune_frame(session, turn)
    }
    fn prune_frame(&mut self, session: &str, turn: &str) -> Result<(), E> {
        let active = self.channels.get_mut(session).ok_or(E::NotFound)?;
        if active.confirmed
            && active
                .pending
                .get(turn)
                .is_some_and(|frame| frame.written && frame.accepted)
        {
            active.pending.remove(turn);
        }
        Ok(())
    }
}

/// Bytes of a Lab or native permission request (and of any one of its displayed
/// strings) shown in full without switching to a truncated/redacted high-risk
/// preview.
pub(crate) const LAB_APPROVAL_DISPLAY_LIMIT: usize = 16 * 1024;

pub(crate) enum PermissionBlockReason {
    Oversized(usize),
    Sensitive,
    ControlChar,
    UnknownFields(Vec<String>),
    InvalidShape(String),
    UnsupportedTool,
    InvalidAdditionalPermissions,
    InvalidProposal,
    MissingAcceptDecision,
}

pub(crate) fn has_disallowed_control_char(text: &str) -> bool {
    text.chars()
        .any(|ch| ch.is_control() && ch != '\n' && ch != '\r' && ch != '\t')
}

pub(crate) fn is_sensitive_permission_text(text: &str) -> bool {
    if crate::activity::sensitive(text) {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    [
        "?key=",
        "&key=",
        "?access_key=",
        "&access_key=",
        "?auth=",
        "&auth=",
        "?sig=",
        "&sig=",
        "?signature=",
        "&signature=",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn has_userinfo_pattern(text: &str) -> bool {
    text.split_whitespace().any(|token| {
        let token = token.trim_matches(|ch: char| {
            matches!(
                ch,
                '\'' | '"' | '`' | '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';'
            )
        });
        let rest = token.split_once("://").map_or(token, |(_, r)| r);
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        authority.split_once('@').is_some_and(|(userinfo, host)| {
            !host.is_empty()
                && userinfo
                    .split_once(':')
                    .is_some_and(|(user, pass)| !user.is_empty() && !pass.is_empty())
        })
    })
}

fn is_sensitive_url_or_host(text: &str) -> bool {
    let authority = text
        .split_once("://")
        .map_or(text, |(_, rest)| rest)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    authority.contains('@')
        || text
            .split_once('?')
            .is_some_and(|(_, query)| query.contains('='))
}

pub(crate) fn value_has_sensitive_permission_text(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(text) => {
            is_sensitive_permission_text(text) || has_userinfo_pattern(text)
        }
        serde_json::Value::Array(values) => values.iter().any(value_has_sensitive_permission_text),
        serde_json::Value::Object(fields) => fields.iter().any(|(k, v)| {
            let key_lower = k.to_ascii_lowercase();
            let url_or_host_sensitive = matches!(key_lower.as_str(), "url" | "uri" | "host")
                && v.as_str().is_some_and(|s| {
                    is_sensitive_url_or_host(s)
                        || (key_lower == "host"
                            && (s.contains('@') || s.contains('?') || s.contains('=')))
                });
            url_or_host_sensitive || value_has_sensitive_permission_text(v)
        }),
        _ => false,
    }
}

pub(crate) fn value_has_disallowed_control_char(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(text) => has_disallowed_control_char(text),
        serde_json::Value::Array(values) => values.iter().any(value_has_disallowed_control_char),
        serde_json::Value::Object(fields) => fields
            .iter()
            .any(|(k, v)| has_disallowed_control_char(k) || value_has_disallowed_control_char(v)),
        _ => false,
    }
}

fn escape_disallowed_control_chars(text: &str) -> String {
    if !has_disallowed_control_char(text) {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_control() && ch != '\n' && ch != '\r' && ch != '\t' {
            use std::fmt::Write as _;
            let _ = write!(out, "\\u{{{:04x}}}", ch as u32);
        } else {
            out.push(ch);
        }
    }
    out
}

fn sanitize_permission_string(
    text: &str,
    url_or_host_field: bool,
    is_host_field: bool,
    max_bytes: usize,
    truncated: &mut bool,
) -> String {
    const REDACTED: &str = "[疑似敏感内容已脱敏]";
    if url_or_host_field
        && (is_sensitive_permission_text(text)
            || is_sensitive_url_or_host(text)
            || has_userinfo_pattern(text)
            || (is_host_field && (text.contains('@') || text.contains('?') || text.contains('='))))
    {
        return REDACTED.to_owned();
    }
    let mut secret_block = false;
    let mut lines = Vec::new();
    for line in text.split('\n') {
        let lower = line.to_ascii_lowercase();
        if secret_block {
            if lower.contains("-----end") {
                secret_block = false;
            }
            lines.push(REDACTED.to_owned());
            continue;
        }
        if lower.contains("-----begin") {
            secret_block = !lower.contains("-----end");
            lines.push(REDACTED.to_owned());
            continue;
        }
        if is_sensitive_permission_text(line) || has_userinfo_pattern(line) {
            lines.push(REDACTED.to_owned());
        } else {
            lines.push(escape_disallowed_control_chars(line));
        }
    }
    let mut out = lines.join("\n");
    if is_sensitive_permission_text(&out) || has_userinfo_pattern(&out) {
        return REDACTED.to_owned();
    }
    if out.len() > max_bytes {
        let cut = crate::activity::boundary(&out, max_bytes);
        out.truncate(cut);
        *truncated = true;
    }
    out
}

fn is_sensitive_permission_key(key: &str, value: &serde_json::Value) -> bool {
    let lower = key.to_ascii_lowercase();
    let opaque_environment_id = lower == "environmentid"
        && value.as_str().is_some_and(|id| {
            id.len() <= 128 && !id.chars().any(char::is_control) && !crate::activity::sensitive(id)
        });
    (!opaque_environment_id
        && [
            "token",
            "secret",
            concat!("pass", "word"),
            "credential",
            "authorization",
            "environment",
            "env",
            "api_key",
            "api-key",
            "apikey",
        ]
        .iter()
        .any(|name| lower.contains(name)))
        || crate::activity::sensitive(lower.as_str())
}

fn sanitize_permission_value(
    value: &serde_json::Value,
    url_or_host_field: bool,
    is_host_field: bool,
    depth: usize,
    max_str_bytes: usize,
    truncated: &mut bool,
) -> serde_json::Value {
    const REDACTED_FIELD: &str = "[疑似敏感字段已脱敏]";
    const MAX_DEPTH: usize = 8;
    const MAX_ITEMS: usize = 64;
    if depth > MAX_DEPTH {
        *truncated = true;
        return serde_json::Value::String("[嵌套过深已省略]".into());
    }
    match value {
        serde_json::Value::String(text) => serde_json::Value::String(sanitize_permission_string(
            text,
            url_or_host_field,
            is_host_field,
            max_str_bytes,
            truncated,
        )),
        serde_json::Value::Array(values) => {
            let mut out = Vec::with_capacity(values.len().min(MAX_ITEMS + 1));
            for item in values.iter().take(MAX_ITEMS) {
                out.push(sanitize_permission_value(
                    item,
                    false,
                    false,
                    depth + 1,
                    max_str_bytes,
                    truncated,
                ));
            }
            if values.len() > MAX_ITEMS {
                *truncated = true;
                out.push(serde_json::Value::String(format!(
                    "…（其余 {} 项已省略）",
                    values.len() - MAX_ITEMS
                )));
            }
            serde_json::Value::Array(out)
        }
        serde_json::Value::Object(fields) => {
            let mut out = serde_json::Map::new();
            for (key, val) in fields.iter().take(MAX_ITEMS) {
                let mut clean_key = if key.is_empty()
                    || key.len() > 64
                    || key.chars().any(char::is_control)
                    || is_sensitive_permission_text(key)
                {
                    "[疑似敏感字段]".to_owned()
                } else {
                    key.clone()
                };
                if out.contains_key(&clean_key) {
                    let mut suffix = 2usize;
                    while out.contains_key(&format!("{clean_key}#{suffix}")) {
                        suffix += 1;
                    }
                    clean_key = format!("{clean_key}#{suffix}");
                }
                if is_sensitive_permission_key(key, val) {
                    out.insert(clean_key, serde_json::Value::String(REDACTED_FIELD.into()));
                } else {
                    let key_lower = key.to_ascii_lowercase();
                    let is_host = key_lower == "host";
                    let is_url_or_host = is_host || matches!(key_lower.as_str(), "url" | "uri");
                    out.insert(
                        clean_key,
                        sanitize_permission_value(
                            val,
                            is_url_or_host,
                            is_host,
                            depth + 1,
                            max_str_bytes,
                            truncated,
                        ),
                    );
                }
            }
            if fields.len() > MAX_ITEMS {
                *truncated = true;
                out.insert(
                    "…".into(),
                    serde_json::Value::String(format!(
                        "其余 {} 个字段已省略",
                        fields.len() - MAX_ITEMS
                    )),
                );
            }
            serde_json::Value::Object(out)
        }
        other => other.clone(),
    }
}

/// Renders a secret-free, control-char-escaped, byte-bounded preview of any
/// permission payload so the user can still inspect and decide on high-risk
/// requests without raw credentials ever entering persisted Lab state.
pub(crate) fn render_redacted_permission_preview(
    payload: &serde_json::Value,
    max_bytes: usize,
) -> String {
    let raw_bytes = payload.to_string().len();
    let mut truncated = false;
    let effective = if let Some(tool_call) = payload
        .get("toolCall")
        .and_then(serde_json::Value::as_object)
        .filter(|_| {
            payload
                .get("options")
                .is_some_and(serde_json::Value::is_array)
        }) {
        let mut compact = serde_json::Map::new();
        for key in ["title", "kind", "rawInput"] {
            if let Some(val) = tool_call.get(key).filter(|v| !v.is_null()) {
                compact.insert(key.into(), val.clone());
            }
        }
        for (key, val) in tool_call {
            if !matches!(
                key.as_str(),
                "title" | "kind" | "rawInput" | "toolCallId" | "status"
            ) && !val.is_null()
            {
                compact.insert(key.clone(), val.clone());
            }
        }
        if let Some(outer) = payload.as_object() {
            for (key, val) in outer {
                if !matches!(key.as_str(), "toolCall" | "options") && !val.is_null() {
                    compact.insert(key.clone(), val.clone());
                }
            }
        }
        serde_json::Value::Object(compact)
    } else {
        payload.clone()
    };
    let sanitized = sanitize_permission_value(
        &effective,
        false,
        false,
        0,
        max_bytes.max(128),
        &mut truncated,
    );
    let pretty = serde_json::to_string_pretty(&sanitized).unwrap_or_else(|_| "{}".into());
    let mut preview = if pretty.len() > max_bytes {
        truncated = true;
        let cut = crate::activity::boundary(&pretty, max_bytes);
        pretty[..cut].to_owned()
    } else {
        pretty
    };
    if truncated {
        preview.push_str(&format!("\n…（预览已截断，原始参数共 {raw_bytes} 字节）"));
    }
    preview
}

pub(crate) fn detect_command_risk_warnings(command: &str) -> Vec<String> {
    let mut normalized = String::with_capacity(command.len());
    let mut prev_space = false;
    for ch in command.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                normalized.push(' ');
                prev_space = true;
            }
        } else {
            for lower in ch.to_lowercase() {
                normalized.push(lower);
            }
            prev_space = false;
        }
    }
    let norm = normalized.trim();
    if norm.is_empty() {
        return Vec::new();
    }

    let is_cmd_start = |byte_idx: usize| -> bool {
        if byte_idx == 0 {
            return true;
        }
        norm[..byte_idx]
            .chars()
            .next_back()
            .is_some_and(|ch| matches!(ch, ' ' | ';' | '&' | '|' | '(' | '{' | '\'' | '"' | '`'))
    };
    let is_token_end = |byte_idx: usize| -> bool {
        if byte_idx >= norm.len() {
            return true;
        }
        norm[byte_idx..]
            .chars()
            .next()
            .is_some_and(|ch| matches!(ch, ' ' | ';' | '&' | '|' | ')' | '}' | '\'' | '"' | '`'))
    };
    let has_phrase = |phrase: &str, require_end: bool| -> bool {
        let mut start = 0;
        while let Some(pos) = norm[start..].find(phrase) {
            let idx = start + pos;
            let end = idx + phrase.len();
            if is_cmd_start(idx) && (!require_end || is_token_end(end)) {
                return true;
            }
            start = idx + 1;
            while start < norm.len() && !norm.is_char_boundary(start) {
                start += 1;
            }
        }
        false
    };
    let has_pipe_shell = |shell: &str| -> bool {
        let mut start = 0;
        while let Some(pos) = norm[start..].find('|') {
            let pipe_idx = start + pos;
            let after_pipe = norm[pipe_idx + 1..].trim_start_matches(' ');
            if let Some(rest) = after_pipe.strip_prefix(shell) {
                let rest = rest.strip_prefix(".exe").unwrap_or(rest);
                if rest.is_empty()
                    || rest.chars().next().is_some_and(|ch| {
                        matches!(ch, ' ' | ';' | '&' | '|' | ')' | '}' | '\'' | '"' | '`')
                    })
                {
                    return true;
                }
            }
            start = pipe_idx + 1;
        }
        false
    };

    let mut warnings = Vec::new();

    let destructive_delete = has_phrase("rm -rf", false)
        || has_phrase("rm -fr", false)
        || has_phrase("rm -r -f", true)
        || has_phrase("rm -f -r", true)
        || (has_phrase("remove-item", true)
            && (has_phrase("-recurse", true) || has_phrase("-force", true)))
        || has_phrase("del /f", true)
        || has_phrase("del /s", true)
        || (has_phrase("del", true) && (has_phrase("/f", true) || has_phrase("/s", true)))
        || has_phrase("rmdir /s", true)
        || has_phrase("rd /s", true);
    if destructive_delete {
        warnings.push(
            "命令包含递归或强制删除操作：批准后可能不可逆地删除文件或目录，请核对目标路径。".into(),
        );
    }

    let destructive_git = has_phrase("git push --force", true)
        || has_phrase("git push -f", true)
        || has_phrase("git reset --hard", true)
        || has_phrase("git clean -fd", false)
        || has_phrase("git clean -fx", false)
        || has_phrase("git clean -df", false)
        || has_phrase("git clean -xf", false)
        || has_phrase("git clean -f -d", true)
        || has_phrase("git clean -f -x", true);
    if destructive_git {
        warnings.push(
            "命令包含强制重写或清理 Git 历史/工作区的操作：批准后可能导致未备份的改动或提交丢失。"
                .into(),
        );
    }

    let dynamic_exec = ["sh", "bash", "zsh", "pwsh", "powershell"]
        .iter()
        .any(|shell| has_pipe_shell(shell))
        || has_phrase("invoke-expression", true)
        || has_phrase("iex ", false);
    if dynamic_exec {
        warnings.push("命令包含管道或动态执行脚本：批准后可能运行不受控的外部代码。".into());
    }

    let system_privilege = has_phrase("sudo ", false)
        || has_phrase("runas ", false)
        || has_phrase("reg delete", true)
        || has_phrase("chmod 777", true)
        || has_phrase("chown -r", true)
        || has_phrase("mkfs.", false)
        || has_phrase("format ", false)
        || has_phrase("diskpart", true)
        || has_phrase("shutdown ", false);
    if system_privilege {
        warnings.push(
            "命令包含系统级或提权修改操作：批准后可能影响工作区之外的系统配置或权限。".into(),
        );
    }

    warnings
}

fn extract_command_text_for_risk(payload: &serde_json::Value) -> Option<String> {
    let target = payload
        .get("toolCall")
        .and_then(|tc| tc.get("rawInput"))
        .filter(|_| {
            payload
                .get("options")
                .is_some_and(serde_json::Value::is_array)
        })
        .unwrap_or(payload);
    let command = target.get("command")?;
    if let Some(text) = command.as_str() {
        return Some(text.to_owned());
    }
    if let Some(parts) = command.as_array() {
        let joined = parts
            .iter()
            .filter_map(serde_json::Value::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        if !joined.is_empty() {
            return Some(joined);
        }
    }
    None
}

fn additional_permissions_expand_scope(value: &serde_json::Value) -> bool {
    let Some(top) = value.as_object() else {
        return false;
    };
    let network_enabled = top
        .get("network")
        .and_then(|n| n.get("enabled"))
        .and_then(serde_json::Value::as_bool)
        == Some(true);
    let fs_write = top.get("fileSystem").is_some_and(|fs| {
        let write_paths = fs
            .get("write")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|paths| !paths.is_empty());
        let write_entries = fs
            .get("entries")
            .and_then(serde_json::Value::as_array)
            .is_some_and(|entries| {
                entries.iter().any(|entry| {
                    entry.get("access").and_then(serde_json::Value::as_str) == Some("write")
                })
            });
        write_paths || write_entries
    });
    network_enabled || fs_write
}

fn sanitize_unknown_field_names(fields: &[String]) -> String {
    const MAX_SHOWN: usize = 6;
    let shown = fields
        .iter()
        .take(MAX_SHOWN)
        .map(|name| {
            if name.is_empty()
                || name.len() > 64
                || name.chars().any(char::is_control)
                || is_sensitive_permission_text(name)
            {
                "<不可安全展示的字段名>".to_owned()
            } else {
                name.clone()
            }
        })
        .collect::<Vec<_>>();
    if fields.len() > MAX_SHOWN {
        format!("{} 等 {} 项", shown.join("、"), fields.len())
    } else {
        shown.join("、")
    }
}

pub(crate) fn format_permission_display(
    kind: &str,
    payload: &serde_json::Value,
    reason: PermissionBlockReason,
) -> PermissionDisplay {
    if matches!(reason, PermissionBlockReason::MissingAcceptDecision) {
        return PermissionDisplay {
            summary: format!(
                "{kind}：原生请求未提供单次允许选项（availableDecisions 缺少 accept），无法单次放行，仅支持拒绝。"
            ),
            allow_available: false,
            high_risk: false,
            risk_warnings: Vec::new(),
            known_lab_invalid_args: false,
        };
    }
    let (headline, warning) = match reason {
        PermissionBlockReason::Oversized(bytes) => (
            format!(
                "高危 / 需核对：请求内容共 {bytes} 字节，超过 16 KiB 展示上限，仅展示截断后的脱敏预览。"
            ),
            format!(
                "请求内容共 {bytes} 字节，超过 16 KiB 展示上限（仅展示截断预览）。可能危害：未展示的后半段可能包含额外命令、文件写入或外发操作，请确认来源可信后再批准。"
            ),
        ),
        PermissionBlockReason::Sensitive => (
            "高危 / 需核对：检测到疑似凭据或敏感信息，已脱敏隐藏；批准后仍将按原始参数执行。"
                .to_owned(),
            "检测到疑似凭据或敏感信息（如密钥、令牌、环境变量或含认证信息的链接），已脱敏隐藏以防界面和日志泄露。可能危害：批准后 Agent 仍将使用原始参数执行，可能读取、写入或向外发送真实密钥/凭据。"
                .to_owned(),
        ),
        PermissionBlockReason::ControlChar => (
            "高危 / 需核对：参数包含不可见控制字符，已在预览中转义标出。".to_owned(),
            "参数包含不可见控制字符（预览中已转义标出）。可能危害：不可见字符可能改变终端命令或路径解析行为，造成非预期执行。"
                .to_owned(),
        ),
        PermissionBlockReason::UnknownFields(fields) => {
            let sanitized = sanitize_unknown_field_names(&fields);
            (
                format!("高危 / 需核对：包含未识别的权限字段（{sanitized}），请核对脱敏预览后再决定。"),
                format!(
                    "包含未识别的权限字段（{sanitized}），已脱敏展示其参数预览。可能危害：这些字段可能携带额外目录、网络或持久权限设置，请仔细核对后再批准。"
                ),
            )
        }
        PermissionBlockReason::InvalidShape(detail) => (
            format!(
                "高危 / 需核对：请求参数格式与常规结构不完全一致（{detail}），已展示脱敏预览。"
            ),
            format!(
                "请求参数格式与常规结构不完全一致（{detail}），以下为脱敏后的原始参数预览。可能危害：异常参数可能导致非预期行为，请核对后再决定。"
            ),
        ),
        PermissionBlockReason::UnsupportedTool => (
            "高危 / 需核对：该原生工具或外部 MCP 未配置专用摘要格式，已展示脱敏参数预览。"
                .to_owned(),
            "该原生工具或外部 MCP 未配置专用摘要格式，以下为脱敏后的原始参数预览。可能危害：批准后将直接执行该外部工具或 MCP 操作，可能修改本地文件、运行程序或访问外部网络。"
                .to_owned(),
        ),
        PermissionBlockReason::InvalidAdditionalPermissions => (
            "高危 / 需核对：附加权限（additionalPermissions）包含未识别格式，已展示脱敏预览。"
                .to_owned(),
            "附加权限（additionalPermissions）包含未识别格式，已脱敏展示。可能危害：批准后可能放大本次命令的本地文件或网络访问范围。"
                .to_owned(),
        ),
        PermissionBlockReason::InvalidProposal => (
            "高危 / 需核对：权限建议或联网上下文包含未识别格式，已展示脱敏预览。".to_owned(),
            "权限建议或联网上下文包含未识别格式，已脱敏展示。可能危害：批准后可能触发额外的联网访问或权限变更，请核对后再决定。"
                .to_owned(),
        ),
        PermissionBlockReason::MissingAcceptDecision => unreachable!(),
    };
    let mut risk_warnings = vec![warning];
    if let Some(cmd) = extract_command_text_for_risk(payload) {
        for cmd_warning in detect_command_risk_warnings(&cmd) {
            if !risk_warnings.contains(&cmd_warning) {
                risk_warnings.push(cmd_warning);
            }
        }
    }
    let header = format!("{kind}\n{headline}\n参数预览（已脱敏）：\n");
    let preview_budget = LAB_APPROVAL_DISPLAY_LIMIT
        .saturating_sub(header.len() + 128)
        .min(12 * 1024);
    let preview = render_redacted_permission_preview(payload, preview_budget);
    let mut summary = format!("{header}{preview}");
    if summary.len() > LAB_APPROVAL_DISPLAY_LIMIT {
        let cut = crate::activity::boundary(&summary, LAB_APPROVAL_DISPLAY_LIMIT);
        summary.truncate(cut);
    }
    PermissionDisplay {
        summary,
        allow_available: true,
        high_risk: true,
        risk_warnings,
        known_lab_invalid_args: false,
    }
}

pub(crate) fn permission_sensitive_keys(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(fields) => fields.iter().any(|(key, value)| {
            is_sensitive_permission_key(key, value) || permission_sensitive_keys(value)
        }),
        serde_json::Value::Array(values) => values.iter().any(permission_sensitive_keys),
        _ => false,
    }
}

fn check_native_permission_text(
    value: &str,
    allow_empty: bool,
) -> Result<(), PermissionBlockReason> {
    if !allow_empty && value.is_empty() {
        return Err(PermissionBlockReason::InvalidShape(
            "必填文本不能为空".into(),
        ));
    }
    if value.len() > LAB_APPROVAL_DISPLAY_LIMIT {
        return Err(PermissionBlockReason::Oversized(value.len()));
    }
    if is_sensitive_permission_text(value) || has_userinfo_pattern(value) {
        return Err(PermissionBlockReason::Sensitive);
    }
    if has_disallowed_control_char(value) {
        return Err(PermissionBlockReason::ControlChar);
    }
    Ok(())
}

fn check_native_host(host: &str) -> Result<(), PermissionBlockReason> {
    if host.is_empty() || host.len() > 512 {
        return Err(PermissionBlockReason::InvalidProposal);
    }
    if is_sensitive_permission_text(host)
        || host.contains('@')
        || host.contains('?')
        || host.contains('=')
    {
        return Err(PermissionBlockReason::Sensitive);
    }
    if host.chars().any(char::is_control) {
        return Err(PermissionBlockReason::ControlChar);
    }
    if host
        .chars()
        .any(|ch| ch.is_whitespace() || ch == '/' || ch == '\\')
    {
        return Err(PermissionBlockReason::InvalidProposal);
    }
    Ok(())
}

fn check_lab_approval_payload(payload: &serde_json::Value) -> Result<(), PermissionBlockReason> {
    fn check_values(value: &serde_json::Value) -> Result<(), PermissionBlockReason> {
        match value {
            // Lab arguments are typed task text, not shell syntax. Ordinary
            // equations, questions and mentions must remain representable.
            serde_json::Value::String(text) => {
                if text.len() > LAB_APPROVAL_DISPLAY_LIMIT {
                    return Err(PermissionBlockReason::Oversized(text.len()));
                }
                if is_sensitive_permission_text(text) || has_userinfo_pattern(text) {
                    return Err(PermissionBlockReason::Sensitive);
                }
                if has_disallowed_control_char(text) {
                    return Err(PermissionBlockReason::ControlChar);
                }
                Ok(())
            }
            serde_json::Value::Array(values) => {
                for value in values {
                    check_values(value)?;
                }
                Ok(())
            }
            serde_json::Value::Object(fields) => {
                for value in fields.values() {
                    check_values(value)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
    if permission_sensitive_keys(payload) {
        return Err(PermissionBlockReason::Sensitive);
    }
    let bytes = payload.to_string().len();
    if bytes > LAB_APPROVAL_DISPLAY_LIMIT {
        return Err(PermissionBlockReason::Oversized(bytes));
    }
    check_values(payload)
}

/// Checks whether a Lab or on-demand MCP approval payload fits within the
/// full, secret-free display bounds without requiring high-risk redaction.
pub(crate) fn lab_approval_payload_safe(payload: &serde_json::Value) -> bool {
    check_lab_approval_payload(payload).is_ok()
}

/// Codex `additionalPermissions` grants apply to one command. Display every
/// granted path/network flag; unknown shapes downgrade to a redacted high-risk
/// preview.
fn codex_additional_permission_lines(
    value: &serde_json::Value,
) -> Result<Vec<String>, PermissionBlockReason> {
    fn check_object_fields<'a>(
        value: &'a serde_json::Value,
        allowed: &[&str],
    ) -> Result<&'a serde_json::Map<String, serde_json::Value>, PermissionBlockReason> {
        let Some(fields) = value.as_object() else {
            return Err(PermissionBlockReason::InvalidAdditionalPermissions);
        };
        let unknown = fields
            .keys()
            .filter(|key| !allowed.contains(&key.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        if !unknown.is_empty() {
            return Err(PermissionBlockReason::UnknownFields(unknown));
        }
        Ok(fields)
    }
    fn paths(value: Option<&serde_json::Value>) -> Result<Vec<String>, PermissionBlockReason> {
        match value {
            None | Some(serde_json::Value::Null) => Ok(Vec::new()),
            Some(serde_json::Value::Array(values)) => {
                let mut out = Vec::with_capacity(values.len());
                for value in values {
                    let Some(path) = value.as_str() else {
                        return Err(PermissionBlockReason::InvalidAdditionalPermissions);
                    };
                    check_native_permission_text(path, false)?;
                    out.push(path.to_owned());
                }
                Ok(out)
            }
            _ => Err(PermissionBlockReason::InvalidAdditionalPermissions),
        }
    }

    let top = check_object_fields(value, &["network", "fileSystem"])?;
    let mut lines = Vec::new();
    match top.get("network") {
        None | Some(serde_json::Value::Null) => {}
        Some(network) => {
            let network = check_object_fields(network, &["enabled"])?;
            match network.get("enabled") {
                None | Some(serde_json::Value::Null) => lines.push("联网：未额外开放".into()),
                Some(serde_json::Value::Bool(true)) => lines.push("联网：仅为本次命令申请".into()),
                Some(serde_json::Value::Bool(false)) => lines.push("联网：本次命令不开放".into()),
                _ => return Err(PermissionBlockReason::InvalidAdditionalPermissions),
            }
        }
    }
    match top.get("fileSystem") {
        None | Some(serde_json::Value::Null) => {}
        Some(file_system) => {
            let file_system = check_object_fields(
                file_system,
                &["read", "write", "entries", "globScanMaxDepth"],
            )?;
            let read = paths(file_system.get("read"))?;
            let write = paths(file_system.get("write"))?;
            match file_system.get("entries").filter(|value| !value.is_null()) {
                Some(serde_json::Value::Array(entries)) => {
                    for entry in entries {
                        let Some(fields) = entry.as_object() else {
                            return Err(PermissionBlockReason::InvalidAdditionalPermissions);
                        };
                        if fields.len() != 2
                            || !fields.contains_key("path")
                            || !fields.contains_key("access")
                        {
                            return Err(PermissionBlockReason::InvalidAdditionalPermissions);
                        }
                        let access = match fields.get("access").and_then(serde_json::Value::as_str)
                        {
                            Some("read") => "读取",
                            Some("write") => "写入",
                            Some("deny") => "禁止",
                            _ => return Err(PermissionBlockReason::InvalidAdditionalPermissions),
                        };
                        let Some(path) = fields.get("path").and_then(serde_json::Value::as_object)
                        else {
                            return Err(PermissionBlockReason::InvalidAdditionalPermissions);
                        };
                        let rendered = match path.get("type").and_then(serde_json::Value::as_str) {
                            Some("path") if path.len() == 2 => {
                                let Some(value) =
                                    path.get("path").and_then(serde_json::Value::as_str)
                                else {
                                    return Err(
                                        PermissionBlockReason::InvalidAdditionalPermissions,
                                    );
                                };
                                check_native_permission_text(value, false)?;
                                value.to_owned()
                            }
                            Some("glob_pattern") if path.len() == 2 => {
                                let Some(value) =
                                    path.get("pattern").and_then(serde_json::Value::as_str)
                                else {
                                    return Err(
                                        PermissionBlockReason::InvalidAdditionalPermissions,
                                    );
                                };
                                check_native_permission_text(value, false)?;
                                format!("匹配 {value}")
                            }
                            Some("special") if path.len() == 2 => {
                                let Some(fields) =
                                    path.get("value").and_then(serde_json::Value::as_object)
                                else {
                                    return Err(
                                        PermissionBlockReason::InvalidAdditionalPermissions,
                                    );
                                };
                                let Some(kind) =
                                    fields.get("kind").and_then(serde_json::Value::as_str)
                                else {
                                    return Err(
                                        PermissionBlockReason::InvalidAdditionalPermissions,
                                    );
                                };
                                match kind {
                                    "root" if fields.len() == 1 => "系统根".to_owned(),
                                    "minimal" if fields.len() == 1 => "最小权限目录".to_owned(),
                                    "tmpdir" if fields.len() == 1 => "临时目录".to_owned(),
                                    "slash_tmp" if fields.len() == 1 => "/tmp".to_owned(),
                                    "project_roots"
                                        if fields.len() == 1
                                            || (fields.len() == 2
                                                && fields.contains_key("subpath")) =>
                                    {
                                        match fields.get("subpath") {
                                            None | Some(serde_json::Value::Null) => {
                                                "项目根目录".to_owned()
                                            }
                                            Some(serde_json::Value::String(subpath)) => {
                                                check_native_permission_text(subpath, false)?;
                                                format!("项目根目录/{subpath}")
                                            }
                                            _ => {
                                                return Err(
                                                    PermissionBlockReason::InvalidAdditionalPermissions,
                                                );
                                            }
                                        }
                                    }
                                    _ => {
                                        return Err(
                                            PermissionBlockReason::InvalidAdditionalPermissions,
                                        );
                                    }
                                }
                            }
                            _ => return Err(PermissionBlockReason::InvalidAdditionalPermissions),
                        };
                        lines.push(format!("文件{access}：{rendered}"));
                    }
                }
                None | Some(serde_json::Value::Null) => {
                    lines.extend(read.into_iter().map(|path| format!("文件读取：{path}")));
                    lines.extend(write.into_iter().map(|path| format!("文件写入：{path}")));
                }
                _ => return Err(PermissionBlockReason::InvalidAdditionalPermissions),
            }
            if let Some(depth) = file_system
                .get("globScanMaxDepth")
                .filter(|value| !value.is_null())
            {
                let Some(depth) = depth.as_u64().filter(|depth| *depth > 0) else {
                    return Err(PermissionBlockReason::InvalidAdditionalPermissions);
                };
                lines.push(format!("通配符扫描最大深度：{depth}"));
            }
        }
    }
    if lines.is_empty() {
        lines.push("额外权限：未声明".into());
    }
    Ok(lines)
}

fn codex_non_persistent_proposal_lines(
    payload: &serde_json::Value,
) -> Result<Vec<String>, PermissionBlockReason> {
    let mut lines = Vec::new();
    if let Some(proposal) = payload
        .get("proposedExecpolicyAmendment")
        .filter(|value| !value.is_null())
    {
        let commands = match proposal {
            serde_json::Value::Array(commands) => commands,
            serde_json::Value::Object(fields) if fields.len() == 1 => {
                let Some(commands) = fields.get("command").and_then(serde_json::Value::as_array)
                else {
                    return Err(PermissionBlockReason::InvalidProposal);
                };
                commands
            }
            _ => return Err(PermissionBlockReason::InvalidProposal),
        };
        if commands.is_empty() || commands.len() > 64 {
            return Err(PermissionBlockReason::InvalidProposal);
        }
        let mut rendered = Vec::with_capacity(commands.len());
        for value in commands {
            let Some(value) = value.as_str() else {
                return Err(PermissionBlockReason::InvalidProposal);
            };
            check_native_permission_text(value, false)?;
            rendered.push(value.to_owned());
        }
        lines.push(format!(
            "持久命令规则建议（本次不会写入）：{}",
            rendered.join(" ")
        ));
    }
    if let Some(proposals) = payload
        .get("proposedNetworkPolicyAmendments")
        .filter(|value| !value.is_null())
    {
        let Some(proposals) = proposals.as_array() else {
            return Err(PermissionBlockReason::InvalidProposal);
        };
        if proposals.len() > 64 {
            return Err(PermissionBlockReason::InvalidProposal);
        }
        for proposal in proposals {
            let Some(fields) = proposal.as_object() else {
                return Err(PermissionBlockReason::InvalidProposal);
            };
            if fields.len() != 2 || !fields.contains_key("host") || !fields.contains_key("action") {
                return Err(PermissionBlockReason::InvalidProposal);
            }
            let Some(host) = fields.get("host").and_then(serde_json::Value::as_str) else {
                return Err(PermissionBlockReason::InvalidProposal);
            };
            check_native_host(host)?;
            let action = match fields.get("action").and_then(serde_json::Value::as_str) {
                Some("allow") => "允许",
                Some("deny") => "拒绝",
                _ => return Err(PermissionBlockReason::InvalidProposal),
            };
            lines.push(format!("持久联网规则建议（本次不会写入）：{action} {host}"));
        }
    }
    if let Some(context) = payload
        .get("networkApprovalContext")
        .filter(|value| !value.is_null())
    {
        let Some(fields) = context.as_object() else {
            return Err(PermissionBlockReason::InvalidProposal);
        };
        if fields.len() != 2 || !fields.contains_key("host") || !fields.contains_key("protocol") {
            return Err(PermissionBlockReason::InvalidProposal);
        }
        let Some(host) = fields.get("host").and_then(serde_json::Value::as_str) else {
            return Err(PermissionBlockReason::InvalidProposal);
        };
        check_native_host(host)?;
        let protocol = match fields.get("protocol").and_then(serde_json::Value::as_str) {
            Some("http") => "HTTP",
            Some("https") => "HTTPS",
            Some("socks5Tcp" | "socks5_tcp") => "SOCKS5 TCP",
            Some("socks5Udp" | "socks5_udp") => "SOCKS5 UDP",
            _ => return Err(PermissionBlockReason::InvalidProposal),
        };
        lines.push(format!("联网请求：{protocol} 到 {host}"));
    }
    Ok(lines)
}

pub(crate) struct PermissionDisplay {
    pub(crate) summary: String,
    pub(crate) allow_available: bool,
    pub(crate) high_risk: bool,
    pub(crate) risk_warnings: Vec<String>,
    pub(crate) known_lab_invalid_args: bool,
}

fn is_auto_allowed_lab_bridge_tool(kind: &str) -> bool {
    let Some(bare) = kind.strip_prefix("mcp__prismlab__") else {
        return false;
    };
    !matches!(bare, "lab_mcp_tools" | "lab_mcp_call") && !bare.starts_with("lab_browser_")
}

fn missing_accept_decision(payload: &serde_json::Value) -> bool {
    payload
        .get("availableDecisions")
        .is_some_and(|decisions| match decisions {
            serde_json::Value::Null => false,
            serde_json::Value::Array(decisions) => !decisions
                .iter()
                .any(|decision| decision.as_str() == Some("accept")),
            _ => true,
        })
}

fn permission_summary_classified(kind: &str, payload: &serde_json::Value) -> PermissionDisplay {
    if missing_accept_decision(payload) {
        return format_permission_display(
            kind,
            payload,
            PermissionBlockReason::MissingAcceptDecision,
        );
    }
    if let Some(display) = crate::fine_rules::native_permission_summary(kind, payload) {
        return display;
    }
    let original_payload = payload;
    if permission_sensitive_keys(original_payload) {
        return format_permission_display(kind, original_payload, PermissionBlockReason::Sensitive);
    }
    let outer_proposals = match codex_non_persistent_proposal_lines(original_payload) {
        Ok(lines) => lines,
        Err(reason) => return format_permission_display(kind, original_payload, reason),
    };
    let outer_additional_value = original_payload
        .get("additionalPermissions")
        .filter(|value| !value.is_null());
    let outer_additional = match outer_additional_value {
        Some(value) => match codex_additional_permission_lines(value) {
            Ok(lines) => Some(lines),
            Err(reason) => return format_permission_display(kind, original_payload, reason),
        },
        None => None,
    };
    let kind_lower = kind.to_ascii_lowercase();
    if kind_lower.starts_with("mcp__") || kind_lower.starts_with("lab_") {
        // Known PrismLab bridge tools render field by field; schema errors
        // auto-deny with field-level correction hints so the Agent self-corrects.
        // Sensitive/oversized/control-char requests and external MCP tools
        // downgrade to a redacted, truncated high-risk preview so the user
        // retains the final allow/deny decision.
        if !kind.starts_with("mcp__prismlab__") {
            return format_permission_display(
                kind,
                original_payload,
                PermissionBlockReason::UnsupportedTool,
            );
        }
        if let Err(reason) = check_lab_approval_payload(original_payload) {
            return format_permission_display(kind, original_payload, reason);
        }
        let normalized_mutation_version = if matches!(
            kind,
            "mcp__prismlab__lab_reopen_task" | "mcp__prismlab__lab_revise_task"
        ) {
            original_payload
                .get("expected_version")
                .and_then(serde_json::Value::as_u64)
                .map(|version| {
                    let mut normalized = original_payload.clone();
                    normalized["expected_version"] = json!(version.to_string());
                    normalized
                })
        } else {
            None
        };
        if let Some(summary) = lab_permission_summary(
            kind,
            normalized_mutation_version
                .as_ref()
                .unwrap_or(original_payload),
        ) {
            if summary.len() > LAB_APPROVAL_DISPLAY_LIMIT {
                return format_permission_display(
                    kind,
                    original_payload,
                    PermissionBlockReason::Oversized(summary.len()),
                );
            }
            return PermissionDisplay {
                summary,
                allow_available: true,
                high_risk: false,
                risk_warnings: Vec::new(),
                known_lab_invalid_args: false,
            };
        }
        if let Some(tool_name) = kind.strip_prefix("mcp__prismlab__")
            && let Some(role) = [MessageAuthor::Coordinator, MessageAuthor::Executor]
                .into_iter()
                .find(|&role| {
                    crate::tools::tool_descriptions(role)
                        .iter()
                        .any(|tool| tool["name"].as_str() == Some(tool_name))
                })
        {
            let detail = crate::tools::invalid_tool_input_detail(tool_name, original_payload, role)
                .unwrap_or_else(|| {
                    "该工具的参数无法生成完整审批摘要；请核对参数后重新提交。".into()
                });
            return PermissionDisplay {
                summary: format!("{kind}：参数未通过审批字段校验。{detail}"),
                allow_available: false,
                high_risk: false,
                risk_warnings: Vec::new(),
                known_lab_invalid_args: true,
            };
        }
        return format_permission_display(
            kind,
            original_payload,
            PermissionBlockReason::UnsupportedTool,
        );
    }
    let mut details = vec![];
    // An ACP request carries `{toolCall, options}`: its title is shown, and
    // the tool's own `rawInput` is judged exactly like a native tool input.
    let acp = original_payload["toolCall"]
        .as_object()
        .filter(|_| original_payload["options"].is_array());
    let (payload, effective_additional_value, additional_lines, proposal_lines) = match acp {
        Some(tool) => {
            if let Some(title) = tool.get("title").filter(|value| !value.is_null()) {
                let Some(title) = title.as_str() else {
                    return format_permission_display(
                        kind,
                        original_payload,
                        PermissionBlockReason::InvalidShape("toolCall.title 必须为字符串".into()),
                    );
                };
                if let Err(reason) = check_native_permission_text(title, false) {
                    return format_permission_display(kind, original_payload, reason);
                }
                details.push(format!("操作：{title}"));
            }
            let raw_input = match tool.get("rawInput") {
                Some(input) if input.is_object() => input,
                _ => {
                    return format_permission_display(
                        kind,
                        original_payload,
                        PermissionBlockReason::InvalidShape("toolCall.rawInput 必须为对象".into()),
                    );
                }
            };
            let inner_additional_value = raw_input
                .get("additionalPermissions")
                .filter(|value| !value.is_null());
            let inner_additional = match inner_additional_value {
                Some(value) => match codex_additional_permission_lines(value) {
                    Ok(lines) => Some(lines),
                    Err(reason) => {
                        return format_permission_display(kind, original_payload, reason);
                    }
                },
                None => None,
            };
            let inner_proposals = match codex_non_persistent_proposal_lines(raw_input) {
                Ok(lines) => lines,
                Err(reason) => return format_permission_display(kind, original_payload, reason),
            };
            (
                raw_input,
                inner_additional_value,
                inner_additional,
                inner_proposals,
            )
        }
        None => (
            original_payload,
            outer_additional_value,
            outer_additional,
            outer_proposals,
        ),
    };
    let mut has_action = false;
    let mut command_for_risk: Option<String> = None;
    if let Some(command) = payload.get("command").filter(|value| !value.is_null()) {
        let text = if let Some(text) = command.as_str() {
            if let Err(reason) = check_native_permission_text(text, false) {
                return format_permission_display(kind, original_payload, reason);
            }
            command_for_risk = Some(text.to_owned());
            text.to_owned()
        } else if let Some(parts) = command.as_array() {
            if parts.is_empty() {
                return format_permission_display(
                    kind,
                    original_payload,
                    PermissionBlockReason::InvalidShape("command 数组不能为空".into()),
                );
            }
            let mut joined = Vec::with_capacity(parts.len());
            for (index, part) in parts.iter().enumerate() {
                let Some(part) = part.as_str() else {
                    return format_permission_display(
                        kind,
                        original_payload,
                        PermissionBlockReason::InvalidShape("command 数组元素必须为字符串".into()),
                    );
                };
                if let Err(reason) = check_native_permission_text(part, index > 0) {
                    return format_permission_display(kind, original_payload, reason);
                }
                joined.push(part);
            }
            let rendered = command.to_string();
            if let Err(reason) = check_native_permission_text(&rendered, false) {
                return format_permission_display(kind, original_payload, reason);
            }
            command_for_risk = Some(joined.join(" "));
            rendered
        } else {
            return format_permission_display(
                kind,
                original_payload,
                PermissionBlockReason::InvalidShape("command 必须为字符串或字符串数组".into()),
            );
        };
        details.push(format!("命令：{text}"));
        has_action = true;
    }
    if let Some(environment) = payload
        .get("environmentId")
        .filter(|value| !value.is_null())
    {
        let Some(environment) = environment.as_str() else {
            return format_permission_display(
                kind,
                original_payload,
                PermissionBlockReason::InvalidShape("environmentId 必须为字符串".into()),
            );
        };
        if let Err(reason) = check_native_permission_text(environment, false) {
            return format_permission_display(kind, original_payload, reason);
        }
        details.push(format!("原生环境：{environment}"));
        has_action = true;
    }
    for (field, label) in [
        ("cwd", "工作目录"),
        ("file_path", "文件"),
        ("path", "路径"),
        ("grantRoot", "授权目录"),
    ] {
        if let Some(value) = payload.get(field).filter(|value| !value.is_null()) {
            let Some(text) = value.as_str() else {
                return format_permission_display(
                    kind,
                    original_payload,
                    PermissionBlockReason::InvalidShape(format!("{field} 必须为字符串")),
                );
            };
            if let Err(reason) = check_native_permission_text(text, false) {
                return format_permission_display(kind, original_payload, reason);
            }
            details.push(format!("{label}：{text}"));
            has_action = true;
        }
    }
    if let Some(reason_value) = payload.get("reason").filter(|value| !value.is_null()) {
        let Some(reason_text) = reason_value.as_str() else {
            return format_permission_display(
                kind,
                original_payload,
                PermissionBlockReason::InvalidShape("reason 必须为字符串".into()),
            );
        };
        if !reason_text.is_empty() {
            if let Err(reason) = check_native_permission_text(reason_text, false) {
                return format_permission_display(kind, original_payload, reason);
            }
            details.push(format!("原因：{reason_text}"));
        }
    }
    if let Some(additional) = additional_lines {
        if !additional.is_empty() {
            has_action = true;
        }
        details.extend(additional);
    }
    if !proposal_lines.is_empty() {
        has_action = true;
        details.extend(proposal_lines);
    }
    // A title or reason alone never describes the actual action.
    if !has_action {
        return format_permission_display(
            kind,
            original_payload,
            PermissionBlockReason::UnsupportedTool,
        );
    }
    // Edits, network rules and unfamiliar native tool shapes without a
    // dedicated renderer downgrade to a redacted high-risk preview.
    let has_network_context = payload
        .get("networkApprovalContext")
        .is_some_and(|value| !value.is_null())
        || original_payload
            .get("networkApprovalContext")
            .is_some_and(|value| !value.is_null());
    let has_network_approval = kind_lower == "commandexecution" && has_network_context;
    if payload.get("command").is_none_or(|value| value.is_null())
        && !has_network_approval
        && !matches!(
            kind_lower.as_str(),
            "read" | "read_file" | "filechange" | "file_change"
        )
    {
        return format_permission_display(
            kind,
            original_payload,
            PermissionBlockReason::UnsupportedTool,
        );
    }
    let summary = format!("{kind}\n{}", details.join("\n"));
    if summary.len() > LAB_APPROVAL_DISPLAY_LIMIT {
        return format_permission_display(
            kind,
            original_payload,
            PermissionBlockReason::Oversized(summary.len()),
        );
    }
    let mut risk_warnings = Vec::new();
    if let Some(cmd) = &command_for_risk {
        risk_warnings.extend(detect_command_risk_warnings(cmd));
    }
    if effective_additional_value.is_some_and(additional_permissions_expand_scope)
        || has_network_context
    {
        risk_warnings
            .push("本次命令额外申请了网络或跨目录权限，批准后可在声明范围内访问对应资源。".into());
    }
    PermissionDisplay {
        summary,
        allow_available: true,
        high_risk: !risk_warnings.is_empty(),
        risk_warnings,
        known_lab_invalid_args: false,
    }
}

fn independent_review_permission_summary(
    kind: &str,
    payload: &serde_json::Value,
) -> Option<String> {
    fn version(value: &str, allow_zero: bool) -> Option<()> {
        let parsed = value.parse::<u64>().ok()?;
        (parsed.to_string() == value && (allow_zero || parsed > 0)).then_some(())
    }
    let action = match kind {
        "mcp__prismlab__lab_independent_reviews" => {
            #[derive(serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Query {
                task_id: Option<String>,
                after: Option<String>,
            }
            let query: Query = serde_json::from_value(payload.clone()).ok()?;
            for id in [query.task_id, query.after].into_iter().flatten() {
                valid_id(&id).ok()?;
            }
            "读取独立审查设置、固定目标和建议结果"
        }
        "mcp__prismlab__lab_set_independent_review" => {
            let request: IndependentReviewSettingWrite =
                serde_json::from_value(payload.clone()).ok()?;
            valid_id(&request.task_id).ok()?;
            version(&request.expected_task_version, false)?;
            version(&request.expected_setting_version, true)?;
            if let Some(instance) = &request.reviewer_instance_id {
                valid_id(instance).ok()?;
            }
            if request.enabled && request.reviewer_instance_id.is_none() {
                return None;
            }
            if !request.change_note.is_empty() {
                valid_text(&request.change_note).ok()?;
            }
            "保存独立审查开关与明确审查者；保存后仍按原派工入口执行"
        }
        "mcp__prismlab__lab_request_independent_review" => {
            let request: IndependentReviewRequestWrite =
                serde_json::from_value(payload.clone()).ok()?;
            if payload.get("rule_ref").is_some() || payload.get("rule_exception").is_some() {
                return None;
            }
            valid_id(&request.task_id).ok()?;
            valid_id(&request.submission_id).ok()?;
            version(&request.expected_task_version, false)?;
            version(&request.expected_setting_version, true)?;
            if request.revision == 0 {
                return None;
            }
            "为准确提交建立独立审查任务；派发沿原团队、规则、点名、预算与执行审批"
        }
        "mcp__prismlab__lab_independent_review_report" => {
            let report: IndependentReviewReportWrite =
                serde_json::from_value(payload.clone()).ok()?;
            valid_id(&report.review_id).ok()?;
            valid_text(&report.summary).ok()?;
            if report.findings.len() > 100 {
                return None;
            }
            for finding in &report.findings {
                valid_text(&finding.issue).ok()?;
                valid_text(&finding.suggestion).ok()?;
                if !(1..=10).contains(&finding.evidence.len()) {
                    return None;
                }
                for evidence in &finding.evidence {
                    valid_text(evidence).ok()?;
                }
            }
            "正式提交固定版本的独立审查意见；主控／用户继续决定源任务验收或返修"
        }
        _ => return None,
    };
    Some(format!(
        "{action}（{kind}）\n{}",
        serde_json::to_string_pretty(payload).ok()?
    ))
}

fn lab_permission_summary(kind: &str, payload: &serde_json::Value) -> Option<String> {
    use serde_json::Value;

    if kind == "mcp__prismlab__lab_dispatch_rule_task" {
        let mut dispatch = payload.as_object()?.clone();
        let rule_value = dispatch.remove("rule_ref")?;
        let rule: prismlab_application::DispatchRuleRef =
            serde_json::from_value(rule_value.clone()).ok()?;
        rule.validate().ok()?;
        // Reuse the ordinary dispatch renderer for requirements, exact
        // resource policy and every optional origin/material argument.
        // Rule dispatch never accepts an independently chosen executor/model.
        if ["instance_id", "model", "thinking"]
            .iter()
            .any(|key| dispatch.contains_key(*key))
        {
            return None;
        }
        dispatch.insert("instance_id".into(), json!("由已批准规则选择执行者"));
        let common =
            lab_permission_summary("mcp__prismlab__lab_dispatch", &Value::Object(dispatch))?;
        let mut summary = format!("按用户批准的任务类型规则派发（{kind}）");
        lab_permission_field(&mut summary, "任务规则", &rule_value);
        summary.push_str(&format!("\n{common}"));
        return Some(summary);
    }

    if kind == "mcp__prismlab__lab_dispatch_by_rule" {
        let mut dispatch = payload.as_object()?.clone();
        let selection = dispatch.remove("expected_selection");
        if let Some(value) = selection.as_ref().filter(|value| !value.is_null()) {
            let selected: prismlab_application::DispatchSelection =
                serde_json::from_value(value.clone()).ok()?;
            selected.validate().ok()?;
        }
        let effect_check = dispatch.remove("side_effect_check_id");
        if let Some(value) = effect_check.as_ref().filter(|value| !value.is_null()) {
            valid_id(value.as_str()?).ok()?;
        }
        if ["expected_configuration", "inputs", "model", "thinking"]
            .iter()
            .any(|key| dispatch.contains_key(*key))
        {
            return None;
        }
        if dispatch.get("instance_id").is_none_or(Value::is_null) {
            dispatch.insert("instance_id".into(), json!("由已批准规则选择执行者"));
        }
        let common =
            lab_permission_summary("mcp__prismlab__lab_continue_task", &Value::Object(dispatch))?;
        let mut summary = format!("按任务已有规则派发（{kind}）\n{common}");
        if let Some(value) = selection {
            lab_permission_field(&mut summary, "确认的执行选择", &value);
        }
        if let Some(value) = effect_check {
            lab_permission_field(&mut summary, "上次运行副作用核对", &value);
        }
        return Some(summary);
    }

    if matches!(
        kind,
        "mcp__prismlab__lab_mcp_tools" | "mcp__prismlab__lab_mcp_call"
    ) {
        return crate::library::mcp_permission_summary(kind, payload);
    }

    if matches!(
        kind,
        "mcp__prismlab__lab_diagram_list"
            | "mcp__prismlab__lab_diagram_read"
            | "mcp__prismlab__lab_diagram_write"
    ) {
        let allowed = crate::diagrams::diagram_argument_fields(kind)?;
        let fields = payload.as_object()?;
        if fields.keys().any(|key| !allowed.contains(&key.as_str())) {
            return None;
        }
        let summary = crate::diagrams::diagram_permission_summary(kind, payload);
        return Some(summary);
    }

    if let Some(bare) = kind.strip_prefix("mcp__prismlab__")
        && crate::tools::is_browser_tool(bare)
    {
        return browser_permission_summary(kind, bare, payload);
    }

    if kind == "mcp__prismlab__lab_task_status" {
        return crate::task_reads::task_status_permission_summary(payload);
    }

    if matches!(
        kind,
        "mcp__prismlab__lab_material_comments"
            | "mcp__prismlab__lab_material_comment"
            | "mcp__prismlab__lab_comment_material"
            | "mcp__prismlab__lab_reply_material_comment"
            | "mcp__prismlab__lab_set_material_comment_status"
    ) {
        return crate::material_comments::material_comment_permission_summary(kind, payload);
    }

    if matches!(
        kind,
        "mcp__prismlab__lab_independent_reviews"
            | "mcp__prismlab__lab_set_independent_review"
            | "mcp__prismlab__lab_request_independent_review"
            | "mcp__prismlab__lab_independent_review_report"
    ) {
        return independent_review_permission_summary(kind, payload);
    }

    if matches!(
        kind,
        "mcp__prismlab__lab_plan_status"
            | "mcp__prismlab__lab_save_plan"
            | "mcp__prismlab__lab_create_plan_tasks"
    ) {
        return crate::plan_tools::plan_permission_summary(kind, payload);
    }

    if matches!(
        kind,
        "mcp__prismlab__lab_reopen_task" | "mcp__prismlab__lab_revise_task"
    ) {
        return crate::task_mutations::task_mutation_permission_summary(kind, payload);
    }

    if matches!(
        kind,
        "mcp__prismlab__lab_material_list"
            | "mcp__prismlab__lab_material_read"
            | "mcp__prismlab__lab_material_write"
            | "mcp__prismlab__lab_task_materials"
            | "mcp__prismlab__lab_material_adopt"
            | "mcp__prismlab__lab_material_excerpt"
            | "mcp__prismlab__lab_material_pdf_excerpt"
            | "mcp__prismlab__lab_project_conventions"
            | "mcp__prismlab__lab_adopt_project_convention"
            | "mcp__prismlab__lab_clear_project_convention"
            | "mcp__prismlab__lab_experiment_ledger_list"
            | "mcp__prismlab__lab_experiment_ledger_read"
            | "mcp__prismlab__lab_create_experiment_ledger"
            | "mcp__prismlab__lab_propose_experiment_ledger"
            | "mcp__prismlab__lab_accept_experiment_ledger_proposal"
            | "mcp__prismlab__lab_decline_experiment_ledger_proposal"
    ) {
        return crate::materials::material_permission_summary(kind, payload);
    }

    // A batch is shown item by item with each single tool's own renderer;
    // one item that cannot be shown in full makes the whole request deny-only.
    let batch = match kind {
        "mcp__prismlab__lab_dispatch_batch" => Some((
            "lab_dispatch",
            "批量派发任务",
            "每项另行生成待批准派发，逐项批准后才会启动。",
        )),
        "mcp__prismlab__lab_continue_batch" => Some((
            "lab_continue_task",
            "批量继续既有任务",
            "每项另行生成待批准派发，逐项批准后才会启动。",
        )),
        "mcp__prismlab__lab_review_batch" => Some((
            "lab_review",
            "批量评审提交",
            "每项单独记录；某项被拒绝不影响其他项。",
        )),
        "mcp__prismlab__lab_dispatch_rule_batch" => Some((
            "lab_dispatch_rule_task",
            "按任务类型规则批量派发",
            "每项另行生成待批准派发，逐项批准后才会启动。",
        )),
        _ => None,
    };
    if let Some((single, action, footer)) = batch {
        let items = payload
            .as_object()
            .filter(|fields| fields.len() == 1)?
            .get("items")?
            .as_array()
            .filter(|items| (1..=crate::batch_tools::BATCH_ITEMS).contains(&items.len()))?;
        let mut summary = format!("{action}（共 {} 项，{kind}）", items.len());
        for (index, item) in items.iter().enumerate() {
            let text = lab_permission_summary(&format!("mcp__prismlab__{single}"), item)?;
            summary.push_str(&format!("\n\n第 {} 项：{text}", index + 1));
        }
        summary.push_str(&format!("\n\n{footer}"));
        return Some(summary);
    }

    fn fields(value: &Value, expected: &[&str]) -> bool {
        value.as_object().is_some_and(|fields| {
            fields.len() == expected.len() && expected.iter().all(|key| fields.contains_key(*key))
        })
    }
    fn strings(value: &Value) -> bool {
        value
            .as_array()
            .is_some_and(|values| values.len() <= 100 && values.iter().all(Value::is_string))
    }
    fn revision(value: &Value) -> bool {
        value
            .as_u64()
            .is_some_and(|n| (1..=u32::MAX as u64).contains(&n))
    }
    fn assessments(value: &Value, require_accepted: bool) -> bool {
        value.as_array().is_some_and(|items| {
            if items.len() > 100 || (require_accepted && items.is_empty()) {
                return false;
            }
            let mut seen = BTreeSet::new();
            items.iter().all(|item| {
                fields(item, &["criterion_index", "verdict", "evidence"])
                    && item["criterion_index"]
                        .as_u64()
                        .is_some_and(|index| seen.insert(index))
                    && if require_accepted {
                        item["verdict"].as_str() == Some("Satisfied")
                    } else {
                        matches!(
                            item["verdict"].as_str(),
                            Some("Satisfied" | "NotSatisfied" | "Uncertain")
                        )
                    }
                    && item["evidence"].as_array().is_some_and(|evidence| {
                        !evidence.is_empty()
                            && evidence.len() <= 100
                            && evidence.iter().all(|entry| {
                                entry.as_array().is_some_and(|pair| {
                                    pair.len() == 2
                                        && matches!(
                                            pair[0].as_str(),
                                            Some(
                                                "ExecutorReport"
                                                    | "LabObservation"
                                                    | "UserConfirmation"
                                            )
                                        )
                                        && pair[1]
                                            .as_str()
                                            .is_some_and(|detail| !detail.trim().is_empty())
                                })
                            })
                    })
            })
        })
    }
    fn non_empty_strings(value: &Value) -> bool {
        value.as_array().is_some_and(|values| {
            !values.is_empty()
                && values.len() <= 100
                && values
                    .iter()
                    .all(|v| v.as_str().is_some_and(|text| !text.trim().is_empty()))
        })
    }
    fn task_version(value: &Value) -> bool {
        value
            .as_u64()
            .or_else(|| value.as_str().and_then(|v| v.parse::<u64>().ok()))
            .is_some_and(|version| version > 0)
    }

    let lab_picks = Value::String("由 Lab 在团队中选择当前最空闲的助手".into());
    let normalized_dispatch = if kind == "mcp__prismlab__lab_dispatch" {
        let mut normalized = payload.clone();
        crate::tools::merge_flat_requirements(&mut normalized).ok()?;
        Some(normalized)
    } else {
        None
    };
    let payload = normalized_dispatch.as_ref().unwrap_or(payload);
    let (action, details) = match kind {
        "mcp__prismlab__lab_dispatch" => {
            crate::library::dispatch_resource_selection(payload).ok()?;
            if payload.get("resource_reasons").is_some_and(Value::is_null) {
                return None;
            }
            let requirements = &payload["requirements"];
            let mut expected = vec!["requirements"];
            // Omitted or null: Lab chooses the least busy team member that can run.
            if payload.get("instance_id").is_some() {
                expected.push("instance_id");
            }
            let executor = match payload.get("instance_id") {
                Some(instance) if !instance.is_null() => instance,
                _ => &lab_picks,
            };
            let mut requirement_fields =
                vec!["goal", "work_scope", "deliverables", "acceptance_criteria"];
            if let Some(value) = requirements.get("fine_rules") {
                let rules: prismlab_application::FineToolRules =
                    serde_json::from_value(value.clone()).ok()?;
                rules.validate().ok()?;
                requirement_fields.push("fine_rules");
            }
            if let Some(inputs) = payload.get("inputs") {
                if !inputs.is_null() {
                    let refs: Vec<prismlab_application::MaterialRef> =
                        serde_json::from_value(inputs.clone()).ok()?;
                    prismlab_application::validate_material_refs(&refs).ok()?;
                }
                expected.push("inputs");
            }
            if let Some(selection) = payload.get("resource_selection") {
                if !selection.is_null()
                    && !matches!(selection.as_str(), Some("automatic" | "manual" | "none"))
                {
                    return None;
                }
                expected.push("resource_selection");
            }
            if let Some(resources) = payload.get("resources") {
                if !strings(resources)
                    || resources
                        .as_array()
                        .is_some_and(|ids| ids.len() > crate::library::MAX_DISPATCH_RESOURCE_IDS)
                {
                    return None;
                }
                expected.push("resources");
            }
            if payload.get("resource_reasons").is_some() {
                expected.push("resource_reasons");
            }
            // Optional origin and scope (`dispatch_guard`); shown, never hidden.
            if let Some(key) = payload.get("origin_key") {
                if !key.is_null() && key.as_str().is_none_or(|key| key.len() > 200) {
                    return None;
                }
                expected.push("origin_key");
            }
            if let Some(step) = payload.get("plan_step") {
                if !step.is_null()
                    && (!fields(step, &["plan_id", "step_id"])
                        || !step["plan_id"].is_string()
                        || !step["step_id"].is_string())
                {
                    return None;
                }
                expected.push("plan_step");
            }
            if let Some(paths) = payload.get("scope_paths") {
                if !strings(paths) || paths.as_array().is_some_and(|paths| paths.len() > 20) {
                    return None;
                }
                expected.push("scope_paths");
            }
            // This Run's model and thinking level (`model_choice`); shown.
            for key in ["model", "thinking"] {
                if let Some(value) = payload.get(key) {
                    if !value.is_null() && value.as_str().is_none_or(|text| text.len() > 512) {
                        return None;
                    }
                    expected.push(key);
                }
            }
            if !fields(payload, &expected)
                || !executor.is_string()
                || !fields(requirements, &requirement_fields)
                || requirements["goal"]
                    .as_str()
                    .is_none_or(|text| text.trim().is_empty())
                || requirements["work_scope"]
                    .as_str()
                    .is_none_or(|text| text.trim().is_empty())
                || !non_empty_strings(&requirements["deliverables"])
                || !non_empty_strings(&requirements["acceptance_criteria"])
            {
                return None;
            }
            (
                "派发任务",
                vec![
                    ("执行者", executor),
                    ("目标", &requirements["goal"]),
                    ("工作范围", &requirements["work_scope"]),
                    ("交付物", &requirements["deliverables"]),
                    ("验收标准", &requirements["acceptance_criteria"]),
                    ("精细工具规则", &requirements["fine_rules"]),
                    ("输入资料版本", &payload["inputs"]),
                    ("按需资源", &payload["resources"]),
                    ("资源策略", &payload["resource_selection"]),
                    ("逐项选择理由", &payload["resource_reasons"]),
                    ("工作来源", &payload["origin_key"]),
                    ("计划步骤", &payload["plan_step"]),
                    ("改动路径", &payload["scope_paths"]),
                    ("本次模型", &payload["model"]),
                    ("本次思考档", &payload["thinking"]),
                ],
            )
        }
        "mcp__prismlab__lab_submit" => {
            let mut expected = vec![
                "adopted_revision",
                "summary",
                "artifacts",
                "checks",
                "remaining_work",
            ];
            if let Some(outcome) = payload.get("outcome") {
                if !outcome.as_str().is_some_and(|value| {
                    prismlab_application::ReportedOutcome::parse(value).is_some()
                }) {
                    return None;
                }
                expected.push("outcome");
            }
            if !fields(payload, &expected)
                || !revision(&payload["adopted_revision"])
                || !payload["summary"].is_string()
                || !["artifacts", "checks", "remaining_work"]
                    .iter()
                    .all(|key| strings(&payload[*key]))
            {
                return None;
            }
            (
                "提交结果",
                vec![
                    ("采用修订", &payload["adopted_revision"]),
                    ("总结", &payload["summary"]),
                    ("产物", &payload["artifacts"]),
                    ("检查", &payload["checks"]),
                    ("未完成项", &payload["remaining_work"]),
                    ("结果", &payload["outcome"]),
                ],
            )
        }
        "mcp__prismlab__lab_continue_task" => {
            crate::library::dispatch_resource_selection(payload).ok()?;
            let mut expected = vec![
                "task_id",
                "expected_version",
                "revision",
                "instance_id",
                "reason",
            ];
            if let Some(config) = payload.get("expected_configuration") {
                let config: ConfigurationExpectation =
                    serde_json::from_value(config.clone()).ok()?;
                prismlab_application::customization_version(&config.instance_version).ok()?;
                expected.push("expected_configuration");
            }
            if let Some(inputs) = payload.get("inputs") {
                let refs: Vec<prismlab_application::MaterialRef> =
                    serde_json::from_value(inputs.clone()).ok()?;
                prismlab_application::validate_material_refs(&refs).ok()?;
                expected.push("inputs");
            }
            if let Some(selection) = payload.get("resource_selection") {
                if !selection.is_null()
                    && !matches!(selection.as_str(), Some("automatic" | "manual" | "none"))
                {
                    return None;
                }
                expected.push("resource_selection");
            }
            if let Some(resources) = payload.get("resources") {
                if !strings(resources)
                    || resources
                        .as_array()
                        .is_some_and(|ids| ids.len() > crate::library::MAX_DISPATCH_RESOURCE_IDS)
                {
                    return None;
                }
                expected.push("resources");
            }
            if payload.get("resource_reasons").is_some() {
                expected.push("resource_reasons");
            }
            for key in ["model", "thinking"] {
                if let Some(value) = payload.get(key) {
                    if !value.is_null() && value.as_str().is_none_or(|text| text.len() > 512) {
                        return None;
                    }
                    expected.push(key);
                }
            }
            if !fields(payload, &expected)
                || payload["task_id"]
                    .as_str()
                    .is_none_or(|task_id| TaskId::new(task_id).is_err())
                || !["instance_id", "reason"]
                    .iter()
                    .all(|k| payload[*k].is_string())
                || payload["expected_version"]
                    .as_u64()
                    .or_else(|| {
                        payload["expected_version"]
                            .as_str()
                            .and_then(|v| v.parse::<u64>().ok())
                    })
                    .is_none_or(|version| version == 0)
                || !revision(&payload["revision"])
            {
                return None;
            }
            (
                "继续既有任务",
                vec![
                    ("任务", &payload["task_id"]),
                    ("预期任务版本", &payload["expected_version"]),
                    ("修订", &payload["revision"]),
                    ("执行者", &payload["instance_id"]),
                    ("原因", &payload["reason"]),
                    ("资源策略", &payload["resource_selection"]),
                    ("手选资源", &payload["resources"]),
                    ("逐项选择理由", &payload["resource_reasons"]),
                    ("配置确认", &payload["expected_configuration"]),
                    ("本次模型", &payload["model"]),
                    ("本次思考档", &payload["thinking"]),
                ],
            )
        }
        "mcp__prismlab__lab_deliver_revision" => {
            if !fields(
                payload,
                &[
                    "task_id",
                    "expected_version",
                    "revision",
                    "run_id",
                    "reason",
                ],
            ) || payload["task_id"]
                .as_str()
                .is_none_or(|task_id| TaskId::new(task_id).is_err())
                || !["run_id", "reason"]
                    .iter()
                    .all(|k| payload[*k].as_str().is_some_and(|s| !s.trim().is_empty()))
                || !task_version(&payload["expected_version"])
                || !revision(&payload["revision"])
            {
                return None;
            }
            (
                "投递授权修订",
                vec![
                    ("任务", &payload["task_id"]),
                    ("运行", &payload["run_id"]),
                    ("修订", &payload["revision"]),
                    ("原因", &payload["reason"]),
                ],
            )
        }
        "mcp__prismlab__lab_adopt_revision"
            if fields(payload, &["revision"]) && revision(&payload["revision"]) =>
        {
            ("确认实际采用修订", vec![("修订", &payload["revision"])])
        }
        "mcp__prismlab__lab_question" => {
            let mut expected = vec!["question"];
            if let Some(dependent) = payload.get("dependent_work") {
                if !dependent.is_string() {
                    return None;
                }
                expected.push("dependent_work");
            }
            if let Some(options) = payload.get("options") {
                let options: Vec<QuestionOption> = serde_json::from_value(options.clone()).ok()?;
                let mut labels = BTreeSet::new();
                if options.len() > 20
                    || options.iter().any(|option| {
                        valid_text(&option.label).is_err()
                            || !labels.insert(option.label.as_str())
                            || option
                                .description
                                .as_ref()
                                .is_some_and(|description| valid_text(description).is_err())
                    })
                {
                    return None;
                }
                expected.push("options");
            }
            if let Some(custom) = payload.get("allow_custom") {
                if !custom.is_boolean() {
                    return None;
                }
                expected.push("allow_custom");
            }
            if !fields(payload, &expected) || !payload["question"].is_string() {
                return None;
            }
            (
                "提出问题",
                vec![
                    ("问题", &payload["question"]),
                    ("等待的工作", &payload["dependent_work"]),
                    ("选项", &payload["options"]),
                    ("可自定义回答", &payload["allow_custom"]),
                ],
            )
        }
        "mcp__prismlab__lab_send_message"
            if (fields(payload, &["recipient", "text"])
                || fields(payload, &["recipient", "text", "task_id"])
                    && payload["task_id"].is_string())
                && payload["recipient"].is_string()
                && payload["text"].is_string() =>
        {
            (
                "发送协作消息",
                vec![
                    ("接收实例", &payload["recipient"]),
                    ("任务", &payload["task_id"]),
                    ("消息", &payload["text"]),
                ],
            )
        }
        "mcp__prismlab__lab_team" if fields(payload, &[]) => ("查看协作团队", vec![]),
        "mcp__prismlab__lab_dispatch_rules" if fields(payload, &[]) => {
            ("查看已批准的任务类型规则", vec![])
        }
        "mcp__prismlab__lab_execution_policy"
            if fields(payload, &["task_id"])
                && payload["task_id"]
                    .as_str()
                    .is_some_and(|id| valid_id(id).is_ok()) =>
        {
            ("查看任务的执行规则", vec![("任务", &payload["task_id"])])
        }
        "mcp__prismlab__lab_dispatch_preview" => {
            let mut expected = vec!["task_id", "revision"];
            if payload.get("instance_id").is_some() {
                if payload["instance_id"]
                    .as_str()
                    .is_none_or(|id| valid_id(id).is_err())
                {
                    return None;
                }
                expected.push("instance_id");
            }
            if !fields(payload, &expected)
                || payload["task_id"]
                    .as_str()
                    .is_none_or(|id| valid_id(id).is_err())
                || !revision(&payload["revision"])
            {
                return None;
            }
            (
                "预览任务的规则派工选择",
                vec![
                    ("任务", &payload["task_id"]),
                    ("修订", &payload["revision"]),
                    ("指定候选", &payload["instance_id"]),
                ],
            )
        }
        "mcp__prismlab__lab_resources"
            if payload.as_object().is_some_and(|fields| {
                fields.iter().all(|(key, value)| {
                    matches!(key.as_str(), "query" | "kind") && value.is_string()
                })
            }) =>
        {
            (
                "查找按需技能与工具",
                vec![("查找内容", &payload["query"]), ("类型", &payload["kind"])],
            )
        }
        "mcp__prismlab__lab_skill"
            if payload.as_object().is_some_and(|fields| {
                fields.iter().all(|(key, value)| match key.as_str() {
                    "id" | "file" => value.is_string(),
                    "offset" => value.is_u64(),
                    _ => false,
                })
            }) && payload["id"].is_string() =>
        {
            (
                "读取技能说明",
                vec![("技能", &payload["id"]), ("文件", &payload["file"])],
            )
        }
        "mcp__prismlab__lab_stop_run"
            if (fields(payload, &["task_id", "reason"])
                || fields(payload, &["task_id", "run_id", "reason"])
                    && payload["run_id"].is_string())
                && payload["task_id"].is_string()
                && payload["reason"].is_string() =>
        {
            (
                "停止一次运行",
                vec![
                    ("任务", &payload["task_id"]),
                    ("运行", &payload["run_id"]),
                    ("原因", &payload["reason"]),
                ],
            )
        }
        "mcp__prismlab__lab_answer"
            if fields(payload, &["id", "text"])
                && payload["id"].is_string()
                && payload["text"].is_string() =>
        {
            (
                "回答问题",
                vec![("问题编号", &payload["id"]), ("答复", &payload["text"])],
            )
        }
        "mcp__prismlab__lab_review" => {
            let outcome = payload["outcome"].as_str();
            if !fields(
                payload,
                &[
                    "task_id",
                    "expected_version",
                    "revision",
                    "submission_id",
                    "outcome",
                    "rationale",
                    "assessments",
                ],
            ) || payload["task_id"]
                .as_str()
                .is_none_or(|task_id| TaskId::new(task_id).is_err())
                || !["submission_id", "rationale"]
                    .iter()
                    .all(|key| payload[*key].as_str().is_some_and(|s| !s.trim().is_empty()))
                || !task_version(&payload["expected_version"])
                || !revision(&payload["revision"])
                || !matches!(outcome, Some("accepted" | "needs_evidence" | "rework"))
                || !assessments(&payload["assessments"], outcome == Some("accepted"))
            {
                return None;
            }
            (
                "评审提交",
                vec![
                    ("任务", &payload["task_id"]),
                    ("预期任务版本", &payload["expected_version"]),
                    ("要求修订", &payload["revision"]),
                    ("提交编号", &payload["submission_id"]),
                    ("结论", &payload["outcome"]),
                    ("理由", &payload["rationale"]),
                    ("逐项评估", &payload["assessments"]),
                ],
            )
        }
        _ => return None,
    };
    let mut summary = format!("{action}（{kind}）");
    for (label, value) in details {
        lab_permission_field(&mut summary, label, value);
    }
    if kind == "mcp__prismlab__lab_continue_task" && payload.get("inputs").is_some() {
        lab_permission_field(&mut summary, "输入资料版本", &payload["inputs"]);
    }
    Some(summary)
}

fn browser_permission_summary(
    kind: &str,
    bare: &str,
    payload: &serde_json::Value,
) -> Option<String> {
    use serde_json::Value;

    let fields = payload.as_object()?;
    let opt_str = |k: &str| fields.get(k).is_none_or(|v| v.is_null() || v.is_string());
    let opt_bool = |k: &str| fields.get(k).is_none_or(|v| v.is_null() || v.is_boolean());
    let opt_u64 = |k: &str| fields.get(k).is_none_or(|v| v.is_null() || v.is_u64());
    let opt_num = |k: &str| fields.get(k).is_none_or(|v| v.is_null() || v.is_number());
    let only_keys = |allowed: &[&str]| fields.keys().all(|k| allowed.contains(&k.as_str()));

    let (action, details): (&str, Vec<(&str, &Value)>) = match bare {
        "lab_browser_open" => {
            if !only_keys(&["url", "tab_id", "new_tab", "viewport"])
                || !payload["url"].is_string()
                || !opt_str("tab_id")
                || !opt_bool("new_tab")
            {
                return None;
            }
            if let Some(vp) = fields.get("viewport").filter(|v| !v.is_null()) {
                let obj = vp.as_object()?;
                if obj
                    .keys()
                    .any(|k| !matches!(k.as_str(), "preset" | "width" | "height" | "dpr"))
                    || obj
                        .get("preset")
                        .is_some_and(|v| !v.is_null() && !v.is_string())
                    || obj
                        .get("width")
                        .is_some_and(|v| !v.is_null() && !v.is_u64())
                    || obj
                        .get("height")
                        .is_some_and(|v| !v.is_null() && !v.is_u64())
                    || obj
                        .get("dpr")
                        .is_some_and(|v| !v.is_null() && !v.is_number())
                {
                    return None;
                }
            }
            (
                "在内置浏览器中打开网址",
                vec![
                    ("网址", &payload["url"]),
                    ("标签页", &payload["tab_id"]),
                    ("新建标签页", &payload["new_tab"]),
                    ("视口", &payload["viewport"]),
                ],
            )
        }
        "lab_browser_snapshot" => {
            if !only_keys(&["tab_id", "max_elements", "include_text"])
                || !opt_str("tab_id")
                || !opt_u64("max_elements")
                || !opt_bool("include_text")
            {
                return None;
            }
            (
                "获取内置浏览器页面结构快照",
                vec![
                    ("标签页", &payload["tab_id"]),
                    ("元素上限", &payload["max_elements"]),
                    ("包含正文", &payload["include_text"]),
                ],
            )
        }
        "lab_browser_click" => {
            if !only_keys(&[
                "tab_id",
                "ref",
                "selector",
                "x",
                "y",
                "button",
                "double_click",
            ]) || !opt_str("tab_id")
                || !opt_str("ref")
                || !opt_str("selector")
                || !opt_num("x")
                || !opt_num("y")
                || !opt_str("button")
                || !opt_bool("double_click")
            {
                return None;
            }
            (
                "点击内置浏览器页面元素",
                vec![
                    ("标签页", &payload["tab_id"]),
                    ("元素引用", &payload["ref"]),
                    ("选择器", &payload["selector"]),
                    ("横坐标", &payload["x"]),
                    ("纵坐标", &payload["y"]),
                    ("按键", &payload["button"]),
                    ("双击", &payload["double_click"]),
                ],
            )
        }
        "lab_browser_type" => {
            if !only_keys(&["tab_id", "text", "ref", "selector", "clear", "submit"])
                || !payload["text"].is_string()
                || !opt_str("tab_id")
                || !opt_str("ref")
                || !opt_str("selector")
                || !opt_bool("clear")
                || !opt_bool("submit")
            {
                return None;
            }
            (
                "在内置浏览器中输入文本",
                vec![
                    ("标签页", &payload["tab_id"]),
                    ("元素引用", &payload["ref"]),
                    ("选择器", &payload["selector"]),
                    ("输入文本", &payload["text"]),
                    ("先清空", &payload["clear"]),
                    ("回车提交", &payload["submit"]),
                ],
            )
        }
        "lab_browser_press" => {
            if !only_keys(&["tab_id", "key", "ref", "selector"])
                || !payload["key"].is_string()
                || !opt_str("tab_id")
                || !opt_str("ref")
                || !opt_str("selector")
            {
                return None;
            }
            (
                "在内置浏览器中按下按键",
                vec![
                    ("标签页", &payload["tab_id"]),
                    ("按键", &payload["key"]),
                    ("元素引用", &payload["ref"]),
                    ("选择器", &payload["selector"]),
                ],
            )
        }
        "lab_browser_scroll" => {
            if !only_keys(&["tab_id", "dx", "dy", "ref", "selector"])
                || !opt_str("tab_id")
                || !opt_num("dx")
                || !opt_num("dy")
                || !opt_str("ref")
                || !opt_str("selector")
            {
                return None;
            }
            (
                "滚动内置浏览器页面",
                vec![
                    ("标签页", &payload["tab_id"]),
                    ("水平滚动", &payload["dx"]),
                    ("垂直滚动", &payload["dy"]),
                    ("元素引用", &payload["ref"]),
                    ("选择器", &payload["selector"]),
                ],
            )
        }
        "lab_browser_wait" => {
            if !only_keys(&["tab_id", "url_contains", "text", "selector", "timeout_ms"])
                || !opt_str("tab_id")
                || !opt_str("url_contains")
                || !opt_str("text")
                || !opt_str("selector")
                || !opt_u64("timeout_ms")
            {
                return None;
            }
            (
                "等待内置浏览器页面条件",
                vec![
                    ("标签页", &payload["tab_id"]),
                    ("网址包含", &payload["url_contains"]),
                    ("等待文本", &payload["text"]),
                    ("选择器", &payload["selector"]),
                    ("超时毫秒", &payload["timeout_ms"]),
                ],
            )
        }
        "lab_browser_eval" => {
            if !only_keys(&["tab_id", "script", "expression"])
                || !opt_str("tab_id")
                || !opt_str("script")
                || !opt_str("expression")
            {
                return None;
            }
            let script = fields
                .get("script")
                .or_else(|| fields.get("expression"))
                .filter(|v| v.is_string())?;
            (
                "在内置浏览器中执行脚本",
                vec![("标签页", &payload["tab_id"]), ("脚本", script)],
            )
        }
        "lab_browser_screenshot" => {
            if !only_keys(&["tab_id", "full_page", "ref", "selector", "label"])
                || !opt_str("tab_id")
                || !opt_bool("full_page")
                || !opt_str("ref")
                || !opt_str("selector")
                || !opt_str("label")
            {
                return None;
            }
            (
                "截取内置浏览器页面截图",
                vec![
                    ("标签页", &payload["tab_id"]),
                    ("整页截图", &payload["full_page"]),
                    ("元素引用", &payload["ref"]),
                    ("选择器", &payload["selector"]),
                    ("标签", &payload["label"]),
                ],
            )
        }
        "lab_browser_console" => {
            if !only_keys(&["tab_id", "kind", "clear", "limit"])
                || !opt_str("tab_id")
                || !opt_str("kind")
                || !opt_bool("clear")
                || !opt_u64("limit")
            {
                return None;
            }
            (
                "读取内置浏览器控制台与网络日志",
                vec![
                    ("标签页", &payload["tab_id"]),
                    ("日志类型", &payload["kind"]),
                    ("读取后清空", &payload["clear"]),
                    ("条数上限", &payload["limit"]),
                ],
            )
        }
        "lab_browser_tabs" => {
            if !only_keys(&["action", "tab_id", "url"])
                || !opt_str("action")
                || !opt_str("tab_id")
                || !opt_str("url")
            {
                return None;
            }
            (
                "管理内置浏览器标签页",
                vec![
                    ("操作", &payload["action"]),
                    ("标签页", &payload["tab_id"]),
                    ("网址", &payload["url"]),
                ],
            )
        }
        "lab_browser_dialog" => {
            if !only_keys(&["tab_id", "accept", "prompt_text"])
                || !payload["accept"].is_boolean()
                || !opt_str("tab_id")
                || !opt_str("prompt_text")
            {
                return None;
            }
            (
                "处理内置浏览器弹窗",
                vec![
                    ("标签页", &payload["tab_id"]),
                    ("确认弹窗", &payload["accept"]),
                    ("输入文本", &payload["prompt_text"]),
                ],
            )
        }
        _ => return None,
    };
    let mut summary = format!("{action}（{kind}）");
    for (label, value) in details {
        lab_permission_field(&mut summary, label, value);
    }
    Some(summary)
}

/// One labelled argument, structured for reading: text without JSON quoting
/// (continuation lines indented), each list item on its own line, review
/// assessments with their evidence. An absent optional field is omitted.
fn lab_permission_field(summary: &mut String, label: &str, value: &serde_json::Value) {
    use serde_json::Value;

    fn text(value: &Value) -> String {
        match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        }
    }
    fn indented(text: &str, indent: &str) -> String {
        text.replace('\n', &format!("\n{indent}"))
    }
    fn item(summary: &mut String, value: &Value) {
        let assessment = value
            .as_object()
            .filter(|fields| fields.contains_key("verdict") && fields.contains_key("evidence"));
        if let Some(fields) = assessment {
            summary.push_str(&format!(
                "\n  - 第 {} 项：{}",
                text(&fields["criterion_index"]),
                text(&fields["verdict"])
            ));
            for entry in fields["evidence"].as_array().into_iter().flatten() {
                summary.push_str(&format!(
                    "\n      · {}：{}",
                    text(&entry[0]),
                    indented(&text(&entry[1]), "        ")
                ));
            }
        } else {
            summary.push_str(&format!("\n  - {}", indented(&text(value), "    ")));
        }
    }
    match value {
        Value::Null => {}
        Value::Array(items) if items.is_empty() => {
            summary.push_str(&format!("\n{label}：（无）"));
        }
        Value::Array(items) => {
            summary.push_str(&format!("\n{label}："));
            for value in items {
                item(summary, value);
            }
        }
        other => summary.push_str(&format!("\n{label}：{}", indented(&text(other), "  "))),
    }
}

fn now_millis() -> Result<u64, E> {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| E::Storage)?
            .as_millis(),
    )
    .map_err(|_| E::Storage)
}

/// Private native root of new sessions, keyed on the confirmed profile (source
/// selection and consent), not on the instance version: a label or model edit
/// reuses the root, while a changed source or consent gets a new one, so no
/// edit copies configuration or credentials without a new confirmation.
pub(crate) fn pinned_profile_directory(
    project: &ProjectRegistration,
    instance: &AgentInstance,
    set: Option<&prismlab_application::FrozenToolSet>,
) -> PathBuf {
    let base = profile_directory(project, instance);
    match set {
        Some(set) => base.with_file_name(format!(
            "{}-pinned-{}",
            base.file_name().unwrap_or_default().to_string_lossy(),
            set.capture_id
        )),
        None => base,
    }
}

pub fn profile_directory(project: &ProjectRegistration, instance: &AgentInstance) -> PathBuf {
    // FNV-1a over the stored JSON: stable across builds; identity, not secrecy.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in serde_json::to_string(&instance.profile)
        .unwrap_or_default()
        .bytes()
    {
        hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    instance_directory(project, instance).join(format!("source-{hash:016x}"))
}

/// Root of sessions registered before the profile-keyed layout.
pub(crate) fn legacy_profile_directory(
    project: &ProjectRegistration,
    instance: &AgentInstance,
) -> PathBuf {
    instance_directory(project, instance).join(format!("profile-{}", instance.version))
}

fn instance_directory(project: &ProjectRegistration, instance: &AgentInstance) -> PathBuf {
    use std::fmt::Write as _;
    let mut name = String::from("instance-");
    for byte in instance.instance_id.bytes() {
        write!(name, "{byte:02x}").expect("String formatting is infallible");
    }
    project.private_state.join("native").join(name)
}

pub fn app_error(error: ApplicationError) -> E {
    match error {
        ApplicationError::NotFound => E::NotFound,
        ApplicationError::VersionConflict => E::VersionConflict,
        ApplicationError::IdempotencyConflict => E::IdempotencyConflict,
        ApplicationError::Forbidden | ApplicationError::PolicyDenied => E::Forbidden,
        ApplicationError::Busy => E::Busy,
        ApplicationError::InvalidInput => E::InvalidInput,
        ApplicationError::InvalidPlan => E::InvalidPlan,
        ApplicationError::DependencyUnsatisfied => E::DependencyUnsatisfied,
        ApplicationError::HumanReviewRequired => E::HumanReviewRequired,
        ApplicationError::ExecutionPolicyRequired => E::ExecutionPolicyRequired,
        ApplicationError::RetryLimitExhausted => E::RetryLimitExhausted,
        ApplicationError::SideEffectCheckRequired => E::SideEffectCheckRequired,
        ApplicationError::ConfigurationConfirmationRequired => E::ConfigurationConfirmationRequired,
        ApplicationError::BudgetExhausted => E::BudgetExhausted,
        ApplicationError::Domain(_)
        | ApplicationError::InvalidTransition
        | ApplicationError::DeliveryBlocked => E::InvalidTransition,
        _ => E::Storage,
    }
}

/// Actionable, secret-free diagnostic for domain rejections returned to Agent
/// MCP tool calls so models never have to guess why an operation was refused.
pub(crate) fn domain_error_detail(error: &ApplicationError) -> Option<String> {
    use prismlab_domain::{TaskError, TextField};
    let ApplicationError::Domain(task_err) = error else {
        return None;
    };
    let text = match task_err {
        TaskError::MissingDeliverables => {
            "requirements.deliverables 至少需要一项（删除、清理或验证类任务请填写预期结果或确认说明，例如「确认已删除目标文件」）。"
        }
        TaskError::MissingCriteria => {
            "requirements.acceptance_criteria 至少需要一项可核验的验收标准。"
        }
        TaskError::BlankText(field) => match field {
            TextField::Goal => "requirements.goal 不能为空白字符串。",
            TextField::WorkScope => "requirements.work_scope 不能为空白字符串。",
            TextField::Deliverable => "requirements.deliverables 中存在空白项。",
            TextField::Criterion => "requirements.acceptance_criteria 中存在空白项。",
            TextField::ReviewRationale => "rationale 不能为空白字符串。",
            TextField::Evidence => "assessments[].evidence 中的证据说明不能为空白字符串。",
            TextField::SubmissionSummary => "summary 不能为空白字符串。",
            _ => "存在必填文本字段为空白字符串，请补充后再试。",
        },
        TaskError::IncompleteAcceptance => {
            "验收结论为 accepted 时，assessments 必须覆盖该任务当前修订的全部验收标准（criterion_index 从 0 到 N-1），每条 verdict 为 Satisfied 且包含至少一条非空 evidence；若执行者报告 blocked 或仍有 remaining_work，还须包含至少一条 LabObservation 或 UserConfirmation 证据。"
        }
        TaskError::MissingEvidence => {
            "assessments 中每条评估的 evidence 不能为空，须至少提供一条 [\"ExecutorReport\"|\"LabObservation\"|\"UserConfirmation\", \"证据说明\"] 元组。"
        }
        TaskError::UnknownCriterion => {
            "assessments 中的 criterion_index 超出了当前任务验收标准的索引范围（请通过 lab_task_status view \"review\" 核对 criteria 数组长度，从 0 开始编号）。"
        }
        TaskError::DuplicateCriterion => {
            "assessments 中存在重复的 criterion_index，每条验收标准只能评估一次。"
        }
        TaskError::StaleRevision => {
            "传入的 revision 与该任务当前修订号或对应提交的修订号不一致，请先通过 lab_task_status 核对 revision。"
        }
        TaskError::SubmissionNotCurrent => {
            "该 submission_id 不是当前待验收的候选提交，请先通过 lab_task_status 核对 review_candidate_id。"
        }
        TaskError::UnknownSubmission => {
            "找不到该 submission_id 对应的提交记录，请核对 lab_task_status 返回的 submission_id。"
        }
        TaskError::ReviewRequired => {
            "该任务已有待验收提交，须先通过 lab_review 完成评审后再为该任务派发新的运行。"
        }
        TaskError::DuplicateReview => "该评审请求已记录，无需重复提交。",
        TaskError::Completed => {
            "该任务已完成；如需继续调整或重做，请先调用 lab_reopen_task 重新打开。"
        }
        TaskError::Paused => "该任务当前处于暂停状态，恢复后才能执行此操作。",
        TaskError::Cancelled => "该任务已取消，不能继续操作。",
        TaskError::RunInProgress => {
            "该任务仍有未结束的运行，请等待其结束或先通过 lab_stop_run 停止后再续派。"
        }
        TaskError::RunClosedForReview => {
            "该运行已因返修关闭，请通过 lab_continue_task 启动新运行。"
        }
        TaskError::RevisionNotAdopted => {
            "当前运行尚未调用 lab_adopt_revision 确认采用该修订，请先确认采用后再提交。"
        }
        TaskError::NotCompleted => "只有已完成的任务才能重新打开。",
        other => return Some(format!("当前任务状态不允许此操作：{other}")),
    };
    Some(text.to_owned())
}

fn turn_prompt(
    turn: &ChatTurn,
    messages: &[ChatMessage],
    progress: &[String],
    state: &LabState,
    team: &Team,
    include_full_guidance: bool,
) -> String {
    crate::prompts::render_turn_with_guidance(
        turn,
        messages,
        progress,
        state,
        team,
        include_full_guidance,
    )
}

fn runtime_settings_drift_categories(
    active: &ActiveChannel,
    desired: &AgentInstance,
) -> Vec<String> {
    let mut categories = active.settings_drift.clone();
    if active.context.instance.model != desired.model {
        categories.insert("model".into());
    }
    if active.context.instance.reasoning_effort != desired.reasoning_effort {
        categories.insert("reasoning_effort".into());
    }
    if active.context.instance.service_tier != desired.service_tier {
        categories.insert("service_tier".into());
    }
    if active.context.instance.fast_mode != desired.fast_mode {
        categories.insert("fast_mode".into());
    }
    if active.context.instance.ultracode != desired.ultracode {
        categories.insert("ultracode".into());
    }
    categories.into_iter().collect()
}

fn apply_confirmed_runtime_fields(
    target: &mut AgentInstance,
    saved: &AgentInstance,
    applied: &BTreeSet<String>,
) {
    target.version = saved.version;
    target.label = saved.label.clone();
    target.role_description = saved.role_description.clone();
    if applied.contains("model") {
        target.model = saved.model.clone();
    }
    if applied.contains("reasoning_effort") {
        target.reasoning_effort = saved.reasoning_effort.clone();
    }
    if applied.contains("service_tier") {
        target.service_tier = saved.service_tier.clone();
    }
    if applied.contains("fast_mode") {
        target.fast_mode = saved.fast_mode;
    }
    if applied.contains("ultracode") {
        target.ultracode = saved.ultracode;
    }
}

#[cfg(test)]
mod close_release_tests {
    use super::*;
    use prismlab_host::WorkspaceLease;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct DropChannel {
        dropped: Arc<AtomicBool>,
        sent_ready: bool,
    }

    impl Drop for DropChannel {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::SeqCst);
        }
    }

    impl NativeChannel for DropChannel {
        fn ready(&self) -> bool {
            self.sent_ready
        }
        fn send_turn(&mut self, _id: &str, _text: &str) -> Result<u64, E> {
            Ok(1)
        }
        fn interrupt(&mut self, _id: &str) -> Result<u64, E> {
            Ok(2)
        }
        fn permission(
            &mut self,
            _id: &str,
            _decision: ChannelPermissionDecision,
        ) -> Result<u64, E> {
            Ok(3)
        }
        fn poll(&mut self, _limit: usize) -> Result<Vec<ChannelEvent>, E> {
            if self.sent_ready {
                Ok(Vec::new())
            } else {
                self.sent_ready = true;
                Ok(vec![
                    ChannelEvent::InputReady,
                    ChannelEvent::Ready {
                        native_session: prismlab_domain::NativeSessionId::new("native-main")
                            .unwrap(),
                        resumed: false,
                    },
                ])
            }
        }
        fn shutdown(&mut self) -> Result<ChannelShutdown, E> {
            Ok(ChannelShutdown {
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

    struct DropFactory {
        dropped: Arc<AtomicBool>,
    }

    impl ChannelFactory for DropFactory {
        fn availability(&self, _: &AgentInstance) -> Availability {
            Availability {
                availability: "available",
                detail: None,
            }
        }
        fn start(&mut self, _: &ChannelContext) -> Result<Box<dyn NativeChannel>, E> {
            Ok(Box::new(DropChannel {
                dropped: Arc::clone(&self.dropped),
                sent_ready: false,
            }))
        }
    }

    fn idle_owner() -> (PathBuf, ProjectController) {
        let root = std::env::temp_dir().join(format!(
            "prismlab-idle-tick-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("work")).unwrap();
        std::fs::create_dir_all(root.join("private")).unwrap();
        let owner = ProjectController::open(
            WorkspaceLease::acquire(
                &root.join("work"),
                &root.join("private"),
                prismlab_domain::ProjectId::new("project").unwrap(),
            )
            .unwrap(),
            "Idle test".into(),
            "user-token".into(),
            Box::new(DropFactory {
                dropped: Arc::new(AtomicBool::new(false)),
            }),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap();
        (root, owner)
    }

    #[test]
    fn idle_ticks_skip_full_scans_and_periodically_recheck_external_feed_writes() {
        let (root, mut owner) = idle_owner();
        owner.tick().unwrap();
        assert!(owner.scheduler_idle());
        let scans = owner.full_tick_count;
        let token = owner.feed_change_token();
        for _ in 0..8 {
            owner.tick().unwrap();
        }
        assert_eq!(owner.full_tick_count, scans);
        assert_eq!(owner.feed_change_token(), token);

        let mut external = ConversationStore::open(
            &owner.private_state().join("collaboration.sqlite"),
            "project",
        )
        .unwrap();
        external.bump_feed_rev().unwrap();
        owner.idle_tick.as_mut().unwrap().checked_at = Instant::now() - IDLE_TICK_INTERVAL;
        owner.tick().unwrap();
        assert_eq!(owner.full_tick_count, scans + 1);
        assert_ne!(owner.feed_change_token(), token);
        drop(external);
        drop(owner);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn read_projections_are_scoped_and_invalidated_by_both_database_connections() {
        let (root, mut owner) = idle_owner();
        owner.tick().unwrap();
        let stamp = owner.read_projection_stamp().unwrap();
        owner
            .cache_read_projection("workers".into(), stamp, json!({"items":[]}))
            .unwrap();
        assert_eq!(
            owner.cached_read_projection("workers").unwrap(),
            Some(json!({"items":[]}))
        );
        let event_token = owner.feed_change_token();
        owner.idle_tick.as_mut().unwrap().checked_at = Instant::now() - IDLE_TICK_INTERVAL;
        owner.tick().unwrap();
        assert_eq!(
            owner.cached_read_projection("workers").unwrap(),
            Some(json!({"items":[]})),
            "a no-op full idle tick must not evict a read projection"
        );
        assert_eq!(
            owner.feed_change_token(),
            event_token,
            "no-op reconciliation must not publish a new conversation generation"
        );
        assert!(owner.cached_read_projection("feed/main").unwrap().is_none());
        owner.conversation.bump_feed_rev().unwrap();
        assert!(owner.cached_read_projection("workers").unwrap().is_none());
        owner
            .cache_read_projection("workers".into(), stamp, json!({"stale":true}))
            .unwrap();
        assert!(owner.cached_read_projection("workers").unwrap().is_none());
        let stamp = owner.read_projection_stamp().unwrap();
        owner
            .cache_read_projection("workers".into(), stamp, json!({"items":[]}))
            .unwrap();
        let external =
            rusqlite::Connection::open(owner.private_state().join("lab.sqlite")).unwrap();
        external
            .execute_batch("CREATE TABLE projection_cache_probe(value INTEGER)")
            .unwrap();
        assert!(owner.cached_read_projection("workers").unwrap().is_none());
        let before = owner.application_write_generation();
        owner.idle_tick.as_mut().unwrap().checked_at = Instant::now() - IDLE_TICK_INTERVAL;
        owner.tick().unwrap();
        assert!(
            owner.application_write_generation() > before,
            "periodic observation must publish external Application changes"
        );
        drop(external);
        drop(owner);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn periodic_noop_ticks_keep_projection_stamp_and_published_generation_stable() {
        let (root, mut owner) = idle_owner();
        owner.tick().unwrap();
        let stamp = owner.read_projection_stamp().unwrap();
        let token = owner.feed_change_token();
        let app_gen = owner.application_write_generation();
        owner
            .cache_read_projection("feed/main".into(), stamp, json!({"rev":"0"}))
            .unwrap();
        for _ in 0..3 {
            owner.idle_tick.as_mut().unwrap().checked_at = Instant::now() - IDLE_TICK_INTERVAL;
            owner.next_outbox_sweep = 0;
            owner.tick().unwrap();
            assert_eq!(owner.read_projection_stamp().unwrap(), stamp);
            assert_eq!(owner.application_write_generation(), app_gen);
            assert_eq!(owner.feed_change_token(), token);
            assert_eq!(
                owner.cached_read_projection("feed/main").unwrap(),
                Some(json!({"rev":"0"}))
            );
        }
        owner.shutdown_requested = true;
        assert_ne!(owner.read_projection_stamp().unwrap(), stamp);
        assert!(owner.cached_read_projection("feed/main").unwrap().is_none());
        drop(owner);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn state_feed_and_application_writes_break_idle_without_waiting_for_deadline() {
        let (root, mut owner) = idle_owner();
        owner.tick().unwrap();
        owner.conversation.bump_feed_rev().unwrap();
        assert!(!owner.scheduler_idle());
        owner.tick().unwrap();
        assert!(owner.scheduler_idle());

        let version = owner.state().unwrap().version;
        owner.control("pause-idle", version, "pause").unwrap();
        assert!(!owner.scheduler_idle());
        owner.tick().unwrap();
        assert!(owner.scheduler_idle());
        assert_eq!(owner.state().unwrap().control, LabControl::Paused);
        let version = owner.state().unwrap().version;
        owner.control("resume-idle", version, "resume").unwrap();
        assert!(!owner.scheduler_idle());
        owner.tick().unwrap();
        assert!(owner.scheduler_idle());

        let scans = owner.full_tick_count;
        let token = owner.feed_change_token();
        owner
            .application
            .execute(
                "user-token",
                CommandRequest {
                    id: "create-idle-task".into(),
                    task_id: TaskId::new("idle-task").unwrap(),
                    expected_version: Some(0),
                    command: Command::Create {
                        coordinator: None,
                        requirements: prismlab_application::Requirements {
                            goal: "Review idle scheduling".into(),
                            work_scope: "Test fixture".into(),
                            deliverables: vec!["Report".into()],
                            acceptance_criteria: vec!["Reviewed".into()],
                            fine_rules: None,
                        },
                    },
                },
            )
            .unwrap();
        assert!(!owner.scheduler_idle());
        assert_ne!(owner.feed_change_token(), token);
        owner.tick().unwrap();
        assert_eq!(owner.full_tick_count, scans + 1);
        let task = TaskId::new("idle-task").unwrap();
        owner
            .application
            .execute(
                "user-token",
                CommandRequest {
                    id: "pause-idle-task".into(),
                    task_id: task.clone(),
                    expected_version: Some(owner.application.task(&task).unwrap().version),
                    command: Command::Pause {
                        reason: "Pause task".into(),
                    },
                },
            )
            .unwrap();
        owner
            .application
            .execute_with_coordinator(
                "user-token",
                CommandRequest {
                    id: "resume-idle-task".into(),
                    task_id: task.clone(),
                    expected_version: Some(owner.application.task(&task).unwrap().version),
                    command: Command::Resume,
                },
                None,
            )
            .unwrap();
        drop(owner);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn new_input_wakes_idle_owner_and_live_channels_keep_full_ticks() {
        let (root, mut owner) = idle_owner();
        owner.tick().unwrap();
        let version = owner.state().unwrap().version;
        owner
            .put_instance(
                "idle-main",
                version,
                AgentInstance {
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    instance_id: "main".into(),
                    version: 0,
                    label: "main".into(),
                    runtime: AgentRuntime::Codex,
                    model: None,
                    role_description: None,
                    profile: None,
                },
            )
            .unwrap();
        assert!(!owner.scheduler_idle());
        let version = owner.state().unwrap().version;
        owner
            .select_coordinator(
                "idle-select",
                version,
                "main",
                vec![],
                ControlMode::Automatic,
            )
            .unwrap();
        let version = owner.state().unwrap().version;
        owner.send("idle-input", version, "Start the task").unwrap();
        let scans = owner.full_tick_count;
        owner.tick().unwrap();
        assert_eq!(owner.full_tick_count, scans + 1);
        assert!(!owner.scheduler_idle());
        owner.tick().unwrap();
        assert_eq!(owner.full_tick_count, scans + 2);
        assert!(owner.active());
        owner.shutdown().unwrap();
        drop(owner);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pending_scheduled_checks_keep_deadlines_on_the_regular_tick_path() {
        let (root, mut owner) = idle_owner();
        owner.tick().unwrap();
        assert!(owner.scheduler_idle());
        owner
            .put_instance(
                "scheduled-worker",
                0,
                AgentInstance {
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    instance_id: "worker".into(),
                    version: 0,
                    label: "worker".into(),
                    runtime: AgentRuntime::Codex,
                    model: None,
                    role_description: None,
                    profile: None,
                },
            )
            .unwrap();
        owner
            .configure_without_coordinator(
                "scheduled-configure",
                owner.state().unwrap().version,
                vec!["worker".into()],
                ControlMode::Automatic,
            )
            .unwrap();
        owner
            .application
            .execute(
                "user-token",
                CommandRequest {
                    id: "scheduled-create".into(),
                    task_id: TaskId::new("scheduled-task").unwrap(),
                    expected_version: Some(0),
                    command: Command::Create {
                        coordinator: None,
                        requirements: prismlab_application::Requirements {
                            goal: "Check the existing run".into(),
                            work_scope: "Test fixture".into(),
                            deliverables: vec!["Report".into()],
                            acceptance_criteria: vec!["Checked".into()],
                            fine_rules: None,
                        },
                    },
                },
            )
            .unwrap();
        let dispatch = owner
            .dispatch_task(
                "scheduled-dispatch",
                TaskDispatchRequest {
                    task_id: "scheduled-task".into(),
                    expected_version: 1,
                    revision: 1,
                    instance_id: "worker".into(),
                    reason: "Check scheduling".into(),
                },
            )
            .unwrap();
        owner.tick().unwrap();
        owner.tick().unwrap();
        let task = TaskId::new("scheduled-task").unwrap();
        let request = ScheduledCheckRequest {
            check_id: "check".into(),
            task_id: "scheduled-task".into(),
            run_id: dispatch.run_id.clone(),
            revision: 1,
            expected_task_version: owner.application.task(&task).unwrap().version,
            due_at_ms: crate::materials::now_ms().unwrap() + 60_000,
            text: "Report the original run's progress".into(),
        };
        owner
            .schedule_task_check("schedule-check", owner.state().unwrap().version, request)
            .unwrap();
        owner.tick().unwrap();
        let before = owner.scheduled_checks("scheduled-task", None).unwrap();
        assert_eq!(before.items[0].state, ScheduledCheckState::Scheduled);
        assert!(before.items[0].message_id.is_none());
        assert!(!owner.scheduler_idle());

        // Move the valid persisted booking's deadline to the present while
        // retaining its original request and authorization proof.
        owner
            .conversation
            .connection
            .execute(
                "UPDATE execution_control_records SET record=json_set(record,'$.view.due_at_ms',0)
                    WHERE kind='scheduled_check' AND id='check'",
                [],
            )
            .unwrap();
        let scans = owner.full_tick_count;
        owner.tick().unwrap();
        assert_eq!(owner.full_tick_count, scans + 1);
        let after = owner.scheduled_checks("scheduled-task", None).unwrap();
        let message_id = after.items[0].message_id.as_ref().unwrap();
        let message = owner.conversation.message(message_id).unwrap();
        assert_eq!(
            message.target_run.as_deref(),
            Some(dispatch.run_id.as_str())
        );
        assert!(message.text.contains("Report the original run's progress"));
        assert_eq!(message.delivery, MessageDelivery::Queued);
        owner.tick().unwrap();
        assert_eq!(
            owner
                .scheduled_checks("scheduled-task", None)
                .unwrap()
                .items[0]
                .message_id
                .as_ref(),
            Some(message_id)
        );
        owner.shutdown().unwrap();
        drop(owner);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn team_candidates_preserve_order_and_retention_without_discovery() {
        struct NoDiscovery;
        impl ChannelFactory for NoDiscovery {
            fn availability(&self, _: &AgentInstance) -> Availability {
                panic!("roster collection must not discover executables")
            }
            fn start(&mut self, _: &ChannelContext) -> Result<Box<dyn NativeChannel>, E> {
                Err(E::Unsupported)
            }
        }
        let (root, mut owner) = idle_owner();
        owner.factory = Box::new(NoDiscovery);
        owner
            .conversation
            .decide("roster", None, &"roster", |state| {
                for id in ["a", "b"] {
                    state.instances.insert(
                        id.into(),
                        AgentInstance {
                            reasoning_effort: None,
                            service_tier: None,
                            fast_mode: None,
                            ultracode: None,
                            reasoning_native_reset: false,
                            instance_id: id.into(),
                            version: 0,
                            label: id.into(),
                            runtime: AgentRuntime::Codex,
                            model: None,
                            role_description: None,
                            profile: None,
                        },
                    );
                }
                Ok(())
            })
            .unwrap();
        let automatic = owner.team_member_candidates().unwrap();
        assert_eq!(
            automatic
                .iter()
                .map(|(instance, _, retain)| (instance.instance_id.as_str(), *retain))
                .collect::<Vec<_>>(),
            [("a", false), ("b", false)]
        );
        owner
            .conversation
            .decide("selected-roster", None, &"selected-roster", |state| {
                state.executor_ids = vec!["b".into(), "a".into()];
                Ok(())
            })
            .unwrap();
        let selected = owner.team_member_candidates().unwrap();
        assert_eq!(
            selected
                .iter()
                .map(|(instance, _, retain)| (instance.instance_id.as_str(), *retain))
                .collect::<Vec<_>>(),
            [("b", true), ("a", true)]
        );
        drop(owner);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn complete_close_releases_native_channel_and_buffers_while_keeping_status() {
        let root = std::env::temp_dir().join(format!(
            "prismlab-close-release-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("work")).unwrap();
        std::fs::create_dir_all(root.join("private")).unwrap();
        let dropped = Arc::new(AtomicBool::new(false));
        let mut owner = ProjectController::open(
            WorkspaceLease::acquire(
                &root.join("work"),
                &root.join("private"),
                prismlab_domain::ProjectId::new("project").unwrap(),
            )
            .unwrap(),
            "Test".into(),
            "user-token".into(),
            Box::new(DropFactory {
                dropped: Arc::clone(&dropped),
            }),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap();

        owner
            .put_instance(
                "inst-main",
                0,
                AgentInstance {
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    instance_id: "main".into(),
                    version: 0,
                    label: "main".into(),
                    runtime: AgentRuntime::Codex,
                    model: None,
                    role_description: None,
                    profile: None,
                },
            )
            .unwrap();
        owner
            .select_coordinator("sel", 1, "main", vec![], ControlMode::Automatic)
            .unwrap();
        let version = owner.state().unwrap().version;
        owner.send("msg-1", version, "hello").unwrap();
        owner.tick().unwrap();
        owner.tick().unwrap();

        let session = owner.channels.keys().next().unwrap().clone();
        {
            let active = owner.channels.get_mut(&session).unwrap();
            assert!(active.turn.is_some());
            active.board = Some(crate::task_stage::BoardMark::default());
            active.control_writes.insert(10);
            active.permission_writes.insert(11, "perm-1".into());
            active.question_writes.insert(12, "q-1".into());
        }
        assert!(!dropped.load(Ordering::SeqCst));

        let closure = owner.close_channel(&session).unwrap();
        assert_eq!(closure, Closure::Closed);
        assert!(dropped.load(Ordering::SeqCst));

        let active = owner.channels.get_mut(&session).unwrap();
        assert!(active.closed);
        assert!(active.failed);
        assert!(active.admission.is_none());
        assert!(active.turn.is_some());
        assert!(active.board.is_none());
        assert!(active.stop_tickets.is_empty());
        assert!(active.control_writes.is_empty());
        assert!(active.permission_writes.is_empty());
        assert!(active.question_writes.is_empty());
        assert!(active.retained.is_empty());
        assert!(!active.channel.ready());
        assert_eq!(
            active.channel.send_turn("t2", "hi"),
            Err(E::InvalidTransition)
        );
        assert!(active.channel.shutdown().unwrap().complete);

        drop(owner);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn open_and_retire_sweep_recover_expired_outbox_and_project_reconcile_stage() {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "prismlab-outbox-recover-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("work")).unwrap();
        std::fs::create_dir_all(root.join("private")).unwrap();

        let mut owner = ProjectController::open(
            WorkspaceLease::acquire(
                &root.join("work"),
                &root.join("private"),
                prismlab_domain::ProjectId::new("project").unwrap(),
            )
            .unwrap(),
            "Test".into(),
            "user-token".into(),
            Box::new(DropFactory {
                dropped: Arc::new(AtomicBool::new(false)),
            }),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap();

        let dispatcher = owner.dispatcher_credential();
        let task_id = prismlab_domain::TaskId::new("task-1").unwrap();
        let req = prismlab_application::Requirements {
            goal: "Check outbox recovery".into(),
            work_scope: "In-memory test".into(),
            deliverables: vec!["Report".into()],
            acceptance_criteria: vec!["Verified".into()],
            fine_rules: None,
        };
        owner
            .application
            .execute(
                "user-token",
                prismlab_application::CommandRequest {
                    id: "create-task-1".into(),
                    task_id: task_id.clone(),
                    expected_version: Some(0),
                    command: prismlab_application::Command::Create {
                        coordinator: None,
                        requirements: req,
                    },
                },
            )
            .unwrap();
        owner
            .application
            .execute(
                "user-token",
                prismlab_application::CommandRequest {
                    id: "auth-task-1".into(),
                    task_id: task_id.clone(),
                    expected_version: Some(1),
                    command: prismlab_application::Command::Authorize {
                        authorization: "grant-1".into(),
                        revision: 1,
                        instance: "worker".into(),
                        target: prismlab_application::Target::NewRun,
                    },
                },
            )
            .unwrap();
        owner
            .application
            .execute(
                "user-token",
                prismlab_application::CommandRequest {
                    id: "dispatch-task-1".into(),
                    task_id: task_id.clone(),
                    expected_version: Some(2),
                    command: prismlab_application::Command::Dispatch {
                        run: "run-1".into(),
                        authorization: "grant-1".into(),
                        retry: None,
                    },
                },
            )
            .unwrap();

        let queued = owner
            .application
            .outbox_page(prismlab_application::DeliveryState::Queued, None, 10)
            .unwrap();
        assert_eq!(queued.items.len(), 1);
        let msg_id = queued.items[0].id;
        let claim = owner
            .application
            .claim_message(&dispatcher, msg_id, "claim-1".into(), 1, 1)
            .unwrap();
        let _ticket = owner
            .application
            .begin_delivery(&dispatcher, &claim, 1)
            .unwrap();
        assert_eq!(
            owner.application.outbox(msg_id).unwrap().state,
            prismlab_application::DeliveryState::Writing
        );

        // Throttled sweep in retire_dead_deliveries recovers expired Writing -> Reconcile
        owner.next_outbox_sweep = 0;
        owner.retire_dead_deliveries().unwrap();
        assert_eq!(
            owner.application.outbox(msg_id).unwrap().state,
            prismlab_application::DeliveryState::Reconcile
        );

        let facts = owner.stage_facts().unwrap();
        let view = owner
            .application
            .task(&prismlab_domain::TaskId::new("task-1").unwrap())
            .unwrap();
        let stage = owner.task_stage(&facts, &view).unwrap();
        assert_eq!(stage.stage, crate::TaskStage::NeedsReconciliation);

        // Reopen also runs recover_expired on startup
        drop(owner);
        let reopened = ProjectController::open(
            WorkspaceLease::acquire(
                &root.join("work"),
                &root.join("private"),
                prismlab_domain::ProjectId::new("project").unwrap(),
            )
            .unwrap(),
            "Test".into(),
            "user-token".into(),
            Box::new(DropFactory {
                dropped: Arc::new(AtomicBool::new(false)),
            }),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap();
        assert_eq!(
            reopened.application.outbox(msg_id).unwrap().state,
            prismlab_application::DeliveryState::Reconcile
        );
        drop(reopened);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn select_coordinator_does_not_switch_when_closing_old_channel_fails() {
        struct FailCloseChannel {
            sent_ready: bool,
        }

        impl NativeChannel for FailCloseChannel {
            fn ready(&self) -> bool {
                self.sent_ready
            }
            fn send_turn(&mut self, _id: &str, _text: &str) -> Result<u64, E> {
                Ok(1)
            }
            fn interrupt(&mut self, _id: &str) -> Result<u64, E> {
                Ok(2)
            }
            fn permission(
                &mut self,
                _id: &str,
                _decision: ChannelPermissionDecision,
            ) -> Result<u64, E> {
                Ok(3)
            }
            fn poll(&mut self, _limit: usize) -> Result<Vec<ChannelEvent>, E> {
                if self.sent_ready {
                    Ok(Vec::new())
                } else {
                    self.sent_ready = true;
                    Ok(vec![
                        ChannelEvent::InputReady,
                        ChannelEvent::Ready {
                            native_session: prismlab_domain::NativeSessionId::new("native-fail")
                                .unwrap(),
                            resumed: false,
                        },
                    ])
                }
            }
            fn shutdown(&mut self) -> Result<ChannelShutdown, E> {
                Ok(ChannelShutdown {
                    events: Vec::new(),
                    leader_exit: None,
                    termination_error: Some(std::io::ErrorKind::PermissionDenied),
                    wait_error: None,
                    complete: false,
                    timed_out: false,
                    batch_limit_reached: false,
                })
            }
        }

        struct FailCloseFactory;

        impl ChannelFactory for FailCloseFactory {
            fn availability(&self, _: &AgentInstance) -> Availability {
                Availability {
                    availability: "available",
                    detail: None,
                }
            }
            fn start(&mut self, _: &ChannelContext) -> Result<Box<dyn NativeChannel>, E> {
                Ok(Box::new(FailCloseChannel { sent_ready: false }))
            }
        }

        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "prismlab-select-coord-rollback-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("work")).unwrap();
        std::fs::create_dir_all(root.join("private")).unwrap();

        let mut owner = ProjectController::open(
            WorkspaceLease::acquire(
                &root.join("work"),
                &root.join("private"),
                prismlab_domain::ProjectId::new("project").unwrap(),
            )
            .unwrap(),
            "Test".into(),
            "user-token".into(),
            Box::new(FailCloseFactory),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap();

        for (cmd, id) in [("put-a", "a"), ("put-b", "b")] {
            owner
                .put_instance(
                    cmd,
                    0,
                    AgentInstance {
                        reasoning_effort: None,
                        service_tier: None,
                        fast_mode: None,
                        ultracode: None,
                        reasoning_native_reset: false,
                        instance_id: id.into(),
                        version: 0,
                        label: id.into(),
                        runtime: AgentRuntime::Codex,
                        model: None,
                        role_description: None,
                        profile: None,
                    },
                )
                .unwrap();
        }
        let selection_version = owner.state().unwrap().version;
        owner
            .select_coordinator(
                "sel-a",
                selection_version,
                "a",
                vec![],
                ControlMode::Automatic,
            )
            .unwrap();
        let version = owner.state().unwrap().version;
        owner.send("msg-a", version, "hello").unwrap();
        owner.tick().unwrap();

        let before = owner.state().unwrap();
        let switch_version = before.version;
        let err = owner
            .select_coordinator("sel-b", switch_version, "b", vec![], ControlMode::Automatic)
            .unwrap_err();
        assert_eq!(err, E::InvalidTransition);

        let after = owner.state().unwrap();
        assert_eq!(
            after.coordinator.as_ref().map(|c| c.instance_id.as_str()),
            Some("a")
        );
        assert_eq!(
            after
                .coordinator
                .as_ref()
                .and_then(|c| c.session_id.as_deref()),
            before
                .coordinator
                .as_ref()
                .and_then(|c| c.session_id.as_deref())
        );

        drop(owner);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn apply_runtime_settings_partial_failure_marks_restart_without_mutating_channel_context() {
        struct PartialFailChannel {
            sent_ready: bool,
        }

        impl NativeChannel for PartialFailChannel {
            fn ready(&self) -> bool {
                self.sent_ready
            }
            fn send_turn(&mut self, _id: &str, _text: &str) -> Result<u64, E> {
                Ok(1)
            }
            fn interrupt(&mut self, _id: &str) -> Result<u64, E> {
                Ok(2)
            }
            fn permission(
                &mut self,
                _id: &str,
                _decision: ChannelPermissionDecision,
            ) -> Result<u64, E> {
                Ok(3)
            }
            fn apply_runtime_settings(
                &mut self,
                _update: &prismlab_host::RuntimeSettingsUpdate,
            ) -> Result<prismlab_host::LiveSettingsOutcome, E> {
                Err(E::InvalidTransition)
            }
            fn poll(&mut self, _limit: usize) -> Result<Vec<ChannelEvent>, E> {
                if self.sent_ready {
                    Ok(Vec::new())
                } else {
                    self.sent_ready = true;
                    Ok(vec![
                        ChannelEvent::InputReady,
                        ChannelEvent::Ready {
                            native_session: prismlab_domain::NativeSessionId::new("native-partial")
                                .unwrap(),
                            resumed: false,
                        },
                    ])
                }
            }
            fn shutdown(&mut self) -> Result<ChannelShutdown, E> {
                Ok(ChannelShutdown {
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

        struct PartialFailFactory;

        impl ChannelFactory for PartialFailFactory {
            fn availability(&self, _: &AgentInstance) -> Availability {
                Availability {
                    availability: "available",
                    detail: None,
                }
            }
            fn start(&mut self, _: &ChannelContext) -> Result<Box<dyn NativeChannel>, E> {
                Ok(Box::new(PartialFailChannel { sent_ready: false }))
            }
        }

        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "prismlab-runtime-settings-fail-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("work")).unwrap();
        std::fs::create_dir_all(root.join("private")).unwrap();

        let mut owner = ProjectController::open(
            WorkspaceLease::acquire(
                &root.join("work"),
                &root.join("private"),
                prismlab_domain::ProjectId::new("project").unwrap(),
            )
            .unwrap(),
            "Test".into(),
            "user-token".into(),
            Box::new(PartialFailFactory),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap();

        owner
            .put_instance(
                "put-1",
                0,
                AgentInstance {
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    instance_id: "main".into(),
                    version: 0,
                    label: "main".into(),
                    runtime: AgentRuntime::Codex,
                    model: Some("gpt-5".into()),
                    role_description: None,
                    profile: None,
                },
            )
            .unwrap();
        owner
            .select_coordinator("sel-1", 1, "main", vec![], ControlMode::Automatic)
            .unwrap();
        let version = owner.state().unwrap().version;
        owner.send("msg-1", version, "hello").unwrap();
        owner.tick().unwrap();

        let session = owner.channels.keys().next().unwrap().clone();
        owner
            .put_instance(
                "put-2",
                1,
                AgentInstance {
                    reasoning_effort: Some("high".into()),
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    instance_id: "main".into(),
                    version: 1,
                    label: "main".into(),
                    runtime: AgentRuntime::Codex,
                    model: Some("gpt-5-mini".into()),
                    role_description: None,
                    profile: None,
                },
            )
            .unwrap();

        let active = owner.channels.get(&session).unwrap();
        assert_eq!(active.context.instance.model.as_deref(), Some("gpt-5"));
        let marker = owner
            .state()
            .unwrap()
            .restart_markers
            .get("main")
            .cloned()
            .unwrap();
        assert!(marker.categories.contains("model"));
        assert!(marker.categories.contains("reasoning_effort"));

        drop(owner);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn model_change_during_unconfirmed_warmup_recycles_and_runs_turn_with_new_model() {
        use std::sync::{Arc, Mutex};

        static NEXT: AtomicU64 = AtomicU64::new(1);
        let launched_models: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let sent_on_models: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));

        struct WarmupChannel {
            model: Option<String>,
            ready_emitted: bool,
            sent_on_models: Arc<Mutex<Vec<Option<String>>>>,
        }

        impl NativeChannel for WarmupChannel {
            fn ready(&self) -> bool {
                self.ready_emitted
            }
            fn send_turn(&mut self, _id: &str, _text: &str) -> Result<u64, E> {
                self.sent_on_models.lock().unwrap().push(self.model.clone());
                Ok(1)
            }
            fn interrupt(&mut self, _id: &str) -> Result<u64, E> {
                Ok(2)
            }
            fn permission(
                &mut self,
                _id: &str,
                _decision: ChannelPermissionDecision,
            ) -> Result<u64, E> {
                Ok(3)
            }
            fn apply_runtime_settings(
                &mut self,
                _update: &prismlab_host::RuntimeSettingsUpdate,
            ) -> Result<prismlab_host::LiveSettingsOutcome, E> {
                // Simulate Pi/ACP warming up (`NotReady` -> `InvalidTransition`).
                Err(E::InvalidTransition)
            }
            fn poll(&mut self, _limit: usize) -> Result<Vec<ChannelEvent>, E> {
                if self.ready_emitted {
                    Ok(Vec::new())
                } else {
                    self.ready_emitted = true;
                    Ok(vec![
                        ChannelEvent::InputReady,
                        ChannelEvent::Ready {
                            native_session: prismlab_domain::NativeSessionId::new(format!(
                                "native-{}",
                                self.model.as_deref().unwrap_or("default")
                            ))
                            .unwrap(),
                            resumed: false,
                        },
                    ])
                }
            }
            fn shutdown(&mut self) -> Result<ChannelShutdown, E> {
                Ok(ChannelShutdown {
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

        struct WarmupFactory {
            launched: Arc<Mutex<Vec<Option<String>>>>,
            sent: Arc<Mutex<Vec<Option<String>>>>,
        }

        impl ChannelFactory for WarmupFactory {
            fn availability(&self, _: &AgentInstance) -> Availability {
                Availability {
                    availability: "available",
                    detail: None,
                }
            }
            fn exact_resume(&self, _: &AgentInstance) -> bool {
                true
            }
            fn parks_idle(&self, _: &AgentInstance) -> bool {
                true
            }
            fn start(&mut self, context: &ChannelContext) -> Result<Box<dyn NativeChannel>, E> {
                self.launched
                    .lock()
                    .unwrap()
                    .push(context.instance.model.clone());
                Ok(Box::new(WarmupChannel {
                    model: context.instance.model.clone(),
                    ready_emitted: false,
                    sent_on_models: self.sent.clone(),
                }))
            }
        }

        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "prismlab-warmup-model-switch-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("work")).unwrap();
        std::fs::create_dir_all(root.join("private")).unwrap();

        let mut owner = ProjectController::open(
            WorkspaceLease::acquire(
                &root.join("work"),
                &root.join("private"),
                prismlab_domain::ProjectId::new("project").unwrap(),
            )
            .unwrap(),
            "Test".into(),
            "user-token".into(),
            Box::new(WarmupFactory {
                launched: launched_models.clone(),
                sent: sent_on_models.clone(),
            }),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap();

        owner
            .put_instance(
                "put-1",
                0,
                AgentInstance {
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    instance_id: "pi-main".into(),
                    version: 0,
                    label: "Pi".into(),
                    runtime: AgentRuntime::Catalog("pi".into()),
                    model: Some("provider/old-model".into()),
                    role_description: None,
                    profile: None,
                },
            )
            .unwrap();
        owner
            .select_coordinator("sel-1", 1, "pi-main", vec![], ControlMode::Automatic)
            .unwrap();
        // Background warmup starts Pi with `provider/old-model` (unconfirmed).
        owner.autostart_coordinator().unwrap();
        assert_eq!(
            *launched_models.lock().unwrap(),
            vec![Some("provider/old-model".to_owned())]
        );

        // User switches model BEFORE warmup finishes and before sending a message.
        owner
            .put_instance(
                "put-2",
                1,
                AgentInstance {
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    instance_id: "pi-main".into(),
                    version: 1,
                    label: "Pi".into(),
                    runtime: AgentRuntime::Catalog("pi".into()),
                    model: Some("provider/new-model".into()),
                    role_description: None,
                    profile: None,
                },
            )
            .unwrap();
        // Unconfirmed warmup was recycled immediately; no stale restart banner left behind.
        assert!(
            !owner
                .state()
                .unwrap()
                .restart_markers
                .contains_key("pi-main")
        );

        // Sending the first message launches fresh with `provider/new-model`.
        let version = owner.state().unwrap().version;
        owner.send("msg-1", version, "hello on new model").unwrap();
        owner.tick().unwrap();
        owner.tick().unwrap();

        assert_eq!(
            *launched_models.lock().unwrap(),
            vec![
                Some("provider/old-model".to_owned()),
                Some("provider/new-model".to_owned()),
            ]
        );
        assert_eq!(
            *sent_on_models.lock().unwrap(),
            vec![Some("provider/new-model".to_owned())]
        );

        drop(owner);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn model_change_requiring_restart_silently_recycles_idle_exact_resume_coordinator_before_next_turn()
     {
        use std::sync::{Arc, Mutex};

        static NEXT: AtomicU64 = AtomicU64::new(1);
        let sent_on_models: Arc<Mutex<Vec<Option<String>>>> = Arc::new(Mutex::new(Vec::new()));

        struct RestartRequiredChannel {
            model: Option<String>,
            ready_emitted: bool,
            events: Vec<ChannelEvent>,
            sent_on_models: Arc<Mutex<Vec<Option<String>>>>,
        }

        impl NativeChannel for RestartRequiredChannel {
            fn ready(&self) -> bool {
                self.ready_emitted
            }
            fn send_turn(&mut self, turn_key: &str, text: &str) -> Result<u64, E> {
                self.sent_on_models.lock().unwrap().push(self.model.clone());
                self.events.push(ChannelEvent::WriteCompleted {
                    write_id: 1,
                    turn_key: Some(turn_key.to_owned()),
                    outcome: WriteOutcome::Written { bytes: text.len() },
                });
                self.events.push(ChannelEvent::InputAccepted {
                    turn_key: turn_key.to_owned(),
                    native_turn: None,
                });
                self.events.push(ChannelEvent::TurnStarted {
                    turn_key: turn_key.to_owned(),
                    native_turn: None,
                });
                self.events.push(ChannelEvent::FinalResult {
                    turn_key: turn_key.to_owned(),
                    outcome: ChannelTurnOutcome::Completed,
                    result: Some("ok".into()),
                });
                self.events.push(ChannelEvent::TurnEnded {
                    turn_key: turn_key.to_owned(),
                    outcome: ChannelTurnOutcome::Completed,
                    usage: None,
                });
                Ok(1)
            }
            fn interrupt(&mut self, _id: &str) -> Result<u64, E> {
                Ok(2)
            }
            fn permission(
                &mut self,
                _id: &str,
                _decision: ChannelPermissionDecision,
            ) -> Result<u64, E> {
                Ok(3)
            }
            fn apply_runtime_settings(
                &mut self,
                _update: &prismlab_host::RuntimeSettingsUpdate,
            ) -> Result<prismlab_host::LiveSettingsOutcome, E> {
                Ok(prismlab_host::LiveSettingsOutcome {
                    model: Some(prismlab_host::LiveSettingStatus::RequiresRestart),
                    ..Default::default()
                })
            }
            fn poll(&mut self, _limit: usize) -> Result<Vec<ChannelEvent>, E> {
                if !self.ready_emitted {
                    self.ready_emitted = true;
                    return Ok(vec![
                        ChannelEvent::InputReady,
                        ChannelEvent::Ready {
                            native_session: prismlab_domain::NativeSessionId::new(
                                "native-pi-session",
                            )
                            .unwrap(),
                            resumed: false,
                        },
                    ]);
                }
                Ok(std::mem::take(&mut self.events))
            }
            fn shutdown(&mut self) -> Result<ChannelShutdown, E> {
                Ok(ChannelShutdown {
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

        struct ExactResumeFactory {
            sent: Arc<Mutex<Vec<Option<String>>>>,
        }

        impl ChannelFactory for ExactResumeFactory {
            fn availability(&self, _: &AgentInstance) -> Availability {
                Availability {
                    availability: "available",
                    detail: None,
                }
            }
            fn exact_resume(&self, _: &AgentInstance) -> bool {
                true
            }
            fn parks_idle(&self, _: &AgentInstance) -> bool {
                true
            }
            fn start(&mut self, context: &ChannelContext) -> Result<Box<dyn NativeChannel>, E> {
                Ok(Box::new(RestartRequiredChannel {
                    model: context.instance.model.clone(),
                    ready_emitted: false,
                    events: Vec::new(),
                    sent_on_models: self.sent.clone(),
                }))
            }
        }

        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "prismlab-recycle-model-switch-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("work")).unwrap();
        std::fs::create_dir_all(root.join("private")).unwrap();

        let mut owner = ProjectController::open(
            WorkspaceLease::acquire(
                &root.join("work"),
                &root.join("private"),
                prismlab_domain::ProjectId::new("project").unwrap(),
            )
            .unwrap(),
            "Test".into(),
            "user-token".into(),
            Box::new(ExactResumeFactory {
                sent: sent_on_models.clone(),
            }),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap();

        owner
            .put_instance(
                "put-1",
                0,
                AgentInstance {
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    instance_id: "pi-main".into(),
                    version: 0,
                    label: "Pi".into(),
                    runtime: AgentRuntime::Catalog("pi".into()),
                    model: Some("provider/model-a".into()),
                    role_description: None,
                    profile: None,
                },
            )
            .unwrap();
        owner
            .select_coordinator("sel-1", 1, "pi-main", vec![], ControlMode::Automatic)
            .unwrap();

        // Turn 1 runs on model-a and finishes cleanly.
        let version = owner.state().unwrap().version;
        owner.send("msg-1", version, "first turn").unwrap();
        for _ in 0..4 {
            owner.tick().unwrap();
        }
        assert_eq!(
            *sent_on_models.lock().unwrap(),
            vec![Some("provider/model-a".to_owned())]
        );

        // User switches model to model-b while channel is idle; channel reports RequiresRestart.
        owner
            .put_instance(
                "put-2",
                1,
                AgentInstance {
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    instance_id: "pi-main".into(),
                    version: 1,
                    label: "Pi".into(),
                    runtime: AgentRuntime::Catalog("pi".into()),
                    model: Some("provider/model-b".into()),
                    role_description: None,
                    profile: None,
                },
            )
            .unwrap();

        // Turn 2 must silently recycle and resume on model-b instead of answering on model-a.
        let version = owner.state().unwrap().version;
        owner.send("msg-2", version, "second turn").unwrap();
        for _ in 0..4 {
            owner.tick().unwrap();
        }
        assert_eq!(
            *sent_on_models.lock().unwrap(),
            vec![
                Some("provider/model-a".to_owned()),
                Some("provider/model-b".to_owned()),
            ]
        );
        assert!(
            !owner
                .state()
                .unwrap()
                .restart_markers
                .contains_key("pi-main")
        );

        drop(owner);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn native_slash_commands_passthrough_and_live_discovery_work() {
        use std::sync::{Arc, Mutex};

        static NEXT: AtomicU64 = AtomicU64::new(1);
        let sent_prompts: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

        struct SlashSpyChannel {
            sent_ready: bool,
            events: Vec<ChannelEvent>,
            prompts: Arc<Mutex<Vec<String>>>,
        }

        impl NativeChannel for SlashSpyChannel {
            fn ready(&self) -> bool {
                self.sent_ready
            }
            fn send_turn(&mut self, turn_key: &str, text: &str) -> Result<u64, E> {
                self.prompts.lock().unwrap().push(text.to_owned());
                self.events.push(ChannelEvent::WriteCompleted {
                    write_id: 1,
                    turn_key: Some(turn_key.to_owned()),
                    outcome: WriteOutcome::Written { bytes: text.len() },
                });
                self.events.push(ChannelEvent::InputAccepted {
                    turn_key: turn_key.to_owned(),
                    native_turn: None,
                });
                self.events.push(ChannelEvent::TurnStarted {
                    turn_key: turn_key.to_owned(),
                    native_turn: None,
                });
                self.events.push(ChannelEvent::TurnEnded {
                    turn_key: turn_key.to_owned(),
                    outcome: ChannelTurnOutcome::Completed,
                    usage: None,
                });
                Ok(1)
            }
            fn permission(
                &mut self,
                _: &str,
                _: prismlab_host::ChannelPermissionDecision,
            ) -> Result<u64, E> {
                Err(E::InvalidTransition)
            }
            fn interrupt(&mut self, _: &str) -> Result<u64, E> {
                Ok(1)
            }
            fn poll(&mut self, _: usize) -> Result<Vec<ChannelEvent>, E> {
                if !self.sent_ready {
                    self.sent_ready = true;
                    return Ok(vec![
                        ChannelEvent::Ready {
                            native_session: prismlab_domain::NativeSessionId::new(
                                "11111111-1111-4111-8111-111111111111",
                            )
                            .unwrap(),
                            resumed: false,
                        },
                        ChannelEvent::NativeCommandsUpdated {
                            commands: vec![
                                prismlab_host::NativeSlashCommand {
                                    name: "compact".into(),
                                    description: "Live compact".into(),
                                    argument_hint: Some("[focus]".into()),
                                    kind: "command".into(),
                                },
                                prismlab_host::NativeSlashCommand {
                                    name: "custom-audit".into(),
                                    description: "Run workspace audit".into(),
                                    argument_hint: None,
                                    kind: "skill".into(),
                                },
                            ],
                        },
                    ]);
                }
                Ok(std::mem::take(&mut self.events))
            }
            fn shutdown(&mut self) -> Result<ChannelShutdown, E> {
                Ok(ChannelShutdown {
                    events: vec![],
                    leader_exit: None,
                    termination_error: None,
                    wait_error: None,
                    complete: true,
                    timed_out: false,
                    batch_limit_reached: false,
                })
            }
        }

        struct SlashSpyFactory {
            prompts: Arc<Mutex<Vec<String>>>,
        }
        impl ChannelFactory for SlashSpyFactory {
            fn availability(&self, _: &AgentInstance) -> Availability {
                Availability {
                    availability: "available",
                    detail: None,
                }
            }
            fn start(&mut self, _: &ChannelContext) -> Result<Box<dyn NativeChannel>, E> {
                Ok(Box::new(SlashSpyChannel {
                    sent_ready: false,
                    events: Vec::new(),
                    prompts: self.prompts.clone(),
                }))
            }
        }

        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("prismlab-native-slash-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("work")).unwrap();
        std::fs::create_dir_all(root.join("private")).unwrap();

        let mut owner = ProjectController::open(
            WorkspaceLease::acquire(
                &root.join("work"),
                &root.join("private"),
                prismlab_domain::ProjectId::new("project").unwrap(),
            )
            .unwrap(),
            "Test".into(),
            "user-token".into(),
            Box::new(SlashSpyFactory {
                prompts: sent_prompts.clone(),
            }),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap();

        owner
            .put_instance(
                "put-1",
                0,
                AgentInstance {
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    instance_id: "main".into(),
                    version: 0,
                    label: "Claude".into(),
                    runtime: AgentRuntime::Claude,
                    model: None,
                    role_description: None,
                    profile: None,
                },
            )
            .unwrap();
        owner
            .select_coordinator("sel-1", 1, "main", vec![], ControlMode::Automatic)
            .unwrap();

        // Pre-launch baseline includes /compact and standard Claude commands.
        let baseline = owner.coordinator_native_commands();
        assert!(baseline.iter().any(|cmd| cmd.name == "compact"));
        assert!(baseline.iter().any(|cmd| cmd.name == "review"));
        assert_eq!(owner.native_commands_generation(), 0);

        // Turn 1: direct native slash command passes through RAW without Lab envelope.
        let version = owner.state().unwrap().version;
        owner
            .send("msg-1", version, "/compact 只保留接口结论")
            .unwrap();
        owner.tick().unwrap();
        owner.tick().unwrap();

        // Live commands from NativeCommandsUpdated replaced baseline and bumped generation.
        assert_eq!(owner.native_commands_generation(), 1);
        let live = owner.coordinator_native_commands();
        assert_eq!(live.len(), 2);
        assert_eq!(live[0].name, "compact");
        assert_eq!(live[0].description, "Live compact");
        assert_eq!(live[1].name, "custom-audit");
        assert_eq!(live[1].kind, "skill");

        // Turn 2: ordinary prompt after an initial slash command still receives full guidance.
        let version2 = owner.state().unwrap().version;
        owner.send("msg-2", version2, "继续分析代码").unwrap();
        owner.tick().unwrap();
        owner.tick().unwrap();

        let prompts = sent_prompts.lock().unwrap().clone();
        assert_eq!(prompts.len(), 2);
        assert_eq!(prompts[0], "/compact 只保留接口结论");
        assert!(prompts[1].contains("继续分析代码"));
        assert!(prompts[1].contains("Conversation scope:"));

        drop(owner);
        let _ = std::fs::remove_dir_all(root);
    }
}
