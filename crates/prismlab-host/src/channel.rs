//! A native conversation owns one process and explicitly correlated turns.
//! Persistence, budgets, tool authorization and task effects belong to its actor.
//!
//! The protocol drivers (`claude`, `codex`, `acp`, `pi`) translate native frames;
//! this module keeps the shared process, write, permission, turn and shutdown
//! bookkeeping so every driver reports the same facts in the same way.

mod acp;
mod claude;
mod codex;
mod environment;
mod pi;
mod pi_bridge;
mod pi_questions;
mod quota;
mod turn_error;
mod worker;

pub use pi_bridge::*;
pub use worker::SessionWorker;

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::mpsc::RecvTimeoutError,
    time::{Duration, Instant},
};

use prismlab_domain::NativeSessionId;
use prismlab_runtime::process::{
    ManagedProcess, ProcessExit, ProcessSpec, ShutdownReport, Stream, TransportError,
    TransportEvent, WriteOutcome,
};
use serde_json::Value;

use crate::{
    AcpAgentInfo, ChannelError, ChannelEvent, ChannelLaunch, ChannelLaunchPolicy,
    ChannelPermissionDecision, ChannelRuntime, ChannelShutdown, ChannelTurnOutcome,
    NativeControlMode, NativeModelReport,
};

/// Per-protocol state. Each driver owns only its native correlation data.
enum Driver {
    Codex(Box<codex::CodexState>),
    Claude(Box<claude::ClaudeState>),
    Acp(Box<acp::AcpState>),
    Pi(Box<pi::PiState>),
}

impl Driver {
    fn codex(&mut self) -> &mut codex::CodexState {
        match self {
            Self::Codex(state) => state,
            _ => unreachable!("Codex handler on another protocol"),
        }
    }

    fn claude(&mut self) -> &mut claude::ClaudeState {
        match self {
            Self::Claude(state) => state,
            _ => unreachable!("Claude handler on another protocol"),
        }
    }

    fn acp(&mut self) -> &mut acp::AcpState {
        match self {
            Self::Acp(state) => state,
            _ => unreachable!("ACP handler on another protocol"),
        }
    }

    fn pi(&mut self) -> &mut pi::PiState {
        match self {
            Self::Pi(state) => state,
            _ => unreachable!("Pi handler on another protocol"),
        }
    }
}

struct ActiveTurn {
    key: String,
    native: Option<String>,
    accepted: bool,
    started: bool,
    assistant_seen: bool,
    stream_message: Option<String>,
}

/// Lab stop requests by turn. A request never ends a turn by itself; it only
/// decides how a later native error, cancellation or abort of that exact turn
/// is recorded: `Interrupted`. A native success still wins the race and stays
/// `Completed`. A stop whose write positively never happened is withdrawn,
/// since it cannot explain how the turn ended.
#[derive(Default)]
struct StopRequests {
    turns: BTreeSet<String>,
    /// A Written or Indeterminate receipt remains evidence even if a later
    /// stop of the same turn is positively NotWritten.
    observed: BTreeSet<String>,
    /// Interrupt write IDs and their turns, until their write result arrives.
    writes: BTreeMap<u64, String>,
}

impl StopRequests {
    fn requested(&mut self, write: u64, turn: &str) {
        self.writes.insert(write, turn.to_owned());
        self.turns.insert(turn.to_owned());
    }

    fn write_completed(&mut self, write: u64, outcome: &WriteOutcome) {
        let Some(turn) = self.writes.remove(&write) else {
            return;
        };
        // A late receipt still goes to the caller, but cannot revive evidence
        // of a turn whose outcome was already published.
        if !self.turns.contains(&turn) {
            return;
        }
        if matches!(outcome, WriteOutcome::NotWritten) {
            if !self.observed.contains(&turn) && !self.writes.values().any(|other| *other == turn) {
                self.turns.remove(&turn);
            }
        } else {
            self.observed.insert(turn);
        }
    }

    fn awaiting_write(&self, turn: &str) -> bool {
        self.turns.contains(turn)
            && !self.observed.contains(turn)
            && self.writes.values().any(|pending| pending == turn)
    }

    fn outcome(&mut self, turn: &str, outcome: ChannelTurnOutcome) -> ChannelTurnOutcome {
        self.observed.remove(turn);
        if self.turns.remove(turn) && outcome == ChannelTurnOutcome::Failed {
            ChannelTurnOutcome::Interrupted
        } else {
            outcome
        }
    }
}

/// One already-observed native failure waiting only for local stop write
/// facts. Raw frames/stderr are not retained; `error` is the bounded TurnError
/// produced at the native terminal boundary, never a later stderr snapshot.
struct PendingFailure {
    turn_key: String,
    usage: Option<Value>,
    error: Option<ChannelEvent>,
}

enum PendingPermission {
    Codex {
        id: prismlab_runtime::codex::RequestId,
        turn: String,
        mcp_item: Option<String>,
        answered: bool,
    },
    Claude {
        id: String,
        turn: String,
        answered: bool,
    },
    Acp(acp::AcpPermission),
}

impl PendingPermission {
    fn answered(&self) -> bool {
        match self {
            Self::Codex { answered, .. } | Self::Claude { answered, .. } => *answered,
            Self::Acp(permission) => permission.answered,
        }
    }

    fn mark_answered(&mut self) {
        match self {
            Self::Codex { answered, .. } | Self::Claude { answered, .. } => *answered = true,
            Self::Acp(permission) => permission.answered = true,
        }
    }

    fn turn(&self) -> &str {
        match self {
            Self::Codex { turn, .. } | Self::Claude { turn, .. } => turn,
            Self::Acp(permission) => &permission.turn,
        }
    }
}

/// No discovery, configuration reads or model calls occur until the explicit
/// `spawn` method is authorized by the caller's policy.
pub struct SessionChannel {
    plan: ChannelLaunch,
    process: ManagedProcess,
    driver: Driver,
    ready: bool,
    poisoned: bool,
    native: Option<NativeSessionId>,
    native_announced: bool,
    startup_failure_reported: bool,
    active: Option<ActiveTurn>,
    compacting: bool,
    compaction_write: Option<u64>,
    used_turns: BTreeSet<String>,
    finished_turns: BTreeSet<String>,
    stops: StopRequests,
    pending_failure: Option<PendingFailure>,
    permissions: BTreeMap<String, PendingPermission>,
    writes: BTreeMap<u64, Option<String>>,
    steering_writes: BTreeMap<
        u64,
        (
            prismlab_runtime::codex::RequestId,
            String,
            crate::ChannelSteeringTarget,
        ),
    >,
    next_request: u64,
    output: VecDeque<ChannelEvent>,
    stdout_closed: bool,
    stderr_closed: bool,
    writer_closed: bool,
    exit: Option<ProcessExit>,
    exit_reported: bool,
    graceful_shutdown: bool,
    /// Failure evidence (native error text, stderr tail) of the active turn.
    failure: turn_error::TurnFailure,
    /// Bounded stderr emitted before the first native session is announced.
    startup_stderr: Vec<u8>,
    secret_forms: Vec<String>,
    header_observation: Option<crate::NativeHeaderObservation>,
    header_pending: Option<crate::NativeHeaderPendingRead>,
    /// When the native process last wrote a protocol frame, whether or not
    /// that frame became an event (a streamed tool-input fragment does not).
    last_frame: Option<Instant>,
    /// A definite auth/quota/model error stopped this process. Completion is
    /// reported only after a native terminal response or confirmed pipe exit.
    action_failure: Option<String>,
}

impl std::fmt::Debug for SessionChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionChannel")
            .field("runtime", &self.plan.runtime)
            .field("ready", &self.ready)
            .field("needs_reconciliation", &self.poisoned)
            .field("active", &self.active.is_some())
            .finish_non_exhaustive()
    }
}

impl SessionChannel {
    pub fn spawn(
        plan: ChannelLaunch,
        policy: &dyn ChannelLaunchPolicy,
    ) -> Result<Self, ChannelError> {
        Self::spawn_with_resources(plan, policy, None)
    }

    pub fn spawn_with_resources(
        plan: ChannelLaunch,
        policy: &dyn ChannelLaunchPolicy,
        resources: Option<crate::agent_config::resources::PreparedResources>,
    ) -> Result<Self, ChannelError> {
        Self::spawn_with_header_secrets(plan, policy, resources, None)
    }

    /// Opaque header material is consumed before the first native frame. It
    /// never enters the serializable launch plan or native prompt.
    pub fn spawn_with_header_secrets(
        mut plan: ChannelLaunch,
        policy: &dyn ChannelLaunchPolicy,
        resources: Option<crate::agent_config::resources::PreparedResources>,
        headers: Option<crate::NativeHeaderInputs>,
    ) -> Result<Self, ChannelError> {
        let pinned_secrets = resources
            .as_ref()
            .map(|value| value.secrets.clone())
            .unwrap_or_default();
        validate_launch(&plan)?;
        if let Some(resources) = &resources
            && (!matches!(plan.runtime, ChannelRuntime::Codex)
                || resources
                    .root
                    .file_name()
                    .is_none_or(|name| name != "pinned-skills")
                || resources
                    .root
                    .parent()
                    .and_then(|path| path.canonicalize().ok())
                    != plan.private_state.canonicalize().ok()
                || resources
                    .skills
                    .iter()
                    .any(|skill| !skill.path.starts_with(&resources.root)))
        {
            return Err(ChannelError::InvalidLaunch);
        }
        policy
            .authorize_channel(&plan)
            .map_err(|_| ChannelError::LaunchDenied)?;
        plan.environment = environment::prepare(&plan.runtime, &plan.environment, |key| {
            std::env::var_os(key)
        })?;
        let mut secrets = turn_error::launch_secrets(&plan);
        secrets.extend(pinned_secrets.iter().cloned());
        let mut secret_forms = turn_error::secret_forms(&secrets);
        let (header_observation, header_pending) = if let Some(headers) = headers {
            for secrets in headers.secrets {
                let mut values = Vec::new();
                secrets.extend_redaction_values(&mut values);
                turn_error::extend_explicit_secret_forms(&mut secret_forms, &values);
            }
            (Some(headers.observation), headers.pending)
        } else {
            (None, None)
        };
        if let ChannelRuntime::PiRpc(launch) = &plan.runtime {
            pi::check_configuration(launch)?;
        }
        let (driver, initialize) = match &plan.runtime {
            ChannelRuntime::Codex => {
                let (mut state, frame) = codex::CodexState::start()?;
                state.init_launch_options(&plan.codex_thread_options);
                state.set_pinned(resources);
                (Driver::Codex(Box::new(state)), frame)
            }
            ChannelRuntime::Claude { native_session } => {
                let initial_effort = extract_claude_effort_arg(&plan.arguments);
                let (state, frame) = claude::ClaudeState::start(native_session, initial_effort)?;
                (Driver::Claude(Box::new(state)), frame)
            }
            ChannelRuntime::Acp(launch) => {
                let (state, frame) = acp::AcpState::start(launch, &plan.runtime_version);
                (Driver::Acp(Box::new(state)), frame)
            }
            ChannelRuntime::PiRpc(launch) => {
                let (state, frame) = pi::PiState::start(launch);
                (Driver::Pi(Box::new(state)), frame)
            }
        };
        let mut spec = ProcessSpec::new(&plan.executable, &plan.cwd);
        for arg in &plan.arguments {
            spec = spec.arg(arg);
        }
        for key in environment::removals(&plan.runtime) {
            spec = spec.env_remove(key);
        }
        for (key, value) in &plan.environment {
            spec = spec.env(key, value);
        }
        if matches!(plan.runtime, ChannelRuntime::PiRpc(_)) {
            spec = spec.pi_rpc_stdout();
        }
        let mut process = ManagedProcess::spawn(spec, plan.limits)?;
        let initialize_write = match process.send_json(&initialize) {
            Ok(write) => write.get(),
            Err(error) => return Err(process.startup_failed(error).into()),
        };
        Ok(Self {
            plan,
            process,
            driver,
            ready: false,
            poisoned: false,
            native: None,
            native_announced: false,
            startup_failure_reported: false,
            active: None,
            compacting: false,
            compaction_write: None,
            used_turns: BTreeSet::new(),
            finished_turns: BTreeSet::new(),
            stops: StopRequests::default(),
            pending_failure: None,
            permissions: BTreeMap::new(),
            writes: BTreeMap::from([(initialize_write, None)]),
            steering_writes: BTreeMap::new(),
            next_request: 2,
            output: VecDeque::new(),
            stdout_closed: false,
            stderr_closed: false,
            writer_closed: false,
            exit: None,
            exit_reported: false,
            graceful_shutdown: false,
            failure: turn_error::TurnFailure::default(),
            startup_stderr: Vec::new(),
            secret_forms,
            header_observation,
            header_pending,
            last_frame: None,
            action_failure: None,
        })
    }

    fn startup_failed(self, cause: TransportError) -> ChannelError {
        self.process.startup_failed(cause).into()
    }

    /// When the native process last wrote a protocol frame. A long generation
    /// streams frames that produce no event, so this, not the event stream,
    /// says whether the process is still alive and talking.
    pub fn last_frame(&self) -> Option<Instant> {
        self.last_frame
    }

    /// When the native side last announced, in the current turn, that it was
    /// retrying a failed model request. Frames keep arriving while it does,
    /// so the stream alone does not show that nothing is being produced.
    pub fn last_retry(&self) -> Option<Instant> {
        self.failure.retried()
    }

    pub fn retry_progress(&self) -> Option<crate::NativeRetryProgress> {
        self.failure.retry_progress()
    }

    pub fn is_ready(&self) -> bool {
        self.ready && !self.poisoned && self.exit.is_none()
    }

    pub fn owned_process(&self) -> prismlab_runtime::process::OwnedProcessView {
        self.process.owned_process()
    }

    pub fn native_session(&self) -> Option<&NativeSessionId> {
        self.native.as_ref()
    }

    pub fn header_observation(&self) -> Option<crate::NativeHeaderObservation> {
        self.header_observation.clone()
    }

    fn resolve_header_selection(&mut self, report: &crate::NativeModelReport) {
        if report
            .provider
            .as_ref()
            .is_none_or(|provider| provider.trim().is_empty())
        {
            return;
        }
        let Some(pending) = self.header_pending.take() else {
            return;
        };
        let Some(observation) = &mut self.header_observation else {
            return;
        };
        observation
            .gaps
            .retain(|gap| *gap != crate::NativeHeaderGap::SelectionUnknown);
        match pending.resolve(report) {
            Ok(secrets) => {
                observation.gaps.extend(
                    secrets
                        .gaps()
                        .iter()
                        .copied()
                        .map(crate::NativeHeaderGap::from),
                );
                let mut values = Vec::new();
                secrets.extend_redaction_values(&mut values);
                turn_error::extend_explicit_secret_forms(&mut self.secret_forms, &values);
            }
            Err(gap) => observation.gaps.push(gap),
        }
        observation.gaps.sort();
        observation.gaps.dedup();
    }

    pub fn active_turn_key(&self) -> Option<&str> {
        self.active.as_ref().map(|turn| turn.key.as_str())
    }

    /// Whether this open channel supports explicit active compaction.
    pub fn supports_compaction(&self) -> bool {
        match &self.driver {
            Driver::Codex(_) | Driver::Pi(_) => true,
            Driver::Claude(_) => claude::is_automatic_launch(&self.plan.arguments),
            Driver::Acp(_) => false,
        }
    }

    /// Whether an explicitly requested compaction is currently in flight.
    pub fn is_compacting(&self) -> bool {
        self.compacting
    }

    /// Requests active context compaction on an idle, ready channel.
    /// Completion is reported asynchronously via `ChannelEvent::ContextCompacted`
    /// or `ChannelEvent::CompactionFailed`.
    pub fn compact(&mut self) -> Result<u64, ChannelError> {
        if self.poisoned {
            return Err(ChannelError::NeedsReconciliation);
        }
        if !self.is_ready() {
            return Err(ChannelError::NotReady);
        }
        if self.active.is_some() || self.pending_failure.is_some() || self.compacting {
            return Err(ChannelError::TurnActive);
        }
        if !self.supports_compaction() {
            return Err(ChannelError::Unsupported);
        }
        let request_id = self.request_id()?;
        let write = match &self.driver {
            Driver::Codex(_) => self.codex_compact(request_id)?,
            Driver::Pi(_) => self.pi_compact(request_id)?,
            Driver::Claude(_) => self.claude_compact()?,
            Driver::Acp(_) => return Err(ChannelError::Unsupported),
        };
        self.compacting = true;
        self.compaction_write = Some(write);
        self.writes.insert(write, None);
        Ok(write)
    }

    pub fn steering_target(&self) -> Option<crate::ChannelSteeringTarget> {
        if !self.is_ready() || !matches!(&self.driver, Driver::Codex(state) if state.can_steer()) {
            return None;
        }
        let turn = self.active.as_ref()?;
        if !turn.accepted || self.stops.turns.contains(&turn.key) {
            return None;
        }
        Some(crate::ChannelSteeringTarget {
            turn_key: turn.key.clone(),
            native_session: self.native.clone()?,
            native_turn: turn.native.clone()?,
        })
    }

    pub fn steer(
        &mut self,
        input_id: &str,
        target: &crate::ChannelSteeringTarget,
        text: &str,
    ) -> Result<u64, ChannelError> {
        if input_id.trim().is_empty() || input_id.len() > 512 || text.trim().is_empty() {
            return Err(ChannelError::InvalidInput);
        }
        if self.steering_target().as_ref() != Some(target) {
            return Err(ChannelError::TurnNotActive);
        }
        let request_id = self.request_id()?;
        let write = self.codex_steer(request_id, input_id, target, text)?;
        self.steering_writes.insert(
            write,
            (
                prismlab_runtime::codex::RequestId::Integer(request_id),
                input_id.into(),
                target.clone(),
            ),
        );
        Ok(write)
    }

    /// The ACP `initialize` facts once observed; `None` for other protocols.
    pub fn acp_agent(&self) -> Option<&AcpAgentInfo> {
        match &self.driver {
            Driver::Acp(state) => state.agent(),
            _ => None,
        }
    }

    /// Exact record reported by Pi's `get_state`, for a trusted actor to retain
    /// with the UUID for future recovery. Never a directory scan or a path to
    /// expose in public snapshots/diagnostic logs. `None` on other protocols.
    pub fn pi_session_record(&self) -> Option<&std::path::Path> {
        match &self.driver {
            Driver::Pi(state) => state.session_record(),
            _ => None,
        }
    }

    /// What the Codex/Claude handshake, the ACP session response or the Pi
    /// `get_state` handshake reported about this session's model, once
    /// observed; `None` before that.
    pub fn native_model(&self) -> Option<NativeModelReport> {
        match &self.driver {
            Driver::Codex(state) => state.native_model(),
            Driver::Claude(state) => state.native_model(),
            Driver::Acp(state) => state.native_model(),
            Driver::Pi(state) => state.native_model(),
        }
    }

    pub fn reasoning_options(&self) -> Option<crate::NativeReasoningOptions> {
        if self.poisoned {
            return None;
        }
        match &self.driver {
            Driver::Acp(state) => state.reasoning_options(),
            Driver::Pi(state) => state.reasoning_options(),
            _ => None,
        }
    }

    pub fn native_model_options(&self) -> Option<crate::NativeModelOptions> {
        match &self.driver {
            Driver::Acp(state) => state.native_model_options(),
            _ => None,
        }
    }
    pub fn native_mode_options(&self) -> Option<crate::NativeModeOptions> {
        match &self.driver {
            Driver::Acp(state) => state.native_mode_options(),
            _ => None,
        }
    }
    pub fn background_work(&self) -> Option<bool> {
        match &self.driver {
            Driver::Claude(state) => state.background_work(),
            _ => None,
        }
    }

    pub fn pinned_report(&self) -> Option<crate::PinnedResourceReport> {
        match &self.driver {
            Driver::Codex(state) => state.pinned_report(),
            _ => None,
        }
    }

    /// The caller first commits a new turn/delivery. A queue receipt does not
    /// prove a pipe write or a native input acknowledgement.
    pub fn send_turn(&mut self, turn_key: &str, text: &str) -> Result<u64, ChannelError> {
        if self.poisoned {
            return Err(ChannelError::NeedsReconciliation);
        }
        if !self.is_ready() {
            return Err(ChannelError::NotReady);
        }
        if self.active.is_some() || self.pending_failure.is_some() || self.compacting {
            return Err(ChannelError::TurnActive);
        }
        if turn_key.trim().is_empty() || turn_key.len() > 512 || text.trim().is_empty() {
            return Err(ChannelError::InvalidInput);
        }
        if self.used_turns.contains(turn_key) {
            return Err(ChannelError::DuplicateTurn);
        }
        let request_id = self.request_id()?;
        let write = match &self.driver {
            Driver::Codex(_) => self.codex_send_turn(request_id, turn_key, text)?,
            Driver::Claude(_) => self.claude_send_turn(text)?,
            Driver::Acp(_) => self.acp_send_turn(request_id, text)?,
            Driver::Pi(_) => self.pi_send_turn(request_id, turn_key, text)?,
        };
        self.writes.insert(write, Some(turn_key.to_owned()));
        self.used_turns.insert(turn_key.to_owned());
        self.active = Some(ActiveTurn {
            key: turn_key.to_owned(),
            native: None,
            accepted: false,
            started: false,
            assistant_seen: false,
            stream_message: None,
        });
        self.failure.begin(turn_key);
        Ok(write)
    }

    /// Applies updated model and/or reasoning effort settings to an open session
    /// without restarting its process whenever supported by the native protocol.
    pub fn apply_runtime_settings(
        &mut self,
        update: &crate::RuntimeSettingsUpdate,
    ) -> Result<crate::LiveSettingsOutcome, ChannelError> {
        if self.poisoned || self.exit.is_some() {
            return Err(ChannelError::NeedsReconciliation);
        }
        if !self.is_ready() {
            // Codex transmits model/effort/serviceTier inline on every `turn/start`,
            // so explicit overrides can be captured even during thread warmup.
            if matches!(self.driver, Driver::Codex(_)) {
                return Ok(self.codex_apply_runtime_settings(update));
            }
            return Err(ChannelError::NotReady);
        }
        match &self.driver {
            Driver::Codex(_) => Ok(self.codex_apply_runtime_settings(update)),
            Driver::Claude(_) => self.claude_apply_runtime_settings(update),
            Driver::Pi(_) => self.pi_apply_runtime_settings(update),
            Driver::Acp(_) => self.acp_apply_runtime_settings(update),
        }
    }

    /// True while a live settings RPC (model, reasoning effort, or flag
    /// update) is still awaiting protocol acknowledgement or queued for
    /// immediate idle dispatch.
    pub fn live_settings_pending(&self) -> bool {
        match &self.driver {
            Driver::Pi(_) => self.pi_live_settings_pending(),
            Driver::Acp(_) => self.acp_live_settings_pending(),
            Driver::Claude(_) => self.claude_live_settings_pending(),
            Driver::Codex(_) => false,
        }
    }

    /// Dispatches any idle queued live settings updates if the runtime is
    /// ready and no conflicting settings RPC is in flight.
    pub fn flush_pending_settings(&mut self) {
        match &self.driver {
            Driver::Pi(_) => self.pi_flush_pending_settings(),
            Driver::Acp(_) => self.acp_flush_pending_settings(),
            Driver::Claude(_) => self.claude_flush_pending_settings(),
            Driver::Codex(_) => {}
        }
    }

    /// Marks in-flight or queued live settings updates as failed after an ACK
    /// timeout so callers never proceed on a stale runtime configuration.
    pub fn fail_pending_live_settings(&mut self) {
        match &self.driver {
            Driver::Pi(_) => self.pi_fail_pending_live_settings(),
            Driver::Acp(_) => self.acp_fail_pending_live_settings(),
            Driver::Claude(_) => self.claude_fail_pending_live_settings(),
            Driver::Codex(_) => {}
        }
    }

    /// Applies a Fine/Automatic change to this running native channel.
    /// Returns `true` when its process must be closed and resumed under the
    /// same registered native session before another turn is admitted. An
    /// active Claude/ACP operation returns `TurnActive` for the adapter to queue
    /// until the channel is idle.
    pub fn update_control_mode(&mut self, mode: NativeControlMode) -> Result<bool, ChannelError> {
        if self.poisoned || self.exit.is_some() {
            return Err(ChannelError::NeedsReconciliation);
        }
        if !self.is_ready() {
            return Err(ChannelError::NotReady);
        }
        match &self.plan.runtime {
            ChannelRuntime::Codex => {
                self.driver.codex().update_control_mode(mode);
                return Ok(false);
            }
            ChannelRuntime::PiRpc(_) => return Ok(false),
            ChannelRuntime::Claude { .. } | ChannelRuntime::Acp(_) => {}
        }
        if self.control_mode_deferred(mode)
            || self.active.is_some()
            || self.compacting
            || self.pending_failure.is_some()
        {
            return Err(ChannelError::TurnActive);
        }
        match &self.plan.runtime {
            ChannelRuntime::Claude { .. }
                if mode == NativeControlMode::Fine
                    && claude::is_bypass_permissions_launch(&self.plan.arguments) =>
            {
                Ok(true)
            }
            ChannelRuntime::Claude { .. } => {
                self.claude_update_control_mode(mode)?;
                Ok(false)
            }
            ChannelRuntime::Acp(_) => Ok(true),
            ChannelRuntime::Codex | ChannelRuntime::PiRpc(_) => unreachable!(),
        }
    }

    pub(super) fn control_mode_update_pending(&self) -> bool {
        matches!(&self.driver, Driver::Claude(state) if state.permission_mode_update_pending())
    }

    pub(super) fn fail_control_mode_update(&mut self) {
        if self.control_mode_update_pending() {
            self.fault("native_permission_mode_unconfirmed");
        }
    }

    pub(super) fn control_mode_deferred(&self, mode: NativeControlMode) -> bool {
        matches!(&self.plan.runtime, ChannelRuntime::Claude { .. })
            && (self.active.is_some() || self.compacting || self.pending_failure.is_some())
            || matches!(&self.plan.runtime, ChannelRuntime::Acp(_))
                && (self.active.is_some() || self.compacting || self.pending_failure.is_some())
                && self.driver_mode_restart_required(mode)
    }

    fn driver_mode_restart_required(&self, mode: NativeControlMode) -> bool {
        match &self.plan.runtime {
            ChannelRuntime::Acp(_) => true,
            ChannelRuntime::Claude { .. } => {
                mode == NativeControlMode::Fine
                    && claude::is_bypass_permissions_launch(&self.plan.arguments)
            }
            ChannelRuntime::Codex | ChannelRuntime::PiRpc(_) => false,
        }
    }

    /// Requests a stop of the active turn and returns the control write ID.
    /// The turn still ends only with its native terminal event; after this
    /// request a native error, cancellation or abort of it is reported as
    /// `Interrupted`, while a native success stays `Completed`.
    pub fn interrupt(&mut self, turn_key: &str) -> Result<u64, ChannelError> {
        self.interrupt_with_question_writer(turn_key, |process, frame| {
            process
                .send_json(frame)
                .map(|id| id.get())
                .map_err(ChannelError::from)
        })
    }

    fn interrupt_with_question_writer(
        &mut self,
        turn_key: &str,
        question_write: impl FnMut(&mut ManagedProcess, &Value) -> Result<u64, ChannelError>,
    ) -> Result<u64, ChannelError> {
        if self.active_turn_key() != Some(turn_key) {
            return Err(ChannelError::TurnNotActive);
        }
        let request_id = self.request_id()?;
        let write = match &self.driver {
            Driver::Codex(_) => self.codex_interrupt(request_id)?,
            Driver::Claude(_) => self.claude_interrupt(request_id)?,
            Driver::Acp(_) => self.acp_interrupt(turn_key)?,
            Driver::Pi(_) => self.pi_interrupt(request_id)?,
        };
        self.writes.insert(write, Some(turn_key.to_owned()));
        self.stops.requested(write, turn_key);
        if matches!(self.driver, Driver::Pi(_))
            && let Err(error) = self.pi_cancel_questions_using(question_write)
        {
            // The caller did not receive this write ID. Keep the successful
            // first step as a control receipt, never an ordinary prompt one.
            self.writes.insert(write, None);
            return Err(error);
        }
        Ok(write)
    }

    pub fn answer_permission(
        &mut self,
        request_id: &str,
        decision: ChannelPermissionDecision,
    ) -> Result<u64, ChannelError> {
        self.permission_with_reason(request_id, decision, None)
    }

    /// A denial reason is carried by Claude's native permission response.
    /// Other protocols keep their original one-shot decision payload.
    pub fn permission_with_reason(
        &mut self,
        request_id: &str,
        decision: ChannelPermissionDecision,
        reason: Option<&str>,
    ) -> Result<u64, ChannelError> {
        if self.poisoned && decision == ChannelPermissionDecision::AllowOnce {
            return Err(ChannelError::NeedsReconciliation);
        }
        let permission = self
            .permissions
            .get(request_id)
            .ok_or(ChannelError::UnknownPermission)?;
        if permission.answered() {
            return Err(ChannelError::UnknownPermission);
        }
        match (&self.driver, permission) {
            (Driver::Codex(_), PendingPermission::Codex { .. }) => {
                self.codex_answer(request_id, decision)
            }
            (Driver::Claude(_), PendingPermission::Claude { .. }) => {
                self.claude_answer(request_id, decision, reason)
            }
            (Driver::Acp(_), PendingPermission::Acp(_)) => self.acp_answer(request_id, decision),
            _ => Err(ChannelError::UnknownPermission),
        }
    }

    /// Reply to a user decision, never a tool permission. Only a driver with
    /// an exact pending native question can accept this response.
    pub fn answer_question(
        &mut self,
        request_id: &str,
        answer: crate::ChannelQuestionAnswer,
    ) -> Result<u64, ChannelError> {
        if self.poisoned || !self.is_ready() {
            return Err(ChannelError::NeedsReconciliation);
        }
        if self
            .active_turn_key()
            .is_some_and(|key| self.stops.turns.contains(key))
        {
            return Err(ChannelError::TurnNotActive);
        }
        match self.driver {
            Driver::Pi(_) => self.pi_answer_question(request_id, answer),
            Driver::Codex(_) => self.codex_answer_question(request_id, answer),
            Driver::Acp(_) => self.acp_answer_question(request_id, answer),
            _ => Err(ChannelError::UnknownQuestion),
        }
    }

    /// Bounded consumption; a caller that is not ready to persist more events
    /// should stop polling and let the transport apply pipe backpressure.
    pub fn poll(&mut self, max_events: usize, timeout: Duration) -> Vec<ChannelEvent> {
        if max_events == 0 {
            return Vec::new();
        }
        let started = Instant::now();
        let mut output = Vec::new();
        let mut consumed = 0;
        while output.len() < max_events {
            if let Some(event) = self.output.pop_front() {
                output.push(event);
                continue;
            }
            if consumed >= max_events {
                break;
            }
            let mut wait = if output.is_empty() {
                timeout.saturating_sub(started.elapsed())
            } else {
                Duration::ZERO
            };
            // A driver deadline (handshake bound, replay quiet period) must
            // be observed even while the native peer stays silent.
            let deadline = self.driver_deadline();
            if let Some(deadline) = deadline {
                wait = wait.min(deadline.saturating_duration_since(Instant::now()));
            }
            match self.process.recv_timeout(wait) {
                Ok(event) => {
                    consumed += 1;
                    self.consume_transport(event);
                }
                Err(RecvTimeoutError::Timeout) if deadline.is_some() => {
                    self.driver_tick();
                    if self.output.is_empty() {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
            }
        }
        self.driver_tick();
        self.observe_exit();
        while output.len() < max_events {
            match self.output.pop_front() {
                Some(event) => output.push(event),
                None => break,
            }
        }
        self.scrub_output(&mut output);
        output
    }

    /// Shutdown is batched just like the underlying process. The owning actor
    /// keeps consuming/repeating until complete, including any final messages.
    pub fn shutdown(&mut self, timeout: Duration) -> ChannelShutdown {
        if let Driver::Codex(state) = &mut self.driver {
            state.pinned_stop();
        }
        if self.is_ready() && self.active.is_none() && !self.compacting {
            self.graceful_shutdown = true;
        }
        self.ready = false;
        // Graceful: close stdin, wait a bounded grace, then end the owned
        // process tree. Agents that ignore stdin closure are still reaped.
        let mut report = if self.graceful_shutdown && !self.poisoned {
            self.process.shutdown_after_input_close(timeout)
        } else {
            self.process.shutdown(timeout)
        };
        for event in std::mem::take(&mut report.events) {
            self.consume_transport(event);
        }
        self.exit = report.leader_exit;
        self.observe_exit();
        let mut events = self.output.drain(..).collect::<Vec<_>>();
        self.scrub_output(&mut events);
        shutdown_report(report, events)
    }

    /// The owning actor still applies its normal content/path redaction. This
    /// first exit removes exact launch capabilities even when a native shell
    /// prints a bare token without a recognisable credential label.
    fn scrub_output(&self, events: &mut [ChannelEvent]) {
        let header_gap = self
            .header_observation
            .as_ref()
            .is_some_and(crate::NativeHeaderObservation::incomplete);
        if self.secret_forms.is_empty() && !header_gap {
            return;
        }
        let scrub = |text: &mut String| *text = turn_error::scrub_forms(text, &self.secret_forms);
        for event in events {
            match event {
                ChannelEvent::AssistantText { text, .. }
                | ChannelEvent::Reasoning { text, .. }
                | ChannelEvent::ToolOutput { text, .. } => scrub(text),
                ChannelEvent::PlanUpdated { steps, .. } => {
                    for step in steps {
                        scrub(&mut step.text);
                    }
                }
                ChannelEvent::Unassociated { payload } if header_gap => {
                    // An unowned or undecodable native frame can echo a
                    // configuration or error body. Keep a fixed audit fact,
                    // not unknown header bytes in the activity journal.
                    *payload = serde_json::json!({"type":"native_unassociated_header_capture_gap","phase":"native_protocol"});
                }
                ChannelEvent::ToolObserved { payload, .. }
                | ChannelEvent::PermissionRequested { payload, .. }
                | ChannelEvent::Unassociated { payload } => {
                    turn_error::scrub_value(payload, &self.secret_forms)
                }
                ChannelEvent::NativeBackgroundUpdated { update, .. } => {
                    if let Some(task) = &mut update.task {
                        let original = task.clone();
                        scrub(&mut task.native_task_id);
                        if let Some(kind) = &mut task.task_type {
                            scrub(kind);
                        }
                        if let Some(id) = &mut task.tool_use_id {
                            scrub(id);
                        }
                        if *task != original {
                            update.task = None;
                            update.incomplete = true;
                        }
                    }
                }
                ChannelEvent::NativeQuotaUpdated { update, .. } => quota::scrub(update, scrub),
                ChannelEvent::FinalResult {
                    result: Some(text), ..
                } => scrub(text),
                ChannelEvent::TurnError { error, .. }
                | ChannelEvent::StartupFailed {
                    error: Some(error), ..
                } => {
                    if header_gap && !matches!(error.source, crate::TurnErrorSource::Local) {
                        error.message = None;
                    } else if let Some(text) = &mut error.message {
                        scrub(text);
                    }
                }
                ChannelEvent::QuestionRequested {
                    question, input, ..
                } => {
                    scrub(question);
                    match input {
                        crate::ChannelQuestionInput::Select { options } => {
                            options.iter_mut().for_each(&scrub)
                        }
                        crate::ChannelQuestionInput::Input { placeholder } => {
                            if let Some(text) = placeholder {
                                scrub(text);
                            }
                        }
                        crate::ChannelQuestionInput::Form { questions } => {
                            for field in questions {
                                scrub(&mut field.header);
                                scrub(&mut field.question);
                                for option in field.options.iter_mut().flatten() {
                                    scrub(&mut option.label);
                                    scrub(&mut option.description);
                                }
                            }
                        }
                    }
                }
                ChannelEvent::LiveSettingRejected {
                    reason: Some(text), ..
                } => scrub(text),
                ChannelEvent::CompactionFailed { reason } => {
                    if header_gap {
                        *reason = "上下文压缩失败（详情已按配置保护规则省略）".into();
                    } else {
                        scrub(reason);
                    }
                }
                _ => {}
            }
        }
    }

    fn request_id(&mut self) -> Result<i64, ChannelError> {
        let id = i64::try_from(self.next_request).map_err(|_| ChannelError::NeedsReconciliation)?;
        self.next_request = self
            .next_request
            .checked_add(1)
            .ok_or(ChannelError::NeedsReconciliation)?;
        Ok(id)
    }

    /// A fresh channel-scoped permission identity, never the native one.
    fn permission_id(&mut self) -> Option<String> {
        let id = format!("permission-{}", self.next_request);
        self.request_id().ok().map(|_| id)
    }

    fn fault(&mut self, code: &'static str) {
        self.poisoned = true;
        if self.compacting {
            self.fail_compaction(format!("原生通道协议或传输异常 ({code})"));
        }
        self.output.push_back(ChannelEvent::Diagnostic { code });
    }

    fn diagnostic(&mut self, code: &'static str) {
        self.output.push_back(ChannelEvent::Diagnostic { code });
    }

    pub(super) fn complete_compaction(&mut self) {
        self.compacting = false;
        self.compaction_write = None;
        self.output
            .push_back(ChannelEvent::ContextCompacted { turn_key: None });
    }

    pub(super) fn fail_compaction(&mut self, reason: String) {
        self.compacting = false;
        self.compaction_write = None;
        match &mut self.driver {
            Driver::Codex(state) => state.clear_compaction(),
            Driver::Pi(state) => state.clear_compaction(),
            Driver::Claude(state) => state.clear_compaction(),
            Driver::Acp(_) => {}
        }
        self.output.push_back(ChannelEvent::CompactionFailed {
            reason: sanitize_compaction_reason(&reason),
        });
    }

    fn write_control(&mut self, frame: Value) {
        self.write_control_for(frame, None);
    }

    fn write_control_for(&mut self, frame: Value, turn: Option<String>) {
        match self.process.send_json(&frame) {
            Ok(id) => {
                self.writes.insert(id.get(), turn);
            }
            Err(_) => self.fault("native_control_write_failed"),
        }
    }

    /// Sends one answer for a still-pending permission of the active turn.
    /// The caller commits its codec state only after this succeeds.
    fn send_permission_reply(
        &mut self,
        request_id: &str,
        turn: &str,
        frame: &Value,
    ) -> Result<u64, ChannelError> {
        if self.active_turn_key() != Some(turn) {
            return Err(ChannelError::TurnNotActive);
        }
        let write = self.process.send_json(frame)?.get();
        self.permissions
            .get_mut(request_id)
            .expect("validated permission")
            .mark_answered();
        self.writes.insert(write, Some(turn.to_owned()));
        Ok(write)
    }

    fn consume_transport(&mut self, event: TransportEvent) {
        let before = self.output.len();
        let retry_before = self.failure.retried();
        if matches!(event, TransportEvent::Stdout(_)) {
            self.last_frame = Some(Instant::now());
        }
        match event {
            TransportEvent::Stdout(frame) => match &self.driver {
                Driver::Codex(_) => self.codex_frame(frame),
                Driver::Claude(_) => self.claude_frame(frame),
                Driver::Acp(_) => self.acp_frame(frame),
                Driver::Pi(_) => self.pi_frame(frame),
            },
            TransportEvent::WriteCompleted { id, outcome } => {
                if let Some((request, input_id, target)) = self.steering_writes.remove(&id.get()) {
                    if matches!(outcome, WriteOutcome::NotWritten) {
                        // A successful native response can precede a delayed
                        // write receipt. It already retired the request.
                        if self.codex_steer_not_written(&request).is_err() {
                            self.fault("native_steering_request_reconciliation_failed");
                        }
                    } else if matches!(outcome, WriteOutcome::Indeterminate { .. }) {
                        self.fault("native_steering_write_requires_reconciliation");
                    }
                    self.output.push_back(ChannelEvent::SteeringWriteCompleted {
                        write_id: id.get(),
                        input_id,
                        target,
                        outcome,
                    });
                    return;
                }
                if matches!(self.driver, Driver::Pi(_))
                    && self.pi_skills_write_completed(id.get(), &outcome)
                {
                    return;
                }
                let turn_key = self.writes.remove(&id.get()).flatten();
                let is_compaction_write = self.compaction_write == Some(id.get());
                if is_compaction_write {
                    self.compaction_write = None;
                    if !matches!(outcome, WriteOutcome::Written { .. }) && self.compacting {
                        self.fail_compaction("上下文压缩指令未能写入原生进程".into());
                    }
                }
                if let Driver::Codex(state) = &mut self.driver {
                    state.pinned_written(turn_key.as_deref(), &outcome);
                }
                if let Driver::Pi(state) = &mut self.driver
                    && let Some(turn) = state.question_stop_writes.remove(&id.get())
                    && !matches!(outcome, WriteOutcome::Written { .. })
                {
                    self.output
                        .push_back(ChannelEvent::QuestionStopFailed { turn_key: turn });
                }
                let unpoisoned_compaction_not_written =
                    is_compaction_write && matches!(outcome, WriteOutcome::NotWritten);
                if !matches!(outcome, WriteOutcome::Written { .. })
                    && !unpoisoned_compaction_not_written
                {
                    self.fault("native_write_requires_reconciliation");
                }
                self.stops.write_completed(id.get(), &outcome);
                self.output.push_back(ChannelEvent::WriteCompleted {
                    write_id: id.get(),
                    turn_key,
                    outcome,
                });
                self.settle_pending_failure();
            }
            TransportEvent::StreamClosed(Stream::Stdout) => self.stdout_closed = true,
            TransportEvent::StreamClosed(Stream::Stderr) => self.stderr_closed = true,
            TransportEvent::WriterClosed => {
                self.writer_closed = true;
                if self.pending_failure.is_some() {
                    // WriterClosed follows its receipts on the same queue. A
                    // missing receipt is not proof that the stop was unwritten.
                    self.fault("native_write_requires_reconciliation");
                }
            }
            TransportEvent::Stderr(bytes) => {
                if !self.native_announced {
                    const STARTUP_STDERR_WINDOW: usize = 8 * 1024;
                    self.startup_stderr.extend_from_slice(&bytes);
                    if self.startup_stderr.len() > STARTUP_STDERR_WINDOW {
                        let mut cut = self.startup_stderr.len() - STARTUP_STDERR_WINDOW;
                        if let Some(line) = self.startup_stderr[cut..]
                            .iter()
                            .position(|byte| *byte == b'\n')
                        {
                            cut += line + 1;
                        }
                        self.startup_stderr.drain(..cut);
                    }
                }
                self.failure.stderr(&bytes);
                self.output.push_back(ChannelEvent::Diagnostic {
                    code: "native_stderr_output",
                })
            }
            TransportEvent::FrameError(error) => {
                self.fault("native_output_unreadable");
                if !self.ready && !self.native_announced && self.active.is_none() {
                    let message = match error {
                        prismlab_runtime::FrameError::TooLarge => format!(
                            "{error} (max_frame_bytes={})",
                            self.plan.limits.max_frame_bytes
                        ),
                        _ => error.to_string(),
                    };
                    self.startup_diagnostic(error.diagnostic_code(), Some(message));
                }
            }
            TransportEvent::ReadError { stream, kind } => {
                self.fault("native_output_unreadable");
                if !self.ready && !self.native_announced && self.active.is_none() {
                    let code = match stream {
                        Stream::Stdout => "native_stdout_read_failed",
                        Stream::Stderr => "native_stderr_read_failed",
                    };
                    self.startup_diagnostic(code, Some(format!("{code} ({kind:?})")));
                }
            }
            TransportEvent::StdoutBytes(_) => {
                self.fault("native_output_unreadable");
                if !self.ready && !self.native_announced && self.active.is_none() {
                    self.startup_diagnostic("native_stdout_format_mismatch", None);
                }
            }
        }
        if retry_before == self.failure.retried()
            && self.output.iter().skip(before).any(|event| {
                matches!(
                    event,
                    ChannelEvent::AssistantText { .. }
                        | ChannelEvent::Reasoning { .. }
                        | ChannelEvent::ToolObserved { .. }
                        | ChannelEvent::PlanUpdated { .. }
                )
            })
        {
            self.failure.retry_finished();
        }
    }

    fn driver_deadline(&self) -> Option<Instant> {
        match &self.driver {
            Driver::Codex(state) if self.exit.is_none() => state.pinned_deadline(),
            Driver::Acp(state) if self.exit.is_none() => state.deadline(),
            Driver::Pi(state) if self.exit.is_none() => state.deadline(),
            _ => None,
        }
    }

    fn driver_tick(&mut self) {
        if matches!(self.driver, Driver::Codex(_)) && self.exit.is_none() {
            self.codex_pinned_tick();
        } else if matches!(self.driver, Driver::Acp(_)) && self.exit.is_none() {
            self.acp_tick();
        } else if matches!(self.driver, Driver::Pi(_)) && self.exit.is_none() {
            self.pi_tick();
        }
    }

    fn mark_started(&mut self, key: &str) {
        if let Some(turn) = &mut self.active
            && turn.key == key
            && !turn.started
        {
            turn.started = true;
            self.output.push_back(ChannelEvent::TurnStarted {
                turn_key: key.to_owned(),
                native_turn: turn.native.clone(),
            });
        }
    }

    fn assistant_text(&mut self, key: &str, id: &str, text: &str, delta: bool) {
        if let Some(turn) = &mut self.active
            && turn.key == key
        {
            turn.assistant_seen = true;
        }
        self.output.push_back(ChannelEvent::AssistantText {
            turn_key: key.to_owned(),
            message_id: id.to_owned(),
            text: text.to_owned(),
            delta,
        });
    }

    fn end_turn(&mut self, key: String, outcome: ChannelTurnOutcome, usage: Option<Value>) {
        let outcome = if self.action_failure.as_deref() == Some(key.as_str()) {
            ChannelTurnOutcome::Failed
        } else {
            outcome
        };
        if !self.finished_turns.insert(key.clone()) {
            return;
        }
        let defer = outcome == ChannelTurnOutcome::Failed && self.stops.awaiting_write(&key);
        let outcome = if defer {
            outcome
        } else {
            self.stops.outcome(&key, outcome)
        };
        if matches!(self.driver, Driver::Pi(_)) {
            self.pi_close_questions(&key, None);
        }
        if matches!(self.driver, Driver::Codex(_)) {
            self.codex_close_questions(&key, None);
        }
        if matches!(self.driver, Driver::Acp(_)) {
            self.acp_close_questions(&key);
        }
        match &mut self.driver {
            Driver::Codex(state) => state.turn_ended(&key),
            Driver::Acp(state) => state.turn_ended(&key),
            Driver::Pi(state) => state.turn_ended(&key),
            Driver::Claude(_) => {}
        }
        let resolved: Vec<_> = self
            .permissions
            .iter()
            .filter_map(|(id, permission)| (permission.turn() == key).then_some(id.clone()))
            .collect();
        for id in resolved {
            // Codex retires all server requests as soon as its terminal frame
            // is decoded. Close our published decision without sending an
            // answer to a request the native side no longer accepts.
            let native_retired = self.exit.is_some() && self.writer_closed
                || matches!((&self.driver, &self.permissions[&id]),
                (Driver::Codex(state), PendingPermission::Codex { id, .. })
                    if !state.request_pending(id));
            if !self.permissions[&id].answered() && !native_retired {
                let answered = if matches!(self.permissions[&id], PendingPermission::Acp(_)) {
                    self.acp_cancel_permission(&id)
                } else {
                    self.answer_permission(&id, ChannelPermissionDecision::Deny)
                };
                if answered.is_err() {
                    self.fault("native_terminal_permission_unresolved");
                }
            }
            self.permissions.remove(&id);
            self.output.push_back(ChannelEvent::PermissionResolved {
                turn_key: key.clone(),
                request_id: id,
            });
        }
        if self.active_turn_key() == Some(key.as_str()) {
            self.active = None;
        }
        // Flush deferred mid-turn model/effort/flag switches AFTER clearing
        // `self.active`, so flush guards see the channel as idle.
        self.flush_pending_settings();
        let error = self.failure_event(&key, outcome);
        if defer {
            // Native lifetime cleanup above happens once, now. Only the public
            // failure/interruption classification waits for the stop receipt.
            if self.pending_failure.is_some() {
                self.fault("native_turn_unowned");
                return;
            }
            self.pending_failure = Some(PendingFailure {
                turn_key: key,
                usage,
                error,
            });
            if self.writer_closed {
                self.fault("native_write_requires_reconciliation");
            }
            return;
        }
        if let Some(error) = error {
            self.output.push_back(error);
        }
        self.output.push_back(ChannelEvent::TurnEnded {
            turn_key: key,
            outcome,
            usage,
        });
    }

    fn settle_pending_failure(&mut self) {
        if self
            .pending_failure
            .as_ref()
            .is_some_and(|pending| self.stops.awaiting_write(&pending.turn_key))
        {
            return;
        }
        let Some(pending) = self.pending_failure.take() else {
            return;
        };
        let outcome = self
            .stops
            .outcome(&pending.turn_key, ChannelTurnOutcome::Failed);
        if outcome == ChannelTurnOutcome::Failed
            && let Some(error) = pending.error
        {
            self.output.push_back(error);
        }
        self.output.push_back(ChannelEvent::TurnEnded {
            turn_key: pending.turn_key,
            outcome,
            usage: pending.usage,
        });
    }

    fn observe_exit(&mut self) {
        match self.process.try_wait() {
            Ok(exit) => {
                self.exit = exit;
                if exit.is_some() {
                    // Once the leader exited there can be no further input.
                    // Release the writer sender so its final receipts drain;
                    // retaining it would postpone ProcessExited indefinitely.
                    self.process.close_stdin();
                    if matches!(self.driver, Driver::Acp(_)) {
                        self.acp_leader_exited();
                    } else if matches!(self.driver, Driver::Pi(_)) {
                        self.pi_leader_exited();
                    }
                }
            }
            Err(_) => self.fault("native_exit_observation_failed"),
        }
        if let Some(exit) = self.exit
            && self.stdout_closed
            && self.stderr_closed
            && self.writer_closed
            && !self.exit_reported
        {
            if let Some(turn) = self.active_turn_key().map(str::to_owned)
                && self.action_failure.as_deref() == Some(turn.as_str())
            {
                self.end_turn(turn, ChannelTurnOutcome::Failed, None);
            }
            if self.compacting {
                self.fail_compaction("原生进程在上下文压缩完成前退出".into());
            }
            self.exit_reported = true;
            self.ready = false;
            if let Driver::Codex(state) = &mut self.driver {
                for payload in state.drain_pending() {
                    self.output
                        .push_back(ChannelEvent::Unassociated { payload });
                }
            }
            self.output.push_back(ChannelEvent::ProcessExited(exit));
        }
    }
}

/// Bound and strip control characters from native compaction failure text.
pub(super) fn sanitize_compaction_reason(reason: &str) -> String {
    const MAX_REASON_CHARS: usize = 512;
    let cleaned: String = reason
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let trimmed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.is_empty() {
        return "上下文压缩失败".into();
    }
    let mut out = String::new();
    for (index, ch) in trimmed.chars().enumerate() {
        if index >= MAX_REASON_CHARS {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// A model or provider identifier a native handshake reported: a non-empty
/// string of at most 256 characters without control characters. Any other
/// value counts as not reported rather than being repaired or guessed.
fn native_identifier(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| {
            !text.trim().is_empty()
                && text.chars().count() <= 256
                && !text.chars().any(char::is_control)
        })
        .map(str::to_owned)
}

/// A token count a native frame reported: a non-negative integer within the
/// JavaScript safe-integer range, so the web view shows it exactly. Anything
/// else counts as not reported.
fn safe_count(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .filter(|count| *count <= 9_007_199_254_740_991)
}

fn shutdown_report(report: ShutdownReport, events: Vec<ChannelEvent>) -> ChannelShutdown {
    ChannelShutdown {
        events,
        leader_exit: report.leader_exit,
        termination_error: report.termination_error,
        wait_error: report.wait_error,
        complete: report.leader_exit.is_some()
            && report.stdout_closed
            && report.stderr_closed
            && report.writer_closed
            && report.termination_error.is_none()
            && report.wait_error.is_none(),
        timed_out: report.timed_out,
        batch_limit_reached: report.batch_limit_reached,
    }
}

fn validate_launch(plan: &ChannelLaunch) -> Result<(), ChannelError> {
    if !plan.executable.is_absolute()
        || !plan.cwd.is_absolute()
        || !plan.private_state.is_absolute()
        || plan.attempt.trim().is_empty()
        || plan.runtime_version.trim().is_empty()
    {
        return Err(ChannelError::InvalidLaunch);
    }
    let cwd = plan
        .cwd
        .canonicalize()
        .map_err(|_| ChannelError::InvalidLaunch)?;
    let state = plan
        .private_state
        .canonicalize()
        .map_err(|_| ChannelError::InvalidLaunch)?;
    if cwd.starts_with(&state) || state.starts_with(&cwd) {
        return Err(ChannelError::InvalidLaunch);
    }
    match &plan.runtime {
        ChannelRuntime::Claude { native_session } => {
            if plan
                .resume_native
                .as_ref()
                .is_some_and(|id| id != native_session)
            {
                return Err(ChannelError::InvalidLaunch);
            }
        }
        ChannelRuntime::Acp(launch) => acp::validate(plan, launch)?,
        ChannelRuntime::PiRpc(launch) => pi::validate(plan, launch)?,
        ChannelRuntime::Codex => {}
    }
    codex::validate_thread_options(&plan.codex_thread_options)
}

fn extract_claude_effort_arg(arguments: &[std::ffi::OsString]) -> Option<String> {
    arguments
        .windows(2)
        .find_map(|pair| {
            (pair[0] == "--effort")
                .then(|| pair[1].to_str().map(str::to_owned))
                .flatten()
        })
        .or_else(|| {
            arguments.iter().find_map(|arg| {
                arg.to_str()
                    .and_then(|s| s.strip_prefix("--effort="))
                    .map(str::to_owned)
            })
        })
}

#[cfg(test)]
#[path = "tests/channel_stop.rs"]
mod stop_order_tests;
#[cfg(test)]
#[path = "tests/channel.rs"]
mod tests;

#[cfg(test)]
mod compaction_fault_tests {
    use super::*;
    use crate::ChannelLaunchDenied;
    use prismlab_domain::{InstanceId, SessionId};
    use prismlab_runtime::process::WriteId;
    use serde_json::json;
    use std::{
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    static SERIAL: AtomicU64 = AtomicU64::new(0);

    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            assert_eq!(self.0.parent(), Some(std::env::temp_dir().as_path()));
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    struct Permit;
    impl ChannelLaunchPolicy for Permit {
        fn authorize_channel(&self, _: &ChannelLaunch) -> Result<(), ChannelLaunchDenied> {
            Ok(())
        }
    }

    fn open_idle_codex() -> (Temp, SessionChannel) {
        let root = Temp(std::env::temp_dir().join(format!(
            "prismlab-compaction-fault-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        )));
        let work = root.0.join("work");
        let private = root.0.join("private");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&private).unwrap();
        let executable = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("examples")
            .join(if cfg!(windows) {
                "channel_fixture.exe"
            } else {
                "channel_fixture"
            });
        let plan = ChannelLaunch {
            lab_session: SessionId::new("session").unwrap(),
            attempt: "attempt".into(),
            instance: InstanceId::new("codex").unwrap(),
            runtime: ChannelRuntime::Codex,
            runtime_version: "synthetic".into(),
            executable,
            arguments: vec!["codex-approval".into(), "hold".into()],
            environment: vec![],
            cwd: work,
            private_state: private,
            resume_native: None,
            codex_thread_options: Default::default(),
            limits: Default::default(),
        };
        let mut channel = SessionChannel::spawn(plan, &Permit).unwrap();
        let until = Instant::now() + Duration::from_secs(8);
        while !channel.is_ready() {
            assert!(Instant::now() < until);
            channel.poll(128, Duration::from_millis(20));
        }
        channel.output.clear();
        (root, channel)
    }

    fn take_write_receipt(channel: &mut SessionChannel, expected_id: u64) -> WriteId {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            assert!(Instant::now() < until);
            match channel.process.recv_timeout(Duration::from_millis(20)) {
                Ok(TransportEvent::WriteCompleted { id, outcome }) if id.get() == expected_id => {
                    assert!(matches!(outcome, WriteOutcome::Written { .. }));
                    return id;
                }
                Ok(event) => channel.consume_transport(event),
                Err(RecvTimeoutError::Timeout) => {}
                Err(error) => panic!("synthetic writer exited before receipt: {error:?}"),
            }
        }
    }

    fn shutdown(channel: &mut SessionChannel) {
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let report = channel.shutdown(Duration::from_millis(100));
            if report.complete {
                return;
            }
            assert!(Instant::now() < until);
        }
    }

    #[test]
    fn protocol_and_frame_faults_during_compaction_emit_compaction_failed_and_clear_compacting() {
        for (fault_event, expected_code) in [
            (
                TransportEvent::FrameError(prismlab_runtime::FrameError::InvalidJson),
                "native_output_unreadable",
            ),
            (
                TransportEvent::Stdout(json!({"id": 999999, "result": {}})),
                "native_protocol_error",
            ),
        ] {
            let (_root, mut channel) = open_idle_codex();
            let write_id = channel.compact().unwrap();
            let id = take_write_receipt(&mut channel, write_id);
            channel.consume_transport(TransportEvent::WriteCompleted {
                id,
                outcome: WriteOutcome::Written { bytes: 64 },
            });
            channel.output.clear();
            assert!(channel.is_compacting());

            channel.consume_transport(fault_event);

            assert!(!channel.is_compacting());
            assert!(channel.compaction_write.is_none());
            assert!(channel.poisoned);
            assert!(!channel.is_ready());

            let events: Vec<_> = channel.output.drain(..).collect();
            let failed_reasons = events
                .iter()
                .filter_map(|event| match event {
                    ChannelEvent::CompactionFailed { reason } => Some(reason.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(failed_reasons.len(), 1);
            assert!(failed_reasons[0].contains(expected_code));
            assert!(events.iter().any(|event| matches!(
                event,
                ChannelEvent::Diagnostic { code } if *code == expected_code
            )));

            shutdown(&mut channel);
        }
    }

    #[test]
    fn unwritten_compaction_write_emits_compaction_failed_without_poisoning_channel() {
        let (_root, mut channel) = open_idle_codex();
        let write_id = channel.compact().unwrap();
        let id = take_write_receipt(&mut channel, write_id);
        channel.output.clear();
        assert!(channel.is_compacting());
        assert!(channel.is_ready());

        channel.consume_transport(TransportEvent::WriteCompleted {
            id,
            outcome: WriteOutcome::NotWritten,
        });

        assert!(!channel.is_compacting());
        assert!(channel.compaction_write.is_none());
        assert!(!channel.poisoned);
        assert!(channel.is_ready());

        let events: Vec<_> = channel.output.drain(..).collect();
        let failed_count = events
            .iter()
            .filter(|event| matches!(event, ChannelEvent::CompactionFailed { .. }))
            .count();
        assert_eq!(failed_count, 1);
        assert!(!events.iter().any(|event| matches!(
            event,
            ChannelEvent::Diagnostic {
                code: "native_write_requires_reconciliation"
            }
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            ChannelEvent::WriteCompleted {
                write_id: actual,
                turn_key: None,
                outcome: WriteOutcome::NotWritten,
            } if *actual == write_id
        )));
        shutdown(&mut channel);

        // Contrast: Indeterminate write still poisons the channel while emitting
        // CompactionFailed exactly once.
        let (_root2, mut ind_channel) = open_idle_codex();
        let ind_write = ind_channel.compact().unwrap();
        let ind_id = take_write_receipt(&mut ind_channel, ind_write);
        ind_channel.output.clear();
        ind_channel.consume_transport(TransportEvent::WriteCompleted {
            id: ind_id,
            outcome: WriteOutcome::Indeterminate {
                bytes_confirmed: 0,
                kind: std::io::ErrorKind::BrokenPipe,
            },
        });
        assert!(!ind_channel.is_compacting());
        assert!(ind_channel.poisoned);
        assert!(!ind_channel.is_ready());
        let ind_events: Vec<_> = ind_channel.output.drain(..).collect();
        assert_eq!(
            ind_events
                .iter()
                .filter(|event| matches!(event, ChannelEvent::CompactionFailed { .. }))
                .count(),
            1
        );
        assert!(ind_events.iter().any(|event| matches!(
            event,
            ChannelEvent::Diagnostic {
                code: "native_write_requires_reconciliation"
            }
        )));
        shutdown(&mut ind_channel);
    }
}
