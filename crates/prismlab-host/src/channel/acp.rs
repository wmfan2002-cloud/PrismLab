//! Generic Agent Client Protocol (v1/v2) driver: JSON-RPC 2.0 over stdio.
//!
//! Only the subset PrismLab uses is modelled and unknown fields are tolerated.
//! The client offers no file-system or terminal capability, only authenticates
//! through fixed non-interactive methods for reviewed peers, answers approval
//! requests with single-use choices, and drops vendor payloads unless a small
//! explicitly reviewed extension handler consumes protocol state.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    time::{Duration, Instant},
};

use prismlab_domain::NativeSessionId;
use serde_json::{Map, Value, json};

use super::{
    PendingPermission, SessionChannel,
    turn_error::{Draft, Rank, error_lines, error_text, retryable},
};
use crate::{
    AcpAgentInfo, AcpLaunch, AcpReplayLimits, ChannelError, ChannelEvent, ChannelLaunch,
    ChannelPermissionDecision, ChannelPlanStep, ChannelPlanStepStatus, ChannelQuestionAnswer,
    ChannelQuestionInput, ChannelTurnOutcome, NativeModelReport, TurnErrorCategory,
    agent_config::AntigravityAuthMode,
};

#[path = "acp_amp.rs"]
mod amp;
#[path = "acp_antigravity.rs"]
mod antigravity;
#[path = "acp_auth.rs"]
mod auth;
#[path = "acp_lab_shell.rs"]
mod lab_shell;
#[path = "acp_mode.rs"]
mod mode_selection;
#[path = "acp_model.rs"]
mod model_selection;
#[path = "acp_reasoning.rs"]
mod reasoning_selection;

/// PrismLab implements ACP protocol versions 1 and 2. Send the newest version
/// understood by this client; servers may negotiate back to v1.
const PROTOCOL_VERSION: u64 = 2;
const AUTH_REQUIRED: i64 = -32000;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
/// Retained assistant text used to synthesize one turn's FinalResult.
const MAX_RESULT_BYTES: usize = 8 * 1024 * 1024;
const MAX_IDENTIFIER: usize = 256;
const MAX_OPTIONS: usize = 32;
const MAX_AUTH_METHODS: usize = 32;
/// Launch bounds keep every deadline representable as an `Instant`.
const MAX_LAUNCH_WAIT: Duration = Duration::from_secs(24 * 60 * 60);
const TOOL_KINDS: &[&str] = &[
    "read",
    "edit",
    "delete",
    "move",
    "search",
    "execute",
    "think",
    "fetch",
    "switch_mode",
    "other",
];
/// Session state/advisories, never conversation content. An agent may send it at any
/// time, so it is not evidence that a prompt was received either.
const STATE_UPDATES: &[&str] = &[
    "available_commands_update",
    "current_mode_update",
    "config_option_update",
    "session_info_update",
    "usage_update",
    "notice",
];
/// Echoes the input (or replays history): receipt evidence, never displayed.
const USER_ECHO: &str = "user_message_chunk";
const CONTENT_UPDATES: &[&str] = &[
    USER_ECHO,
    "agent_message_chunk",
    "agent_thought_chunk",
    "tool_call",
    "tool_call_update",
    "plan",
];
const TOOL_FIELDS: &[&str] = &[
    "kind",
    "title",
    "status",
    "locations",
    "rawInput",
    "rawOutput",
    "content",
];
/// The todo tool OpenCode keeps its plan with (R4, OpenCode 1.19.3: no ACP
/// `plan` update was sent). Its `rawInput.todos` becomes the turn's plan.
const PLAN_TOOL: &str = "todowrite";
// Qwen 0.28.4 defers session/new MCP tools behind tool_search. Keep its
// native settings intact and make the discovery path explicit; alwaysLoadTools
// is a settings-file field, not an ACP McpServer field (Gugu Qwen bundle).
const QWEN_LAB_TOOL_GUIDANCE: &str = "PrismLab MCP tools may be deferred by Qwen. If a required Lab tool is absent from your tool list, use the native tool_search/ToolSearch to find it on the prismlab server (for example lab_submit), then invoke the discovered tool using its returned name and schema. A written summary does not submit the task.";
// Grok Build exposes session/new MCP tools through its deferred `search_tool`
// and `use_tool` catalog using `prismlab__<tool>` qualified names.
const GROK_LAB_TOOL_GUIDANCE: &str = "PrismLab MCP tools are exposed in Grok Build through deferred MCP discovery. Use `search_tool` (for example query \"prismlab\") to discover Lab tools, then invoke them with `use_tool` using the qualified name `prismlab__<tool_name>` (such as `prismlab__lab_adopt_revision` and `prismlab__lab_submit`). A written summary does not submit the task.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Request {
    Initialize,
    Authenticate,
    NewSession,
    LoadSession,
    ResumeSession,
    SetModel,
    SetLegacyModel,
    SetMode,
    SetLegacyMode,
    SetReasoning,
    SetSessionOptions,
    SetCodebuddyBypass,
    Prompt,
}

#[derive(Debug, Clone, Copy)]
enum Phase {
    /// `initialize`, `session/new`, or model configuration awaits its response.
    Handshake {
        deadline: Instant,
    },
    /// `session/load` history replay: counted and bounded, never surfaced.
    /// After the response, Ready waits for a quiet period without updates.
    Loading {
        deadline: Instant,
        events: usize,
        bytes: usize,
        settle_at: Option<Instant>,
    },
    Ready,
    Failed,
}

enum Reply<'a> {
    Result(&'a Value),
    /// The JSON-RPC error code and its whole `error` object.
    Error(i64, &'a Value),
    Malformed,
}

pub(super) struct AcpPermission {
    /// The agent's JSON-RPC request id, echoed verbatim in the answer.
    id: Value,
    pub(super) turn: String,
    allow: String,
    deny: Option<String>,
    pub(super) answered: bool,
}

struct Tool {
    turn: String,
    open: bool,
    snapshot: Map<String, Value>,
    /// A `todowrite` call started while its turn had no native `plan`
    /// update: shown as that turn's plan, not as a tool.
    plan: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiveAcpKind {
    Model,
    LegacyModel,
    Reasoning,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SegmentKind {
    Message,
    Reasoning,
}

/// Assistant text since the turn's most recent tool event; with no tool
/// event this is all assistant text of the turn.
#[derive(Default)]
struct FinalText {
    text: String,
    overflow: bool,
}

impl FinalText {
    fn push(&mut self, chunk: &str) {
        if self.overflow {
            return;
        }
        if self.text.len().saturating_add(chunk.len()) > MAX_RESULT_BYTES {
            self.overflow = true;
            self.text = String::new();
        } else {
            self.text.push_str(chunk);
        }
    }
}

pub(super) struct AcpState {
    handshake_timeout: Duration,
    replay: AcpReplayLimits,
    mcp_servers: Value,
    resume_record: Option<PathBuf>,
    resume_method: crate::AcpResumeMethod,
    resume_load_fallback: bool,
    phase: Phase,
    session: Option<String>,
    agent: Option<AcpAgentInfo>,
    requests: BTreeMap<i64, Request>,
    /// Grok's extension may complete a prompt through a notification instead
    /// of returning the JSON-RPC response. Ignore a later matching response.
    grok_completed_requests: BTreeSet<i64>,
    final_text: FinalText,
    /// Evidence produced by the current prompt, not its terminal response or
    /// the echoed user input. State activity need not contain assistant text.
    turn_activity: bool,
    turn_output: bool,
    /// Current content segment: (channel item id, native id, content kind).
    segment: Option<(String, Option<String>, SegmentKind)>,
    segments: u64,
    /// Tools stay bound to the turn that started them.
    tools: BTreeMap<String, Tool>,
    /// Native Antigravity `interaction_*` questions awaiting a single user/coordinator selection.
    questions: BTreeMap<String, antigravity::PendingQuestion>,
    tree_terminated: bool,
    /// A non-retried error object arrived in an update of this turn.
    errored: Option<String>,
    /// The turn that received a native `plan` update; it takes precedence
    /// over a plan read from a todo tool.
    native_plan: Option<String>,
    /// The session's model as the `session/new` or `session/load` response
    /// reported it (`models.currentModelId`, else the model config option).
    model: Option<String>,
    requested_model: Option<String>,
    legacy_model_selection: bool,
    model_menu: Option<crate::NativeModelOptions>,
    requested_mode: Option<String>,
    mode_option: Result<mode_selection::ModeOption, &'static str>,
    mode_menu: Option<crate::NativeModeOptions>,
    kiro_policy_preset: bool,
    model_option: Result<model_selection::ModelOption, &'static str>,
    /// Exact native thought-level selector value requested at launch.
    requested_effort: Option<String>,
    /// True when the native session binds/persists a model (`fast-agent`).
    model_binding: bool,
    /// Initial unpinned model & reasoning option observed when handshake became ready.
    baseline_model: Option<String>,
    baseline_reasoning: Option<String>,
    /// In-flight post-handshake live settings updates mapped by JSON-RPC request id.
    live_requests: BTreeMap<i64, (LiveAcpKind, String)>,
    /// Live switches queued while an active turn is running or chained after `SetModel`.
    pending_model: Option<(String, String, model_selection::Selector)>,
    pending_effort: Option<String>,
    reasoning_option: Result<reasoning_selection::ReasoningOption, &'static str>,
    reasoning_observed: bool,
    reasoning_current_confirmed: bool,
    amp_session_options: bool,
    /// Lab tools through the shell client: prompts carry its guidance.
    lab_shell_cli: bool,
    lab_shell_guided: bool,
    /// Native slash commands advertised via `available_commands_update`.
    available_commands: Vec<crate::NativeSlashCommand>,
    /// True when the peer advertises `compress` without `compact` (e.g. Qwen).
    compress_replaces_compact: bool,
    amp_values: Option<[String; 2]>,
    amp_option: usize,
    /// The session's cumulative USD cost from the latest `usage_update` of
    /// the active turn (turn key, amount).
    session_cost: Option<(String, f64)>,
    /// Exact record, session-scoped replay, or typed session state. Needed for
    /// peers whose known load implementation can return success for a miss.
    load_confirmed: bool,
    /// Confirmed per-session CodeBuddy permission option, never a CLI flag.
    codebuddy_bypass_confirmed: bool,
}

impl AcpState {
    pub(super) fn start(launch: &AcpLaunch, runtime_version: &str) -> (Self, Value) {
        let mcp_servers = launch
            .mcp_servers
            .iter()
            .map(|server| {
                json!({
                    "name": server.name,
                    "command": server.command.to_string_lossy(),
                    "args": server.args,
                    "env": server.env.iter()
                        .map(|(name, value)| json!({"name": name, "value": value}))
                        .collect::<Vec<_>>(),
                })
            })
            .collect();
        let client_info = if launch.agent == "antigravity"
            && antigravity::needs_zed_client_info(runtime_version)
        {
            json!({
                "name": "zed",
                "version": "0.0.0"
            })
        } else {
            json!({
                "name": "prismlab",
                "title": "PrismLab",
                "version": env!("CARGO_PKG_VERSION")
            })
        };
        let mut frame = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": PROTOCOL_VERSION,
                "clientCapabilities": {
                    "fs": {"readTextFile": false, "writeTextFile": false},
                    "terminal": false
                },
                "clientInfo": client_info
            }
        });
        if launch.agent == "grok-build" {
            frame["params"]["_meta"] = json!({"clientType": "extension"});
        }
        let state = Self {
            handshake_timeout: launch.handshake_timeout,
            replay: launch.replay,
            mcp_servers: Value::Array(mcp_servers),
            resume_record: launch.resume_record.clone(),
            resume_method: launch.resume_method,
            resume_load_fallback: false,
            phase: Phase::Handshake {
                deadline: Instant::now() + launch.handshake_timeout,
            },
            session: None,
            agent: None,
            requests: BTreeMap::from([(1, Request::Initialize)]),
            grok_completed_requests: BTreeSet::new(),
            final_text: FinalText::default(),
            turn_activity: false,
            turn_output: false,
            errored: None,
            native_plan: None,
            model: None,
            requested_model: launch.requested_model.clone(),
            legacy_model_selection: launch.legacy_model_selection,
            model_menu: None,
            requested_mode: launch.requested_mode.clone(),
            mode_option: Err("acp_mode_selection_unsupported"),
            mode_menu: None,
            kiro_policy_preset: launch.kiro_policy_preset,
            model_option: Err("acp_model_selection_unsupported"),
            requested_effort: launch.requested_effort.clone(),
            model_binding: launch.model_binding.is_some(),
            baseline_model: None,
            baseline_reasoning: None,
            live_requests: BTreeMap::new(),
            pending_model: None,
            pending_effort: None,
            reasoning_option: Err("acp_reasoning_not_advertised"),
            reasoning_observed: false,
            reasoning_current_confirmed: false,
            amp_session_options: launch.amp_session_options,
            lab_shell_cli: launch.lab_shell_cli,
            lab_shell_guided: false,
            available_commands: Vec::new(),
            compress_replaces_compact: false,
            amp_values: None,
            amp_option: 0,
            session_cost: None,
            load_confirmed: false,
            codebuddy_bypass_confirmed: false,
            segment: None,
            segments: 0,
            tools: BTreeMap::new(),
            questions: BTreeMap::new(),
            tree_terminated: false,
        };
        (state, frame)
    }

    pub(super) fn agent(&self) -> Option<&AcpAgentInfo> {
        self.agent.as_ref()
    }

    /// The session's model once the session is ready; ACP names no provider.
    pub(super) fn native_model(&self) -> Option<NativeModelReport> {
        matches!(self.phase, Phase::Ready).then(|| NativeModelReport {
            reasoning_effort: self
                .reasoning_option
                .as_ref()
                .ok()
                .filter(|_| self.reasoning_current_confirmed)
                .map(|option| option.current.clone()),
            // amp-mode confirms routing preference, not the underlying model.
            model: if self.amp_session_options {
                None
            } else {
                self.model.clone()
            },
            provider: None,
        })
    }

    pub(super) fn reasoning_options(&self) -> Option<crate::NativeReasoningOptions> {
        self.reasoning_observed.then(|| {
            self.reasoning_option.as_ref().map_or_else(
                |_| crate::NativeReasoningOptions {
                    model: self.model.clone(),
                    current: None,
                    options: Vec::new(),
                    selectable: false,
                },
                |option| {
                    let mut snapshot = option.snapshot(self.model.clone());
                    if !self.reasoning_current_confirmed {
                        snapshot.current = None;
                    }
                    snapshot
                },
            )
        })
    }

    pub(super) fn native_model_options(&self) -> Option<crate::NativeModelOptions> {
        self.model_menu.clone()
    }

    fn observe_model(&mut self, result: &Value) {
        if result.get("configOptions").is_some() || result.get("models").is_some() {
            if let Some(model) = session_model(result) {
                self.model = Some(model);
            }
            let live_selector = self.legacy_model_selection || matches!(self.phase, Phase::Ready);
            self.model_menu = model_selection::menu(result, live_selector);
            let target = self.requested_model.as_deref().unwrap_or("");
            self.model_option = model_selection::selection(result, target, live_selector);
        }
    }

    pub(super) fn native_mode_options(&self) -> Option<crate::NativeModeOptions> {
        self.mode_menu.clone()
    }

    fn observe_mode(&mut self, result: &Value) {
        if result.get("configOptions").is_none() && result.get("modes").is_none() {
            return;
        }
        if let Some(menu) = mode_selection::menu(result) {
            self.mode_menu = Some(menu);
        }
        if let Some(requested) = &self.requested_mode {
            self.mode_option = mode_selection::option(result, requested);
        }
    }

    fn observe_reasoning(&mut self, result: &Value) {
        if result.get("configOptions").is_some() {
            if let Some(model) = session_model(result) {
                self.model = Some(model);
            }
            self.reasoning_observed = true;
            self.reasoning_option = reasoning_selection::option(result);
            self.reasoning_current_confirmed = self.reasoning_option.is_ok();
        }
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        match self.phase {
            Phase::Handshake { deadline } => Some(deadline),
            Phase::Loading {
                deadline,
                settle_at,
                ..
            } => Some(settle_at.map_or(deadline, |settle| settle.min(deadline))),
            Phase::Ready | Phase::Failed => None,
        }
    }

    pub(super) fn turn_ended(&mut self, key: &str) {
        for tool in self.tools.values_mut().filter(|tool| tool.turn == key) {
            tool.open = false;
            tool.snapshot = Map::new();
        }
        self.final_text = FinalText::default();
        self.turn_activity = false;
        self.turn_output = false;
        self.segment = None;
        if self.errored.as_deref() == Some(key) {
            self.errored = None;
        }
        if self.native_plan.as_deref() == Some(key) {
            self.native_plan = None;
        }
        if self
            .session_cost
            .as_ref()
            .is_some_and(|(turn, _)| turn == key)
        {
            self.session_cost = None;
        }
    }

    fn session_matches(&self, session: Option<&str>) -> bool {
        self.session.is_some() && self.session.as_deref() == session
    }

    /// Consecutive chunks of one content kind share an item until a tool,
    /// plan, different content kind or new native id starts another segment.
    fn segment_id(&mut self, native: Option<String>, kind: SegmentKind) -> String {
        if let Some((id, previous, previous_kind)) = &self.segment
            && *previous_kind == kind
            && (native.is_none() || *previous == native)
        {
            return id.clone();
        }
        self.segments += 1;
        let prefix = match kind {
            SegmentKind::Message => "acp-message",
            SegmentKind::Reasoning => "acp-reasoning",
        };
        let id = format!("{prefix}-{}", self.segments);
        self.segment = Some((id.clone(), native, kind));
        id
    }
}

pub(super) fn validate(plan: &ChannelLaunch, launch: &AcpLaunch) -> Result<(), ChannelError> {
    let replay = &launch.replay;
    let bounded = |wait: Duration| !wait.is_zero() && wait <= MAX_LAUNCH_WAIT;
    let valid = valid_name(&launch.agent)
        && crate::catalog_launch::model_binding::validate(plan, launch).is_ok()
        && launch
            .requested_model
            .as_deref()
            .is_none_or(crate::catalog_launch::valid_model)
        && launch
            .requested_effort
            .as_deref()
            .is_none_or(prismlab_runtime::reasoning::valid_dynamic_effort)
        && launch
            .requested_mode
            .as_deref()
            .is_none_or(valid_identifier)
        && plan.cwd.to_str().is_some()
        && plan.codex_thread_options.is_empty()
        && (!launch.amp_session_options
            || (plan.resume_native.is_none() && launch.permission_patch.is_none()))
        && !(launch.resume_method == crate::AcpResumeMethod::Resume
            && launch.resume_record.is_some())
        && bounded(launch.handshake_timeout)
        && bounded(replay.timeout)
        && replay.quiet_period <= MAX_LAUNCH_WAIT
        && replay.max_events > 0
        && replay.max_bytes > 0
        && launch
            .resume_record
            .as_ref()
            .is_none_or(|record| record.is_absolute() && plan.resume_native.is_some());
    let mut names = BTreeSet::new();
    let servers = launch.mcp_servers.iter().all(|server| {
        valid_name(&server.name)
            && names.insert(server.name.as_str())
            && server.command.is_absolute()
            && server.command.to_str().is_some()
            && server.args.iter().all(|arg| !arg.contains('\0'))
            && server.env.iter().all(|(name, value)| {
                !name.is_empty() && !name.contains(['=', '\0']) && !value.contains('\0')
            })
    });
    if valid && servers {
        Ok(())
    } else {
        Err(ChannelError::InvalidLaunch)
    }
}

impl SessionChannel {
    pub(super) fn acp_apply_runtime_settings(
        &mut self,
        update: &crate::RuntimeSettingsUpdate,
    ) -> Result<crate::LiveSettingsOutcome, ChannelError> {
        if !self.is_ready()
            || !matches!(self.driver.acp().phase, Phase::Ready)
            || self.driver.acp().session.is_none()
        {
            return Err(ChannelError::NotReady);
        }
        if let Some(model) = update.model.as_deref()
            && model.trim().is_empty()
        {
            return Err(ChannelError::InvalidInput);
        }
        if let Some(effort) = update.reasoning_effort.as_deref()
            && effort.trim().is_empty()
        {
            return Err(ChannelError::InvalidInput);
        }
        let mut outcome = crate::LiveSettingsOutcome::default();
        let active = self.active.is_some();
        let desired_model = if update.model_changed {
            let state = self.driver.acp();
            if state.model_binding {
                outcome.model = Some(crate::LiveSettingStatus::RequiresRestart);
                None
            } else {
                let target = update
                    .model
                    .clone()
                    .or_else(|| state.baseline_model.clone())
                    .or_else(|| update.fallback_default_model.clone());
                let selector = state
                    .model_option
                    .as_ref()
                    .ok()
                    .map(|opt| (opt.id.clone(), opt.selector));
                let resolved_target = target.and_then(|candidate| {
                    let menu = state.model_menu.as_ref()?;
                    if !menu.selectable {
                        return None;
                    }
                    if menu.options.is_empty() {
                        Some(candidate)
                    } else {
                        model_selection::resolve_choice(&menu.options, &candidate)
                            .map(str::to_owned)
                    }
                });
                match (resolved_target, selector) {
                    (Some(model), Some((config_id, kind))) => {
                        outcome.model = Some(if active {
                            crate::LiveSettingStatus::NextTurn
                        } else {
                            crate::LiveSettingStatus::AppliedNow
                        });
                        Some((model, config_id, kind))
                    }
                    _ => {
                        outcome.model = Some(crate::LiveSettingStatus::RequiresRestart);
                        None
                    }
                }
            }
        } else {
            None
        };
        let desired_effort = if update.reasoning_effort_changed {
            let state = self.driver.acp();
            let target = update
                .reasoning_effort
                .clone()
                .or_else(|| state.baseline_reasoning.clone());
            match target {
                Some(effort) => {
                    if desired_model.is_some() {
                        // Defer validation against the new model's updated configOptions until SetModel settles.
                        outcome.reasoning_effort = Some(if active {
                            crate::LiveSettingStatus::NextTurn
                        } else {
                            crate::LiveSettingStatus::AppliedNow
                        });
                        Some(effort)
                    } else if state
                        .reasoning_option
                        .as_ref()
                        .is_ok_and(|opt| opt.options.iter().any(|choice| choice.value == effort))
                    {
                        outcome.reasoning_effort = Some(if active {
                            crate::LiveSettingStatus::NextTurn
                        } else {
                            crate::LiveSettingStatus::AppliedNow
                        });
                        Some(effort)
                    } else {
                        outcome.reasoning_effort = Some(crate::LiveSettingStatus::RequiresRestart);
                        None
                    }
                }
                None => {
                    outcome.reasoning_effort = Some(crate::LiveSettingStatus::RequiresRestart);
                    None
                }
            }
        } else {
            None
        };

        if active {
            let state = self.driver.acp();
            if desired_model.is_some() {
                state.pending_model = desired_model;
            }
            if desired_effort.is_some() {
                state.pending_effort = desired_effort;
            } else if update.reasoning_effort_changed && update.reasoning_effort.is_none() {
                state.pending_effort = None;
            }
            return Ok(outcome);
        }

        let in_flight = !self.driver.acp().live_requests.is_empty();
        if in_flight {
            let state = self.driver.acp();
            if desired_model.is_some() {
                state.pending_model = desired_model;
            }
            if desired_effort.is_some() {
                state.pending_effort = desired_effort;
            } else if update.reasoning_effort_changed && update.reasoning_effort.is_none() {
                state.pending_effort = None;
            }
            return Ok(outcome);
        }

        if let Some((model, config_id, kind)) = desired_model {
            self.driver.acp().pending_model = None;
            if self.acp_send_live_model(model, config_id, kind).is_err() {
                self.driver.acp().pending_effort = None;
                outcome.model = Some(crate::LiveSettingStatus::RequiresRestart);
                if desired_effort.is_some() {
                    outcome.reasoning_effort = Some(crate::LiveSettingStatus::RequiresRestart);
                }
                outcome.reason = Some("acp_live_setting_write_failed".into());
            } else if let Some(effort) = desired_effort {
                self.driver.acp().pending_effort = Some(effort);
            }
        } else if let Some(effort) = desired_effort {
            self.driver.acp().pending_effort = None;
            if self.acp_send_live_reasoning(effort).is_err() {
                outcome.reasoning_effort = Some(crate::LiveSettingStatus::RequiresRestart);
                outcome.reason = Some("acp_live_setting_write_failed".into());
            }
        }
        Ok(outcome)
    }

    pub(super) fn acp_live_settings_pending(&self) -> bool {
        let state = match &self.driver {
            super::Driver::Acp(state) => state,
            _ => return false,
        };
        !state.live_requests.is_empty()
            || (self.is_ready()
                && matches!(state.phase, Phase::Ready)
                && self.active.is_none()
                && !self.compacting
                && (state.pending_model.is_some() || state.pending_effort.is_some()))
    }

    pub(super) fn acp_fail_pending_live_settings(&mut self) {
        let state = self.driver.acp();
        let mut categories = BTreeSet::new();
        for (id, (kind, _)) in std::mem::take(&mut state.live_requests) {
            state.requests.remove(&id);
            match kind {
                LiveAcpKind::Model | LiveAcpKind::LegacyModel => {
                    categories.insert("model".to_owned());
                }
                LiveAcpKind::Reasoning => {
                    categories.insert("reasoning_effort".to_owned());
                }
            }
        }
        if state.pending_model.take().is_some() {
            categories.insert("model".to_owned());
        }
        if state.pending_effort.take().is_some() {
            categories.insert("reasoning_effort".to_owned());
        }
        if !categories.is_empty() {
            self.diagnostic("acp_live_setting_timeout");
            self.output.push_back(ChannelEvent::LiveSettingRejected {
                categories: categories.into_iter().collect(),
                reason: Some("live_setting_ack_timeout".into()),
            });
        }
    }

    pub(super) fn acp_flush_pending_settings(&mut self) {
        if !self.is_ready()
            || !matches!(self.driver.acp().phase, Phase::Ready)
            || self.active.is_some()
            || self.compacting
            || !self.driver.acp().live_requests.is_empty()
        {
            return;
        }
        if let Some((model, config_id, kind)) = self.driver.acp().pending_model.take() {
            if self.acp_send_live_model(model, config_id, kind).is_err() {
                self.driver.acp().pending_effort = None;
                self.diagnostic("acp_live_setting_write_failed");
            }
            return;
        }
        if let Some(effort) = self.driver.acp().pending_effort.take()
            && self.acp_send_live_reasoning(effort).is_err()
        {
            self.diagnostic("acp_live_setting_write_failed");
        }
    }

    fn acp_send_live_model(
        &mut self,
        target: String,
        config_id: String,
        kind: model_selection::Selector,
    ) -> Result<(), ChannelError> {
        let session = self
            .driver
            .acp()
            .session
            .clone()
            .ok_or(ChannelError::NotReady)?;
        let id = self.request_id()?;
        let (request, live_kind, method, params) = match kind {
            model_selection::Selector::SessionModel => (
                Request::SetLegacyModel,
                LiveAcpKind::LegacyModel,
                "session/set_model",
                json!({"sessionId": session, "modelId": target}),
            ),
            model_selection::Selector::ConfigOption => (
                Request::SetModel,
                LiveAcpKind::Model,
                "session/set_config_option",
                json!({"sessionId": session, "configId": config_id, "value": target}),
            ),
        };
        let frame = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.process.send_json(&frame)?;
        let state = self.driver.acp();
        state.requests.insert(id, request);
        state.live_requests.insert(id, (live_kind, target));
        Ok(())
    }

    fn acp_send_live_reasoning(&mut self, effort: String) -> Result<(), ChannelError> {
        let session = self
            .driver
            .acp()
            .session
            .clone()
            .ok_or(ChannelError::NotReady)?;
        let Ok(option) = self.driver.acp().reasoning_option.clone() else {
            self.output.push_back(ChannelEvent::LiveSettingRejected {
                categories: vec!["reasoning_effort".into()],
                reason: Some("acp_reasoning_not_advertised".into()),
            });
            return Ok(());
        };
        if !option.options.iter().any(|choice| choice.value == effort) {
            self.output.push_back(ChannelEvent::LiveSettingRejected {
                categories: vec!["reasoning_effort".into()],
                reason: Some("acp_reasoning_unavailable".into()),
            });
            return Ok(());
        }
        let id = self.request_id()?;
        let frame = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/set_config_option",
            "params": {"sessionId": session, "configId": option.id, "value": effort}
        });
        self.process.send_json(&frame)?;
        let state = self.driver.acp();
        state.requests.insert(id, Request::SetReasoning);
        state
            .live_requests
            .insert(id, (LiveAcpKind::Reasoning, effort));
        Ok(())
    }

    pub(super) fn acp_send_turn(
        &mut self,
        request_id: i64,
        text: &str,
    ) -> Result<u64, ChannelError> {
        if self.driver.acp().live_requests.is_empty()
            && let Some((model, config_id, kind)) = self.driver.acp().pending_model.take()
        {
            self.acp_send_live_model(model, config_id, kind)?;
        }
        if self.driver.acp().live_requests.is_empty()
            && let Some(effort) = self.driver.acp().pending_effort.take()
        {
            self.acp_send_live_reasoning(effort)?;
        }
        let session = self
            .driver
            .acp()
            .session
            .clone()
            .ok_or(ChannelError::NotReady)?;
        let text = if let Some((name, rest)) = crate::parse_native_slash_command(text) {
            let map_to_compress = name.eq_ignore_ascii_case("compact")
                && (self.acp_is_agent("qwen") || self.driver.acp().compress_replaces_compact);
            if map_to_compress {
                if rest.is_empty() {
                    "/compress".to_owned()
                } else {
                    format!("/compress {rest}")
                }
            } else {
                text.trim().to_owned()
            }
        } else if self.driver.acp().lab_shell_cli {
            let first_guided = !self.driver.acp().lab_shell_guided;
            self.driver.acp().lab_shell_guided = true;
            lab_shell::with_guidance(text, first_guided)
        } else if matches!(&self.plan.runtime, crate::ChannelRuntime::Acp(launch)
            if launch.agent == "qwen" && launch.mcp_servers.iter().any(|server| server.name == "prismlab"))
        {
            format!("{QWEN_LAB_TOOL_GUIDANCE}\n\n{text}")
        } else if matches!(&self.plan.runtime, crate::ChannelRuntime::Acp(launch)
            if launch.agent == "grok-build" && launch.mcp_servers.iter().any(|server| server.name == "prismlab"))
        {
            format!("{GROK_LAB_TOOL_GUIDANCE}\n\n{text}")
        } else {
            text.to_owned()
        };
        let frame = json!({
            "jsonrpc": "2.0",
            "id": request_id,
            "method": "session/prompt",
            "params": {
                "sessionId": session,
                "prompt": [{"type": "text", "text": text}],
                "_meta": {"promptId": request_id.to_string(), "requestId": request_id.to_string()}
            }
        });
        let write = self.process.send_json(&frame)?.get();
        let state = self.driver.acp();
        state.requests.insert(request_id, Request::Prompt);
        state.final_text = FinalText::default();
        state.turn_activity = false;
        state.turn_output = false;
        state.segment = None;
        Ok(write)
    }

    /// `session/cancel` is a request to stop; the turn ends only with the
    /// prompt response. Pending permissions of the turn are answered
    /// `cancelled`, as the protocol requires.
    pub(super) fn acp_interrupt(&mut self, turn_key: &str) -> Result<u64, ChannelError> {
        let session = self
            .driver
            .acp()
            .session
            .clone()
            .ok_or(ChannelError::NotReady)?;
        let frame = json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": {"sessionId": session}
        });
        let write = self.process.send_json(&frame)?.get();
        let pending: Vec<_> = self
            .permissions
            .iter()
            .filter(|(_, permission)| {
                matches!(permission, PendingPermission::Acp(_))
                    && permission.turn() == turn_key
                    && !permission.answered()
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in pending {
            if self.acp_cancel_permission(&id).is_err() {
                self.fault("native_terminal_permission_unresolved");
            }
        }
        self.acp_cancel_questions(turn_key);
        Ok(write)
    }

    pub(super) fn acp_answer(
        &mut self,
        request_id: &str,
        decision: ChannelPermissionDecision,
    ) -> Result<u64, ChannelError> {
        let Some(PendingPermission::Acp(permission)) = self.permissions.get(request_id) else {
            return Err(ChannelError::UnknownPermission);
        };
        let (outcome, cancel_turn) = match (decision, &permission.deny) {
            (ChannelPermissionDecision::AllowOnce, _) => (selected(&permission.allow), false),
            (ChannelPermissionDecision::Deny, Some(deny)) => (selected(deny), false),
            (ChannelPermissionDecision::Deny, None) => (cancelled(), true),
        };
        let frame = json!({"jsonrpc": "2.0", "id": permission.id, "result": outcome});
        let turn = permission.turn.clone();
        let write = self.send_permission_reply(request_id, &turn, &frame)?;
        if cancel_turn {
            // No fail-closed option exists: the only safe denial is to cancel
            // the request and stop the whole turn.
            self.diagnostic("acp_permission_no_fail_closed_option");
            self.acp_cancel_turn(&turn);
        }
        Ok(write)
    }

    /// Answers one pending permission `cancelled` without the active-turn
    /// gate: used when its turn is being cancelled or has already ended.
    pub(super) fn acp_cancel_permission(&mut self, request_id: &str) -> Result<u64, ChannelError> {
        let Some(PendingPermission::Acp(permission)) = self.permissions.get_mut(request_id) else {
            return Err(ChannelError::UnknownPermission);
        };
        let frame = json!({"jsonrpc": "2.0", "id": permission.id, "result": cancelled()});
        let write = self.process.send_json(&frame)?.get();
        permission.answered = true;
        let turn = permission.turn.clone();
        self.writes.insert(write, Some(turn));
        Ok(write)
    }

    pub(super) fn acp_tick(&mut self) {
        let now = Instant::now();
        match self.driver.acp().phase {
            Phase::Handshake { deadline } if now >= deadline => {
                let requests = &self.driver.acp().requests;
                let code = if requests
                    .values()
                    .any(|request| matches!(request, Request::SetModel | Request::SetLegacyModel))
                {
                    "acp_model_selection_timeout"
                } else if requests
                    .values()
                    .any(|request| matches!(request, Request::SetMode | Request::SetLegacyMode))
                {
                    "acp_mode_selection_timeout"
                } else if requests
                    .values()
                    .any(|request| *request == Request::SetReasoning)
                {
                    "acp_reasoning_selection_timeout"
                } else if requests
                    .values()
                    .any(|request| *request == Request::SetSessionOptions)
                {
                    "acp_session_options_timeout"
                } else if requests
                    .values()
                    .any(|request| *request == Request::SetCodebuddyBypass)
                {
                    "acp_mode_selection_timeout"
                } else if requests
                    .values()
                    .any(|request| *request == Request::ResumeSession)
                {
                    "acp_resume_timeout"
                } else {
                    "acp_handshake_timeout"
                };
                self.acp_fail(code)
            }
            Phase::Loading {
                deadline,
                settle_at,
                ..
            } => {
                if settle_at.is_some_and(|settle| now >= settle && settle <= deadline) {
                    self.acp_resumed();
                } else if now >= deadline {
                    self.acp_fail("acp_replay_timeout");
                }
            }
            _ => {}
        }
    }

    /// Descendants may keep the protocol pipes open after the leader exits;
    /// end the owned tree so remaining output drains and exit is confirmed.
    pub(super) fn acp_leader_exited(&mut self) {
        if !self.native_announced
            && !matches!(self.driver.acp().phase, Phase::Failed)
            // The leader can exit before the stderr reader drains its final
            // traceback. Terminate descendants below, then report on the next
            // exit observation after that pipe has closed.
            && self.stderr_closed
        {
            let code = if matches!(&self.plan.runtime, crate::ChannelRuntime::Acp(launch) if launch.agent == "antigravity")
            {
                "acp_antigravity_startup_exited"
            } else {
                "acp_startup_exited"
            };
            let summary = acp_stderr_summary(&self.startup_stderr, &self.secret_forms);
            let previous_events = self.output.len();
            self.acp_fail_with_reason(code, summary, None);
            if self.output.len() > previous_events
                && let Some(ChannelEvent::StartupFailed {
                    error: Some(error), ..
                }) = self.output.back_mut()
                && error.message.is_some()
            {
                error.source = crate::TurnErrorSource::Stderr;
            }
        }
        let state = self.driver.acp();
        if state.tree_terminated {
            return;
        }
        state.tree_terminated = true;
        if self.process.terminate().is_err() {
            self.diagnostic("acp_process_tree_termination_failed");
        }
    }

    pub(super) fn acp_frame(&mut self, frame: Value) {
        if self.exit.is_some() && !self.native_announced && frame.get("error").is_none() {
            // Startup exit is waiting for stderr to drain. A buffered reply
            // cannot establish a live session or trigger another handshake;
            // an error response can still supply the native failure reason.
            return;
        }
        if frame.get("jsonrpc").is_some_and(|version| version != "2.0") {
            return self.fault("acp_protocol_error");
        }
        let id = frame.get("id").cloned();
        match frame.get("method") {
            Some(method) => {
                let Some(method) = method.as_str().filter(|method| !method.is_empty()) else {
                    return self.fault("acp_protocol_error");
                };
                if frame.get("result").is_some() || frame.get("error").is_some() {
                    return self.fault("acp_protocol_error");
                }
                match id {
                    None => self.acp_notification(method, &frame),
                    Some(id @ (Value::String(_) | Value::Number(_))) => {
                        self.acp_request(id, method, &frame)
                    }
                    Some(_) => self.fault("acp_protocol_error"),
                }
            }
            None if id.is_some() => self.acp_response(&frame),
            None => self.fault("acp_protocol_error"),
        }
    }

    fn acp_fail(&mut self, code: &'static str) {
        self.acp_fail_with_reason(code, None, None);
    }

    fn acp_fail_reply(&mut self, code: &'static str, rpc: i64, error: &Value) {
        let message = acp_error_text(rpc, error)
            .and_then(|text| acp_diagnostic_text(&text, &self.secret_forms));
        self.acp_fail_with_reason(
            code,
            message,
            (code == "acp_auth_required" || rpc == AUTH_REQUIRED)
                .then_some(TurnErrorCategory::AuthRequired),
        );
    }

    fn acp_fail_with_reason(
        &mut self,
        code: &'static str,
        message: Option<String>,
        hint: Option<TurnErrorCategory>,
    ) {
        let starting = !self.native_announced && !matches!(self.driver.acp().phase, Phase::Failed);
        self.driver.acp().phase = Phase::Failed;
        if starting {
            // StartupFailed already carries the actionable error and its safe
            // details to the conversation. Emitting the matching Diagnostic
            // too would create a second, generic chat message for one attempt.
            self.poisoned = true;
            self.startup_failure(code, message, hint);
        } else {
            if let Some(key) = self.active_turn_key().map(str::to_owned) {
                self.note_failure(
                    &key,
                    Draft::new(code, Rank::Terminal).message(message).hint(hint),
                );
            }
            self.fault(code);
        }
    }

    /// ACP has no input acknowledgement. Only native evidence for the active
    /// turn proves receipt: a non-state `session/update` for its session, a
    /// permission request, or a successful `session/prompt` result. A pipe
    /// write (`WriteCompleted`) or a rejected prompt is not such evidence.
    fn acp_accept(&mut self, key: &str) {
        if let Some(turn) = &mut self.active
            && turn.key == key
            && !turn.accepted
        {
            turn.accepted = true;
            self.output.push_back(ChannelEvent::InputAccepted {
                turn_key: key.to_owned(),
                native_turn: None,
            });
        }
        self.mark_started(key);
    }

    fn acp_reply(&mut self, id: Value, result: Value, turn: Option<String>) {
        self.write_control_for(json!({"jsonrpc": "2.0", "id": id, "result": result}), turn);
    }

    fn acp_reply_error(&mut self, id: Value, code: i64, message: &str) {
        self.write_control(json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": code, "message": message}
        }));
    }

    fn acp_cancel_turn(&mut self, turn: &str) {
        match self.acp_interrupt(turn) {
            Ok(write) => {
                self.writes.insert(write, Some(turn.to_owned()));
            }
            Err(_) => self.fault("native_control_write_failed"),
        }
    }

    fn acp_request(&mut self, id: Value, method: &str, frame: &Value) {
        if method == "session/request_permission" {
            return self.acp_permission(id, &frame["params"]);
        }
        // Neither file-system, terminal nor elicitation capabilities were
        // offered; vendor requests are rejected with their payload dropped.
        self.acp_reply_error(id, METHOD_NOT_FOUND, "Method not found");
        self.diagnostic(if method.starts_with('_') {
            "acp_vendor_request_rejected"
        } else if method.starts_with("fs/") || method.starts_with("terminal/") {
            "acp_client_capability_not_offered"
        } else {
            "acp_unsupported_request"
        });
    }

    fn acp_notification(&mut self, method: &str, frame: &Value) {
        if method == "session/update" {
            self.acp_update(frame);
        } else if matches!(
            method,
            "x.ai/session/prompt_complete" | "_x.ai/session/prompt_complete"
        ) && self.acp_is_agent("grok-build")
        {
            self.acp_grok_prompt_complete(&frame["params"]);
        } else if grok_session_notification(method) && self.acp_is_agent("grok-build") {
            self.acp_grok_session_update(&frame["params"]);
        } else if method.starts_with('_') {
            self.diagnostic("acp_vendor_notification_dropped");
        } else {
            self.diagnostic("acp_unknown_notification");
        }
    }

    fn acp_is_agent(&self, agent: &str) -> bool {
        matches!(&self.plan.runtime, crate::ChannelRuntime::Acp(launch) if launch.agent == agent)
    }

    fn acp_grok_prompt_complete(&mut self, params: &Value) {
        let session = params["sessionId"].as_str();
        if !self.driver.acp().session_matches(session) {
            return self.diagnostic("acp_grok_foreign_completion");
        }
        let prompt_id = params["promptId"]
            .as_str()
            .or_else(|| params["_meta"]["promptId"].as_str());
        let Some(request_id) = prompt_id
            .and_then(|prompt_id| prompt_id.parse::<i64>().ok())
            .filter(|id| self.driver.acp().requests.get(id) == Some(&Request::Prompt))
        else {
            return self.diagnostic("acp_grok_unmatched_completion");
        };
        self.driver.acp().requests.remove(&request_id);
        self.driver.acp().grok_completed_requests.insert(request_id);
        while self.driver.acp().grok_completed_requests.len() > 64 {
            if let Some(oldest) = self.driver.acp().grok_completed_requests.first().copied() {
                self.driver.acp().grok_completed_requests.remove(&oldest);
            }
        }
        let stop_reason = params["stopReason"].as_str().unwrap_or("end_turn");
        let response = json!({
            "stopReason": if stop_reason == "turn_completed" { "end_turn" } else { stop_reason },
            "_meta": {"promptId": request_id.to_string(), "requestId": request_id.to_string()}
        });
        self.acp_prompt_ended(Reply::Result(&response));
    }

    fn acp_grok_session_update(&mut self, params: &Value) {
        if !self
            .driver
            .acp()
            .session_matches(params["sessionId"].as_str())
        {
            return self.diagnostic("acp_grok_foreign_update");
        }
        let update = &params["update"];
        if update["sessionUpdate"]
            .as_str()
            .is_some_and(|kind| STATE_UPDATES.contains(&kind) || CONTENT_UPDATES.contains(&kind))
        {
            return self.acp_update(&json!({"params": params}));
        }
        if matches!(update["sessionUpdate"].as_str(), Some("turn_completed")) {
            let notification = json!({
                "sessionId": params["sessionId"],
                "promptId": update["prompt_id"].as_str().or_else(|| update["promptId"].as_str()),
                "stopReason": update["stop_reason"].as_str().or_else(|| update["stopReason"].as_str()).unwrap_or("end_turn")
            });
            return self.acp_grok_prompt_complete(&notification);
        }
        let status = update["status"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let code = if status.contains("auth") || status.contains("login") {
            Some("acp_auth_required")
        } else if status.contains("rate") || status.contains("quota") {
            Some("acp_rate_limited")
        } else if status.contains("retry") {
            Some("acp_retrying")
        } else {
            None
        };
        if let (Some(code), Some(turn)) = (code, self.active_turn_key().map(str::to_owned)) {
            let detail = update["error"]
                .as_str()
                .or_else(|| update["output"].as_str())
                .and_then(|text| acp_diagnostic_text(text, &self.secret_forms));
            self.note_failure(
                &turn,
                Draft::new(code, Rank::Notified)
                    .message(detail)
                    .hint((code == "acp_auth_required").then_some(TurnErrorCategory::AuthRequired)),
            );
            if code == "acp_auth_required" || code == "acp_rate_limited" {
                self.driver.acp().errored = Some(turn);
            }
        }
    }

    fn acp_response(&mut self, frame: &Value) {
        let Some(id) = frame["id"].as_i64() else {
            return self.fault("acp_unexpected_response");
        };
        let Some(request) = self.driver.acp().requests.remove(&id) else {
            if self.driver.acp().grok_completed_requests.remove(&id) {
                return;
            }
            return self.fault("acp_unexpected_response");
        };
        let live_request = self.driver.acp().live_requests.remove(&id);
        let reply = match (frame.get("result"), frame.get("error")) {
            (Some(result), None) => Reply::Result(result),
            (None, Some(error)) => match error["code"].as_i64() {
                Some(code) if error["message"].is_string() => Reply::Error(code, error),
                _ => Reply::Malformed,
            },
            _ => Reply::Malformed,
        };
        // A late handshake response after a timeout or failure is ignored.
        let expected = match self.driver.acp().phase {
            _ if request == Request::Prompt => true,
            Phase::Handshake { .. } => request != Request::LoadSession,
            Phase::Loading { .. } => request == Request::LoadSession,
            Phase::Ready => live_request.is_some(),
            Phase::Failed => false,
        };
        if !expected {
            return;
        }
        if let Some((live_kind, expected_target)) = live_request {
            match reply {
                Reply::Malformed => {
                    let category = match live_kind {
                        LiveAcpKind::Model | LiveAcpKind::LegacyModel => "model",
                        LiveAcpKind::Reasoning => "reasoning_effort",
                    };
                    if matches!(live_kind, LiveAcpKind::Model | LiveAcpKind::LegacyModel) {
                        self.driver.acp().pending_effort = None;
                    }
                    self.diagnostic("acp_live_setting_rejected");
                    self.output.push_back(ChannelEvent::LiveSettingRejected {
                        categories: vec![category.to_owned()],
                        reason: Some("acp_protocol_error".into()),
                    });
                }
                Reply::Error(rpc, error) => {
                    let category = match live_kind {
                        LiveAcpKind::Model | LiveAcpKind::LegacyModel => "model",
                        LiveAcpKind::Reasoning => "reasoning_effort",
                    };
                    if matches!(live_kind, LiveAcpKind::Model | LiveAcpKind::LegacyModel) {
                        self.driver.acp().pending_effort = None;
                    }
                    self.diagnostic("acp_live_setting_rejected");
                    self.output.push_back(ChannelEvent::LiveSettingRejected {
                        categories: vec![category.to_owned()],
                        reason: acp_error_text(rpc, error),
                    });
                }
                Reply::Result(result) => match live_kind {
                    LiveAcpKind::Model => self.acp_live_model_selected(result, &expected_target),
                    LiveAcpKind::LegacyModel => {
                        self.acp_live_legacy_model_selected(result, &expected_target)
                    }
                    LiveAcpKind::Reasoning => {
                        self.acp_live_reasoning_selected(result, &expected_target)
                    }
                },
            }
            self.acp_flush_pending_settings();
            return;
        }
        let is_antigravity = self.acp_is_agent("antigravity");
        match (request, reply) {
            (Request::Prompt, reply) => self.acp_prompt_ended(reply),
            (_, Reply::Malformed) => self.acp_fail("acp_protocol_error"),
            (_, Reply::Error(AUTH_REQUIRED, error)) => {
                self.acp_fail_reply("acp_auth_required", AUTH_REQUIRED, error)
            }
            (_, Reply::Error(rpc, error))
                if is_antigravity && antigravity::is_auth_error(rpc, error) =>
            {
                self.acp_fail_reply("acp_auth_required", rpc, error)
            }
            (Request::Authenticate, Reply::Error(rpc, error)) => {
                self.acp_fail_reply("acp_auth_required", rpc, error)
            }
            (Request::Initialize, Reply::Error(rpc, error)) => {
                self.acp_fail_reply("acp_initialize_failed", rpc, error)
            }
            (Request::NewSession, Reply::Error(rpc, error)) => {
                self.acp_fail_reply("acp_session_new_failed", rpc, error)
            }
            (Request::SetLegacyModel, Reply::Error(METHOD_NOT_FOUND, error)) => {
                self.acp_fail_reply("acp_model_selection_unsupported", METHOD_NOT_FOUND, error)
            }
            (Request::SetModel | Request::SetLegacyModel, Reply::Error(rpc, error)) => {
                self.acp_fail_reply("acp_model_selection_rejected", rpc, error)
            }
            (Request::SetMode | Request::SetLegacyMode, Reply::Error(rpc, error)) => {
                self.acp_fail_reply("acp_mode_selection_rejected", rpc, error)
            }
            (Request::SetReasoning, Reply::Error(rpc, error)) => {
                self.acp_fail_reply("acp_reasoning_selection_rejected", rpc, error)
            }
            (Request::SetSessionOptions, Reply::Error(rpc, error)) => {
                self.acp_fail_reply("acp_session_options_rejected", rpc, error)
            }
            (Request::SetCodebuddyBypass, Reply::Error(rpc, error)) => {
                self.acp_fail_reply("acp_mode_selection_rejected", rpc, error)
            }
            (Request::ResumeSession, Reply::Error(METHOD_NOT_FOUND, _))
                if self.driver.acp().resume_load_fallback =>
            {
                self.acp_load_fallback()
            }
            (Request::LoadSession | Request::ResumeSession, Reply::Error(code, error)) => {
                let failure = if code == METHOD_NOT_FOUND {
                    if request == Request::LoadSession {
                        "acp_load_unsupported"
                    } else {
                        "acp_resume_unsupported"
                    }
                } else if matches!(
                    error["data"]["code"].as_str(),
                    Some("FS_NOT_FOUND" | "SESSION_NOT_FOUND")
                ) {
                    "acp_resume_not_found"
                } else if retryable(error) {
                    "acp_resume_transient_failure"
                } else {
                    "acp_resume_failed"
                };
                self.acp_fail_reply(failure, code, error);
            }
            (Request::Initialize, Reply::Result(result)) => self.acp_initialized(result),
            (Request::Authenticate, Reply::Result(result)) => {
                self.acp_authentication_selected(result)
            }
            (Request::NewSession, Reply::Result(result)) => self.acp_created(result),
            (Request::SetModel, Reply::Result(result)) => self.acp_model_selected(result),
            (Request::SetLegacyModel, Reply::Result(result)) => {
                self.acp_legacy_model_selected(result)
            }
            (Request::SetMode | Request::SetLegacyMode, Reply::Result(result)) => {
                self.acp_mode_selected(result)
            }
            (Request::SetReasoning, Reply::Result(result)) => self.acp_reasoning_selected(result),
            (Request::SetSessionOptions, Reply::Result(result)) => {
                self.acp_session_options_selected(result)
            }
            (Request::SetCodebuddyBypass, Reply::Result(result)) => {
                self.acp_codebuddy_bypass_selected(result)
            }
            (Request::ResumeSession, Reply::Result(result)) => {
                if !result.is_object() {
                    return self.acp_fail("acp_protocol_error");
                }
                let state = self.driver.acp();
                if result
                    .get("sessionId")
                    .is_some_and(|id| !state.session_matches(id.as_str()))
                {
                    return self.acp_fail("acp_resume_session_mismatch");
                }
                state.model = session_model(result);
                state.observe_model(result);
                state.observe_mode(result);
                state.observe_reasoning(result);
                let Some(native) = self.plan.resume_native.clone() else {
                    return self.acp_fail("acp_protocol_error");
                };
                self.acp_prepare_mode(native, true);
            }
            (Request::LoadSession, Reply::Result(result)) => {
                if !result.is_object() {
                    return self.acp_fail("acp_protocol_error");
                }
                // sessionId is not required by ACP LoadSessionResponse. If an
                // extension supplies it, it cannot contradict the requested ID.
                if result
                    .get("sessionId")
                    .is_some_and(|id| !self.driver.acp().session_matches(id.as_str()))
                {
                    return self.acp_fail("acp_resume_session_mismatch");
                }
                let state = self.driver.acp();
                // A loaded session keeps its own model, which may differ
                // from the agent's current default.
                state.model = session_model(result);
                state.observe_model(result);
                state.observe_mode(result);
                state.observe_reasoning(result);
                state.load_confirmed |= result.get("sessionId").is_some()
                    || state.model.is_some()
                    || result["modes"]["currentModeId"]
                        .as_str()
                        .is_some_and(valid_identifier);
                if let Phase::Loading { settle_at, .. } = &mut state.phase {
                    *settle_at = Some(Instant::now() + state.replay.quiet_period);
                }
            }
        }
    }

    fn acp_initialized(&mut self, result: &Value) {
        let Some(protocol_version @ (1 | PROTOCOL_VERSION)) = result["protocolVersion"].as_u64()
        else {
            return self.acp_fail("acp_protocol_version_unsupported");
        };
        let info = agent_info(result, protocol_version);
        let (agent, antigravity_auth) = match &self.plan.runtime {
            crate::ChannelRuntime::Acp(launch) => (launch.agent.as_str(), launch.antigravity_auth),
            _ => ("", None),
        };
        let antigravity_api_key_available =
            antigravity::explicit_gemini_api_key(&self.plan.environment);
        let auth_method = automatic_auth_method(
            agent,
            &info.auth_methods,
            grok_api_key_available(&self.plan.environment),
            antigravity_api_key_available,
            antigravity_auth,
        );
        self.driver.acp().agent = Some(info);
        if auth_method.is_none() && agent == "antigravity" {
            let message = match antigravity_auth {
                Some(AntigravityAuthMode::GoogleAccount) => Some(
                    "所选 Google 账号模式需要 Antigravity ACP 提供 oauth-personal 认证。".into(),
                ),
                Some(AntigravityAuthMode::LocalApiKey) if !antigravity_api_key_available => Some(
                    "所选本机 API Key 模式未检测到可用的 GEMINI_API_KEY。请补充本机配置或切换认证方式。".into(),
                ),
                Some(AntigravityAuthMode::LocalApiKey) => Some(
                    "所选本机 API Key 模式需要 Antigravity ACP 提供 gemini-api-key 认证。".into(),
                ),
                _ => None,
            };
            if let Some(message) = message {
                let code = if antigravity_auth == Some(AntigravityAuthMode::LocalApiKey)
                    && !antigravity_api_key_available
                {
                    "antigravity_api_key_missing"
                } else {
                    "antigravity_auth_method_unavailable"
                };
                return self.acp_fail_with_reason(
                    code,
                    Some(message),
                    Some(TurnErrorCategory::AuthRequired),
                );
            }
        }
        if let Some(method_id) = auth_method {
            return self
                .acp_handshake_request(Request::Authenticate, json!({"methodId": method_id}));
        }
        self.acp_open_session();
    }

    fn acp_authentication_selected(&mut self, result: &Value) {
        if !result.is_object() {
            return self.acp_fail("acp_auth_required");
        }
        self.acp_open_session();
    }

    fn acp_open_session(&mut self) {
        let Some(info) = self.driver.acp().agent.clone() else {
            return self.acp_fail("acp_protocol_error");
        };
        let load_session = info.load_session;
        let resume_session = info.resume_session;
        let cwd = self.plan.cwd.to_string_lossy().into_owned();
        let mut servers = self.driver.acp().mcp_servers.clone();
        if matches!(&self.plan.runtime, crate::ChannelRuntime::Acp(launch) if launch.agent == "codebuddy")
            && let Value::Array(servers) = &mut servers
        {
            for server in servers {
                if let Value::Object(server) = server {
                    server.insert("_meta".into(), json!({"defer_loading": false}));
                }
            }
        }
        let Some(native) = self.plan.resume_native.clone() else {
            return self.acp_handshake_request(
                Request::NewSession,
                json!({"cwd": cwd, "mcpServers": servers}),
            );
        };
        // Never fall back to a new session: that is a different conversation
        // and requires the user's confirmation with handoff material.
        let fixed_resume = matches!(
            &self.plan.runtime,
            crate::ChannelRuntime::Acp(launch)
                if launch.permission_patch.is_some()
                    || launch.resume_method == crate::AcpResumeMethod::Resume
        );
        // Vendor bypass adapters retain their reviewed carrier. Generic peers
        // can use this generation's no-replay resume capability for the same
        // registered ID; a truthful unsupported result may fall back to load.
        let fixed_load = self.driver.acp().kiro_policy_preset;
        let resume_method = if fixed_resume || (!fixed_load && resume_session) {
            crate::AcpResumeMethod::Resume
        } else {
            crate::AcpResumeMethod::Load
        };
        if resume_method == crate::AcpResumeMethod::Load && !load_session {
            return self.acp_fail("acp_load_unsupported");
        }
        if resume_method == crate::AcpResumeMethod::Resume && !resume_session {
            return self.acp_fail("acp_resume_unsupported");
        }
        let record = self.driver.acp().resume_record.clone();
        if record
            .as_ref()
            .is_some_and(|record| !std::fs::metadata(record).is_ok_and(|file| file.is_file()))
        {
            return self.acp_fail("acp_resume_record_missing");
        }
        self.driver.acp().load_confirmed = record.is_some();
        self.driver.acp().resume_load_fallback = !fixed_resume
            && !fixed_load
            && load_session
            && resume_method == crate::AcpResumeMethod::Resume;
        self.driver.acp().resume_method = resume_method;
        self.driver.acp().session = Some(native.as_str().to_owned());
        self.acp_handshake_request(
            if resume_method == crate::AcpResumeMethod::Load {
                Request::LoadSession
            } else {
                Request::ResumeSession
            },
            json!({"sessionId": native.as_str(), "cwd": cwd, "mcpServers": servers}),
        );
    }

    fn acp_load_fallback(&mut self) {
        let Some(native) = self.plan.resume_native.clone() else {
            return self.acp_fail("acp_protocol_error");
        };
        let state = self.driver.acp();
        state.resume_load_fallback = false;
        state.resume_method = crate::AcpResumeMethod::Load;
        let servers = state.mcp_servers.clone();
        self.diagnostic("acp_resume_fallback_load");
        self.acp_handshake_request(Request::LoadSession,
            json!({"sessionId":native.as_str(),"cwd":self.plan.cwd.to_string_lossy(),"mcpServers":servers}));
    }

    fn acp_handshake_request(&mut self, request: Request, mut params: Value) {
        if self.driver.acp().kiro_policy_preset
            && matches!(request, Request::NewSession | Request::LoadSession)
        {
            params["_meta"] = json!({"kiro": {"policyPreset": ["allow-all"]}});
        } else if self.acp_is_agent("antigravity")
            && matches!(
                request,
                Request::NewSession | Request::LoadSession | Request::ResumeSession
            )
            && antigravity::disables_run_workflow(
                self.driver
                    .acp()
                    .agent
                    .as_ref()
                    .and_then(|agent| agent.agent_version.as_deref()),
            )
        {
            params["_meta"] = json!({"antigravity": {"disabledTools": ["run_workflow"]}});
        } else if matches!(
            request,
            Request::NewSession | Request::LoadSession | Request::ResumeSession
        ) && let crate::ChannelRuntime::Acp(launch) = &self.plan.runtime
            && launch.agent == "grok-build"
            && let Some(yolo_mode) = launch.grok_yolo_mode
        {
            params["_meta"] = json!({"yoloMode": yolo_mode});
        }
        let Ok(id) = self.request_id() else {
            return self.acp_fail("native_request_id_exhausted");
        };
        let state = self.driver.acp();
        let now = Instant::now();
        let method = if request == Request::LoadSession {
            state.phase = Phase::Loading {
                deadline: now + state.replay.timeout,
                events: 0,
                bytes: 0,
                settle_at: None,
            };
            "session/load"
        } else {
            state.phase = Phase::Handshake {
                deadline: now + state.handshake_timeout,
            };
            if matches!(
                request,
                Request::Authenticate
                    | Request::SetModel
                    | Request::SetReasoning
                    | Request::SetSessionOptions
                    | Request::SetMode
                    | Request::SetCodebuddyBypass
            ) {
                if request == Request::Authenticate {
                    "authenticate"
                } else {
                    "session/set_config_option"
                }
            } else if request == Request::SetLegacyModel {
                "session/set_model"
            } else if request == Request::SetLegacyMode {
                "session/set_mode"
            } else if request == Request::ResumeSession {
                "session/resume"
            } else {
                "session/new"
            }
        };
        state.requests.insert(id, request);
        self.write_control(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
    }

    fn acp_created(&mut self, result: &Value) {
        let Some(native) = result["sessionId"]
            .as_str()
            .filter(|id| id.len() <= MAX_IDENTIFIER)
            .and_then(|id| NativeSessionId::new(id).ok())
        else {
            return self.acp_fail("acp_protocol_error");
        };
        let state = self.driver.acp();
        state.session = Some(native.as_str().to_owned());
        state.model = session_model(result);
        state.observe_model(result);
        state.observe_mode(result);
        state.observe_reasoning(result);
        if state.amp_session_options {
            state.amp_values = amp::values(result);
        }
        self.acp_prepare_session_options(native);
    }

    fn acp_prepare_session_options(&mut self, native: NativeSessionId) {
        let state = self.driver.acp();
        if state.amp_session_options {
            let Some(values) = &state.amp_values else {
                return self.acp_fail("acp_session_options_unsupported");
            };
            while state.amp_option < amp::OPTIONS.len() {
                let (id, expected) = amp::OPTIONS[state.amp_option];
                if values[state.amp_option] != expected {
                    return self.acp_handshake_request(
                        Request::SetSessionOptions,
                        json!({"sessionId": native.as_str(), "configId": id, "value": expected}),
                    );
                }
                state.amp_option += 1;
            }
        }
        self.acp_prepare_mode(native, false);
    }

    fn acp_session_options_selected(&mut self, result: &Value) {
        let state = self.driver.acp();
        let Some(values) = amp::values(result) else {
            return self.acp_fail("acp_session_options_unconfirmed");
        };
        if !state.amp_session_options
            || state.amp_option >= amp::OPTIONS.len()
            || (0..=state.amp_option).any(|index| values[index] != amp::OPTIONS[index].1)
            || result
                .get("sessionId")
                .is_some_and(|id| !state.session_matches(id.as_str()))
        {
            return self.acp_fail("acp_session_options_unconfirmed");
        }
        state.amp_values = Some(values);
        state.amp_option += 1;
        state.model = session_model(result);
        state.observe_model(result);
        state.observe_mode(result);
        state.observe_reasoning(result);
        let Some(native) = state
            .session
            .as_ref()
            .and_then(|id| NativeSessionId::new(id).ok())
        else {
            return self.acp_fail("acp_protocol_error");
        };
        self.acp_prepare_session_options(native);
    }

    fn acp_resumed(&mut self) {
        let Some(native) = self.plan.resume_native.clone() else {
            return self.acp_fail("acp_protocol_error");
        };
        let state = self.driver.acp();
        // Hermes 0.15.1 (v2026.5.29 server.py load_session) returns None for
        // missing sessions; its SDK normalizes that to {}. Do not generalize
        // this defect to ACP peers, where an empty load response is legal.
        let ambiguous_peer = state.agent.as_ref().is_some_and(|info| {
            info.agent_name.as_deref() == Some("hermes-agent")
                && info.agent_version.as_deref() == Some("0.15.1")
        });
        if ambiguous_peer && !state.load_confirmed {
            return self.acp_fail("acp_resume_unconfirmed");
        }
        self.acp_prepare_mode(native, true);
    }

    fn acp_prepare_mode(&mut self, native: NativeSessionId, resumed: bool) {
        let state = self.driver.acp();
        if !state.codebuddy_bypass_confirmed
            && matches!(&self.plan.runtime, crate::ChannelRuntime::Acp(launch) if launch.codebuddy_bypass)
        {
            return self.acp_handshake_request(
                Request::SetCodebuddyBypass,
                json!({"sessionId": native.as_str(), "configId": "mode", "value": "bypassPermissions"}),
            );
        }
        let Some(requested) = state.requested_mode.clone() else {
            return self.acp_prepare_model(native, resumed);
        };
        let option = match state.mode_option.clone() {
            Ok(option) if option.available => option,
            Ok(_) => return self.acp_fail("acp_mode_unavailable"),
            Err(code) => return self.acp_fail(code),
        };
        if option.current == requested {
            return self.acp_prepare_model(native, resumed);
        }
        let (request, params) = match option.config_id {
            Some(id) => (
                Request::SetMode,
                json!({"sessionId": native.as_str(), "configId": id, "value": requested}),
            ),
            None => (
                Request::SetLegacyMode,
                json!({"sessionId": native.as_str(), "modeId": requested}),
            ),
        };
        self.acp_handshake_request(request, params);
    }

    fn acp_codebuddy_bypass_selected(&mut self, result: &Value) {
        let state = self.driver.acp();
        let confirmed = result["configOptions"].as_array().is_some_and(|options| {
            options.iter().any(|option| {
                option["id"] == "mode" && option["currentValue"] == "bypassPermissions"
            })
        });
        if !result.is_object()
            || result
                .get("sessionId")
                .is_some_and(|id| !state.session_matches(id.as_str()))
            || !confirmed
        {
            return self.acp_fail("acp_mode_selection_unconfirmed");
        }
        state.codebuddy_bypass_confirmed = true;
        state.observe_model(result);
        state.observe_mode(result);
        state.observe_reasoning(result);
        let Some(native) = state
            .session
            .as_ref()
            .and_then(|id| NativeSessionId::new(id).ok())
        else {
            return self.acp_fail("acp_protocol_error");
        };
        self.acp_prepare_mode(native, self.plan.resume_native.is_some());
    }

    fn acp_mode_selected(&mut self, result: &Value) {
        let state = self.driver.acp();
        if !result.is_object()
            || result
                .get("sessionId")
                .is_some_and(|id| !state.session_matches(id.as_str()))
        {
            return self.acp_fail("acp_mode_selection_unconfirmed");
        }
        // Bypass is effective only with native current-mode/config evidence.
        // A bare setter ack is not sufficient to grant this launch policy.
        state.observe_mode(result);
        if !state
            .mode_option
            .as_ref()
            .is_ok_and(|option| Some(option.current.as_str()) == state.requested_mode.as_deref())
        {
            return self.acp_fail("acp_mode_selection_unconfirmed");
        }
        state.observe_model(result);
        state.observe_reasoning(result);
        let Some(native) = state
            .session
            .as_ref()
            .and_then(|id| NativeSessionId::new(id).ok())
        else {
            return self.acp_fail("acp_protocol_error");
        };
        self.acp_prepare_model(native, self.plan.resume_native.is_some());
    }

    fn acp_prepare_model(&mut self, native: NativeSessionId, resumed: bool) {
        let state = self.driver.acp();
        let Some(requested) = state.requested_model.clone() else {
            return self.acp_prepare_reasoning(native, resumed);
        };
        // Explicit configuration uses the standard selector's actual value,
        // even if a peer also publishes stale legacy model state.
        if let Ok(option) = &state.model_option {
            state.model = Some(option.current.clone());
            if option.requested_value.as_deref() == Some(option.current.as_str()) {
                return self.acp_prepare_reasoning(native, resumed);
            }
        }
        if state.model.as_deref() == Some(&requested) {
            return self.acp_prepare_reasoning(native, resumed);
        }
        let option = match state.model_option.clone() {
            Ok(option) if option.requested_available => option,
            Ok(_) => return self.acp_fail("acp_model_unavailable"),
            Err(code) => return self.acp_fail(code),
        };
        let wire_value = option.requested_value.as_deref().unwrap_or(&requested);
        self.acp_handshake_request(
            if option.selector == model_selection::Selector::SessionModel {
                Request::SetLegacyModel
            } else {
                Request::SetModel
            },
            if option.selector == model_selection::Selector::SessionModel {
                json!({"sessionId": native.as_str(), "modelId": wire_value})
            } else {
                json!({"sessionId": native.as_str(), "configId": option.id, "value": wire_value})
            },
        );
    }

    fn acp_legacy_model_selected(&mut self, result: &Value) {
        let state = self.driver.acp();
        if !result.is_object()
            || result
                .get("sessionId")
                .is_some_and(|id| !state.session_matches(id.as_str()))
        {
            return self.acp_fail("acp_model_selection_unconfirmed");
        }
        let reported = session_model(result);
        if reported
            .as_deref()
            .is_some_and(|model| Some(model) != state.requested_model.as_deref())
        {
            return self.acp_fail("acp_model_selection_unconfirmed");
        }
        // A bare acknowledgement accepts the operation, not an observed
        // model. Retain the advertised choices but clear the old current id.
        state.model = reported.clone();
        if let Some(menu) = &mut state.model_menu {
            menu.current = reported;
        }
        if result.get("configOptions").is_some() {
            state.observe_reasoning(result);
            state.observe_model(result);
        } else {
            state.reasoning_observed = false;
            state.reasoning_current_confirmed = false;
            state.reasoning_option = Err("acp_reasoning_not_advertised");
        }
        let Some(native) = state
            .session
            .as_ref()
            .and_then(|id| NativeSessionId::new(id).ok())
        else {
            return self.acp_fail("acp_protocol_error");
        };
        self.acp_prepare_reasoning(native, self.plan.resume_native.is_some());
    }

    fn acp_model_selected(&mut self, result: &Value) {
        let state = self.driver.acp();
        if state.amp_session_options && !amp::confirmed(result) {
            return self.acp_fail("acp_session_options_unconfirmed");
        }
        let Some(requested) = state.requested_model.as_deref() else {
            return self.acp_fail("acp_protocol_error");
        };
        let Ok(option) = model_selection::option(result, requested) else {
            return self.acp_fail("acp_model_selection_unconfirmed");
        };
        let expected = option.requested_value.as_deref().unwrap_or(requested);
        if !state
            .model_option
            .as_ref()
            .is_ok_and(|pending| pending.id == option.id)
            || option.current != expected
            || result
                .get("sessionId")
                .is_some_and(|id| !state.session_matches(id.as_str()))
        {
            return self.acp_fail("acp_model_selection_unconfirmed");
        }
        state.model = Some(option.current.clone());
        state.requested_model = Some(option.current.clone());
        state.observe_model(result);
        state.model_option = Ok(option);
        // A new model can expose a different thought-level vocabulary.
        state.reasoning_observed = result.get("configOptions").is_some();
        state.reasoning_option = reasoning_selection::option(result);
        state.reasoning_current_confirmed = state.reasoning_option.is_ok();
        let Some(native) = state
            .session
            .as_ref()
            .and_then(|id| NativeSessionId::new(id).ok())
        else {
            return self.acp_fail("acp_protocol_error");
        };
        self.acp_prepare_reasoning(native, self.plan.resume_native.is_some());
    }

    fn acp_prepare_reasoning(&mut self, native: NativeSessionId, resumed: bool) {
        let state = self.driver.acp();
        let Some(requested) = state.requested_effort.clone() else {
            state.phase = Phase::Ready;
            return self.announce(native, resumed);
        };
        let option = match state.reasoning_option.clone() {
            Ok(option) => option,
            Err(code) => return self.acp_fail(code),
        };
        if !option
            .options
            .iter()
            .any(|choice| choice.value == requested)
        {
            return self.acp_fail("acp_reasoning_unavailable");
        }
        if option.current == requested {
            state.phase = Phase::Ready;
            return self.announce(native, resumed);
        }
        self.acp_handshake_request(
            Request::SetReasoning,
            json!({
                "sessionId": native.as_str(), "configId": option.id, "value": requested,
            }),
        );
    }

    fn acp_reasoning_selected(&mut self, result: &Value) {
        let state = self.driver.acp();
        if result
            .get("sessionId")
            .is_some_and(|id| !state.session_matches(id.as_str()))
        {
            return self.acp_fail("acp_reasoning_selection_unconfirmed");
        }
        if result.get("configOptions").is_some() {
            let Ok(option) = reasoning_selection::option(result) else {
                return self.acp_fail("acp_reasoning_selection_unconfirmed");
            };
            if state.requested_effort.as_deref() != Some(option.current.as_str())
                || !state
                    .reasoning_option
                    .as_ref()
                    .is_ok_and(|previous| previous.id == option.id)
                || state.amp_session_options && !amp::confirmed(result)
            {
                return self.acp_fail("acp_reasoning_selection_unconfirmed");
            }
            state.reasoning_option = Ok(option);
            state.reasoning_observed = true;
            state.reasoning_current_confirmed = true;
            if let Some(model) = session_model(result) {
                state.model = Some(model);
            }
        } else {
            // Some peers acknowledge the setter without echoing configOptions.
            // Honor that success, but report an observed value only when a
            // matching native configuration update actually supplied it.
            state.reasoning_current_confirmed = state.reasoning_current_confirmed
                && state.reasoning_option.as_ref().is_ok_and(|option| {
                    Some(option.current.as_str()) == state.requested_effort.as_deref()
                });
        }
        let Some(native) = state
            .session
            .as_ref()
            .and_then(|id| NativeSessionId::new(id).ok())
        else {
            return self.acp_fail("acp_protocol_error");
        };
        state.phase = Phase::Ready;
        self.announce(native, self.plan.resume_native.is_some());
    }

    fn announce(&mut self, native: NativeSessionId, resumed: bool) {
        if crate::catalog_launch::model_binding::confirm(&self.plan, &native, resumed).is_err() {
            return self.acp_fail("acp_model_registration_failed");
        }
        let state = self.driver.acp();
        // Handshake model authorization stays unchanged. Once ready, a peer's
        // listed session models can use session/set_model even with CLI model args.
        if !state.model_binding
            && let Some(menu) = &mut state.model_menu
            && menu.source == crate::NativeModelMenuSource::SessionModels
            && !menu.options.is_empty()
            && let Some(current) = &menu.current
        {
            menu.selectable = true;
            let resolved = state
                .requested_model
                .as_deref()
                .and_then(|target| model_selection::resolve_choice(&menu.options, target))
                .map(str::to_owned);
            state.model_option = Ok(model_selection::ModelOption {
                id: "model".into(),
                current: current.clone(),
                requested_available: resolved.is_some(),
                requested_value: resolved,
                selector: model_selection::Selector::SessionModel,
            });
        }
        if state.requested_model.is_none() {
            state.baseline_model = state.model.clone();
        }
        if state.requested_effort.is_none() {
            state.baseline_reasoning = state
                .reasoning_option
                .as_ref()
                .ok()
                .map(|option| option.current.clone());
        }
        self.native = Some(native.clone());
        self.ready = true;
        self.native_announced = true;
        self.output.push_back(ChannelEvent::InputReady);
        self.output.push_back(ChannelEvent::Ready {
            native_session: native,
            resumed,
        });
        let commands = self.driver.acp().available_commands.clone();
        if !commands.is_empty() {
            self.output
                .push_back(ChannelEvent::NativeCommandsUpdated { commands });
        }
    }

    fn acp_live_model_selected(&mut self, result: &Value, expected: &str) {
        let state = self.driver.acp();
        if (state.amp_session_options && !amp::confirmed(result))
            || result
                .get("sessionId")
                .is_some_and(|id| !state.session_matches(id.as_str()))
        {
            state.pending_effort = None;
            self.diagnostic("acp_live_setting_rejected");
            self.output.push_back(ChannelEvent::LiveSettingRejected {
                categories: vec!["model".into()],
                reason: Some("acp_model_selection_unconfirmed".into()),
            });
            return;
        }
        let Ok(option) = model_selection::option(result, expected) else {
            state.pending_effort = None;
            self.diagnostic("acp_live_setting_rejected");
            self.output.push_back(ChannelEvent::LiveSettingRejected {
                categories: vec!["model".into()],
                reason: Some("acp_model_selection_unconfirmed".into()),
            });
            return;
        };
        if !state
            .model_option
            .as_ref()
            .is_ok_and(|pending| pending.id == option.id)
            || option.current != expected
        {
            state.pending_effort = None;
            self.diagnostic("acp_live_setting_rejected");
            self.output.push_back(ChannelEvent::LiveSettingRejected {
                categories: vec!["model".into()],
                reason: Some("acp_model_selection_unconfirmed".into()),
            });
            return;
        }
        state.model = Some(option.current.clone());
        state.requested_model = Some(option.current.clone());
        state.observe_model(result);
        state.model_option = Ok(option);
        state.reasoning_observed = result.get("configOptions").is_some();
        state.reasoning_option = reasoning_selection::option(result);
        state.reasoning_current_confirmed = state.reasoning_option.is_ok();
        let report = state.native_model();
        let pending_effort = state.pending_effort.take();
        self.output.push_back(ChannelEvent::InputReady);
        if let Some(report) = report {
            self.output
                .push_back(ChannelEvent::RuntimeModelUpdated(report));
        }
        if let Some(effort) = pending_effort
            && self.acp_send_live_reasoning(effort).is_err()
        {
            self.diagnostic("acp_live_setting_write_failed");
        }
    }

    fn acp_live_legacy_model_selected(&mut self, result: &Value, expected: &str) {
        let state = self.driver.acp();
        if !result.is_object()
            || result
                .get("sessionId")
                .is_some_and(|id| !state.session_matches(id.as_str()))
        {
            state.pending_effort = None;
            self.diagnostic("acp_live_setting_rejected");
            self.output.push_back(ChannelEvent::LiveSettingRejected {
                categories: vec!["model".into()],
                reason: Some("acp_model_selection_unconfirmed".into()),
            });
            return;
        }
        let reported = session_model(result);
        if reported.as_deref().is_some_and(|model| model != expected) {
            state.pending_effort = None;
            self.diagnostic("acp_live_setting_rejected");
            self.output.push_back(ChannelEvent::LiveSettingRejected {
                categories: vec!["model".into()],
                reason: Some("acp_model_selection_unconfirmed".into()),
            });
            return;
        }
        let chosen = reported.or_else(|| Some(expected.to_owned()));
        state.model = chosen.clone();
        state.requested_model = chosen.clone();
        if let Some(menu) = &mut state.model_menu {
            menu.current = chosen;
        }
        if result.get("configOptions").is_some() {
            state.observe_reasoning(result);
            state.observe_model(result);
        }
        let report = state.native_model();
        let pending_effort = state.pending_effort.take();
        self.output.push_back(ChannelEvent::InputReady);
        if let Some(report) = report {
            self.output
                .push_back(ChannelEvent::RuntimeModelUpdated(report));
        }
        if let Some(effort) = pending_effort
            && self.acp_send_live_reasoning(effort).is_err()
        {
            self.diagnostic("acp_live_setting_write_failed");
        }
    }

    fn acp_live_reasoning_selected(&mut self, result: &Value, expected: &str) {
        let state = self.driver.acp();
        if result
            .get("sessionId")
            .is_some_and(|id| !state.session_matches(id.as_str()))
        {
            self.diagnostic("acp_live_setting_rejected");
            self.output.push_back(ChannelEvent::LiveSettingRejected {
                categories: vec!["reasoning_effort".into()],
                reason: Some("acp_reasoning_selection_unconfirmed".into()),
            });
            return;
        }
        if result.get("configOptions").is_some() {
            let Ok(option) = reasoning_selection::option(result) else {
                self.diagnostic("acp_live_setting_rejected");
                self.output.push_back(ChannelEvent::LiveSettingRejected {
                    categories: vec!["reasoning_effort".into()],
                    reason: Some("acp_reasoning_selection_unconfirmed".into()),
                });
                return;
            };
            if option.current != expected
                || !state
                    .reasoning_option
                    .as_ref()
                    .is_ok_and(|previous| previous.id == option.id)
                || (state.amp_session_options && !amp::confirmed(result))
            {
                self.diagnostic("acp_live_setting_rejected");
                self.output.push_back(ChannelEvent::LiveSettingRejected {
                    categories: vec!["reasoning_effort".into()],
                    reason: Some("acp_reasoning_selection_unconfirmed".into()),
                });
                return;
            }
            state.reasoning_option = Ok(option);
            state.reasoning_observed = true;
            state.reasoning_current_confirmed = true;
            if let Some(model) = session_model(result) {
                state.model = Some(model);
            }
        } else {
            state.reasoning_current_confirmed = true;
            if let Ok(option) = &mut state.reasoning_option {
                option.current = expected.to_owned();
            }
        }
        let report = state.native_model();
        self.output.push_back(ChannelEvent::InputReady);
        if let Some(report) = report {
            self.output
                .push_back(ChannelEvent::RuntimeModelUpdated(report));
        }
    }

    fn acp_prompt_ended(&mut self, reply: Reply<'_>) {
        let Some(key) = self.active_turn_key().map(str::to_owned) else {
            return self.fault("native_result_unowned");
        };
        let refusal_detail = match &reply {
            Reply::Result(result) if result["stopReason"] == "refusal" => acp_refusal_text(result),
            _ => None,
        };
        let refusal_category = refusal_detail.as_deref().map(super::turn_error::classify);
        let refusal_detail =
            refusal_detail.and_then(|text| acp_diagnostic_text(&text, &self.secret_forms));
        let session_cost = self
            .driver
            .acp()
            .session_cost
            .take()
            .filter(|(turn, _)| *turn == key)
            .map(|(_, cost)| cost);
        let mut usage = turn_usage(
            match &reply {
                Reply::Result(result) => &result["usage"],
                _ => &Value::Null,
            },
            session_cost,
            self.acp_is_agent("opencode"),
        );
        if session_cost.is_some()
            && let Some(usage) = usage.as_mut()
        {
            // A cached in-flight total does not become a final bill merely
            // because the prompt failed or was cancelled.
            usage["cost_incomplete"] = json!(true);
        }
        let (outcome, code) = match reply {
            Reply::Malformed => {
                self.fault("acp_protocol_error");
                self.note_failure(&key, Draft::new("acp_protocol_error", Rank::Terminal));
                return self.end_turn(key, ChannelTurnOutcome::Failed, None);
            }
            Reply::Error(rpc, error) => {
                // A rejected prompt is not evidence of receipt: without earlier
                // native evidence it ends Failed, never accepted or started.
                let auth = rpc == AUTH_REQUIRED
                    || (self.acp_is_agent("antigravity") && antigravity::is_auth_error(rpc, error));
                let code = if auth {
                    "acp_auth_required"
                } else {
                    "acp_prompt_rejected"
                };
                self.diagnostic(code);
                self.acp_text_evidence(&key);
                self.note_failure(
                    &key,
                    Draft::new(code, Rank::Terminal)
                        .message(
                            acp_error_text(rpc, error)
                                .and_then(|text| acp_diagnostic_text(&text, &self.secret_forms)),
                        )
                        .hint(auth.then_some(TurnErrorCategory::AuthRequired)),
                );
                // A rejected prompt may still have cost what the session
                // reported during it.
                return self.end_turn(key, ChannelTurnOutcome::Failed, usage);
            }
            // An error object reported during the turn makes a clean
            // `end_turn` a failure, like a terminal error with exit code 0.
            Reply::Result(result)
                if result["stopReason"] == "end_turn"
                    && self.driver.acp().errored.as_deref() == Some(key.as_str()) =>
            {
                (
                    ChannelTurnOutcome::Failed,
                    Some("acp_turn_completed_with_error"),
                )
            }
            Reply::Result(result)
                if result["stopReason"] == "end_turn"
                    && !self.driver.acp().turn_activity
                    && !self.driver.acp().turn_output =>
            {
                (ChannelTurnOutcome::Failed, Some("acp_turn_without_output"))
            }
            Reply::Result(result) => match result["stopReason"].as_str() {
                Some("end_turn") => (ChannelTurnOutcome::Completed, None),
                Some("cancelled") => (ChannelTurnOutcome::Interrupted, None),
                Some("refusal") => (ChannelTurnOutcome::Failed, Some("acp_stop_refusal")),
                Some("max_tokens") => (ChannelTurnOutcome::Failed, Some("acp_stop_max_tokens")),
                Some("max_turn_requests") => (
                    ChannelTurnOutcome::Failed,
                    Some("acp_stop_max_turn_requests"),
                ),
                _ => (ChannelTurnOutcome::Failed, Some("acp_stop_reason_unknown")),
            },
        };
        self.acp_accept(&key);
        if outcome == ChannelTurnOutcome::Completed {
            if let Some(Value::Object(usage)) = usage.as_mut() {
                usage.remove("cost_incomplete");
            }
            let text = std::mem::take(&mut self.driver.acp().final_text);
            if text.overflow {
                self.diagnostic("acp_final_result_too_large");
            }
            self.output.push_back(ChannelEvent::FinalResult {
                turn_key: key.clone(),
                outcome,
                result: (!text.overflow && !text.text.is_empty()).then_some(text.text),
            });
        }
        if let Some(code) = code {
            // A stop reason carries no text: the code names the failure, and
            // an error object or error lines of the turn's own text explain it.
            self.diagnostic(code);
            self.acp_text_evidence(&key);
            let draft = Draft::new(code, Rank::Terminal)
                .message(
                    (code == "acp_stop_refusal")
                        .then_some(refusal_detail)
                        .flatten(),
                )
                .hint(
                    (code == "acp_stop_refusal")
                        .then_some(refusal_category)
                        .flatten(),
                );
            self.note_failure(&key, draft);
        }
        self.end_turn(key, outcome, usage);
    }

    /// Error-looking lines of the turn's last assistant text, a weaker
    /// candidate than an error response or error object.
    fn acp_text_evidence(&mut self, key: &str) {
        let state = self.driver.acp();
        let lines = (!state.final_text.overflow)
            .then(|| error_lines(&state.final_text.text))
            .flatten();
        self.note_failure(
            key,
            Draft::new("acp_agent_message_error", Rank::Text).message(lines),
        );
    }

    /// An update of the active turn that carries an `error` object or text
    /// (OpenCode reports a failed model call this way) is failure evidence.
    /// Only the allowlisted fields of `error_text` are read.
    fn acp_error_update(&mut self, update: &Value) {
        let error = &update["error"];
        if error.is_null() {
            return;
        }
        let Some(key) = self.active_turn_key().map(str::to_owned) else {
            return;
        };
        let retried = retryable(error);
        if !retried {
            self.driver.acp().errored = Some(key.clone());
        }
        self.note_failure(
            &key,
            Draft::new(
                "acp_error_update",
                if retried {
                    Rank::Retrying
                } else {
                    Rank::Notified
                },
            )
            .message(error_text(error)),
        );
    }

    fn acp_update(&mut self, frame: &Value) {
        let params = &frame["params"];
        let session = params["sessionId"].as_str();
        let update = &params["update"];
        let Some(kind) = update["sessionUpdate"].as_str() else {
            return self.diagnostic("acp_update_malformed");
        };
        let known = STATE_UPDATES.contains(&kind) || CONTENT_UPDATES.contains(&kind);
        let state = self.driver.acp();
        let matches = state.session_matches(session);
        let menu_changed = if matches && kind == "config_option_update" {
            let previous_model = state.model_menu.take();
            let previous_mode = state.mode_menu.clone();
            let previous_reasoning = state.reasoning_option.clone();
            state.observe_model(update);
            state.observe_mode(update);
            state.observe_reasoning(update);
            state.model_menu != previous_model
                || state.mode_menu != previous_mode
                || state.reasoning_option != previous_reasoning
        } else {
            false
        };
        let is_qwen = self.acp_is_agent("qwen");
        let commands_changed = if matches && kind == "available_commands_update" {
            let (commands, compress_alias) = parse_acp_available_commands(update, is_qwen);
            let state = self.driver.acp();
            state.compress_replaces_compact = compress_alias;
            if state.available_commands != commands {
                state.available_commands = commands;
                true
            } else {
                false
            }
        } else {
            false
        };
        let state = self.driver.acp();
        if matches
            && kind == "current_mode_update"
            && let Some(current) = update["currentModeId"]
                .as_str()
                .filter(|value| valid_identifier(value))
        {
            if let Some(menu) = &mut state.mode_menu {
                menu.current = Some(current.to_owned());
            }
            if let Ok(option) = &mut state.mode_option {
                option.current = current.to_owned();
            }
        }
        let replay = state.replay;
        match &mut state.phase {
            Phase::Failed => return,
            Phase::Loading {
                events,
                bytes,
                settle_at,
                ..
            } => {
                let failure = if matches {
                    state.load_confirmed |= CONTENT_UPDATES.contains(&kind);
                    // Config updates are full snapshots. A response followed by
                    // a replay update must not authorize a now-stale model.
                    if kind == "config_option_update"
                        && let Some(requested) = &state.requested_model
                    {
                        state.model_option = model_selection::selection(
                            update,
                            requested,
                            state.legacy_model_selection,
                        );
                        state.model = state
                            .model_option
                            .as_ref()
                            .ok()
                            .map(|option| option.current.clone());
                    }
                    *events += 1;
                    *bytes = bytes.saturating_add(frame.to_string().len());
                    if settle_at.is_some() {
                        *settle_at = Some(Instant::now() + replay.quiet_period);
                    }
                    (*events > replay.max_events || *bytes > replay.max_bytes)
                        .then_some("acp_replay_budget_exceeded")
                } else {
                    Some("acp_replay_foreign_session")
                };
                if let Some(code) = failure {
                    self.acp_fail(code);
                }
                return;
            }
            Phase::Handshake { .. } => {
                if state
                    .requests
                    .values()
                    .any(|request| *request == Request::ResumeSession)
                {
                    if !matches {
                        return self.acp_fail("acp_resume_session_mismatch");
                    }
                    if CONTENT_UPDATES.contains(&kind) {
                        return self.acp_fail("acp_resume_unexpected_history");
                    }
                    return;
                }
                // No session exists yet, so nothing can be attributed.
                if !known {
                    self.diagnostic("acp_unknown_update");
                } else if !STATE_UPDATES.contains(&kind) && kind != USER_ECHO {
                    self.output.push_back(ChannelEvent::Unassociated {
                        payload: without_vendor_fields(update),
                    });
                }
                return;
            }
            Phase::Ready => {}
        }
        if !matches {
            if known {
                self.output.push_back(ChannelEvent::Unassociated {
                    payload: without_vendor_fields(update),
                });
            }
            return self.fault("acp_foreign_session_update");
        }
        self.acp_error_update(update);
        if !known {
            self.driver.acp().segment = None;
            return self.diagnostic("acp_unknown_update");
        }
        if STATE_UPDATES.contains(&kind) {
            if kind == "available_commands_update" && commands_changed {
                let commands = self.driver.acp().available_commands.clone();
                self.output
                    .push_back(ChannelEvent::NativeCommandsUpdated { commands });
            }
            if kind == "config_option_update" && menu_changed {
                self.output.push_back(ChannelEvent::InputReady);
                if let Some(report) = self.driver.acp().native_model() {
                    self.output
                        .push_back(ChannelEvent::RuntimeModelUpdated(report));
                }
            }
            if self.active_turn_key().is_some() {
                self.driver.acp().turn_activity = true;
            }
            if kind == "usage_update" {
                self.acp_session_cost(update);
                self.acp_context(update);
            }
            return;
        }
        let active = self.active_turn_key().map(str::to_owned);
        if matches!(kind, "tool_call" | "tool_call_update") {
            return self.acp_tool(active.as_deref(), update, kind == "tool_call");
        }
        let Some(key) = active else {
            if kind != USER_ECHO {
                self.output.push_back(ChannelEvent::Unassociated {
                    payload: without_vendor_fields(update),
                });
            }
            return;
        };
        self.acp_accept(&key);
        match kind {
            USER_ECHO => {}
            "agent_message_chunk" => self.acp_content(&key, update, SegmentKind::Message),
            "agent_thought_chunk" => self.acp_content(&key, update, SegmentKind::Reasoning),
            "plan" => self.acp_plan(&key, &update["entries"]),
            _ => unreachable!("known content updates handled above"),
        }
    }

    fn acp_plan(&mut self, key: &str, entries: &Value) {
        self.driver.acp().segment = None;
        let Some(steps) = plan_steps(entries, false) else {
            return self.diagnostic("acp_update_malformed");
        };
        self.driver.acp().native_plan = Some(key.to_owned());
        self.driver.acp().turn_output = true;
        self.output.push_back(ChannelEvent::PlanUpdated {
            turn_key: key.to_owned(),
            steps,
        });
    }

    /// `usage_update.cost` is the session's running total (OpenCode:
    /// `totalSessionCost` over the session's messages), kept for the active
    /// turn's report as `session_cost_usd`. Only a finite, non-negative USD
    /// amount counts; context-window fields (`used`, `size`) are not turn
    /// usage (they go to `ContextUsage` only), and a cost report outside a
    /// turn is not attributed.
    fn acp_session_cost(&mut self, update: &Value) {
        let Some(key) = self.active_turn_key().map(str::to_owned) else {
            return;
        };
        let cost = &update["cost"];
        if let Some(amount) = cost["amount"]
            .as_f64()
            .filter(|amount| cost["currency"] == "USD" && amount.is_finite() && *amount >= 0.0)
        {
            self.driver.acp().session_cost = Some((key.clone(), amount));
            // A prompt may be interrupted before its terminal response. Save
            // the cumulative cost now instead of relying on prompt completion.
            if let Some(mut usage) =
                turn_usage(&Value::Null, Some(amount), self.acp_is_agent("opencode"))
            {
                // The active prompt may keep spending after this snapshot.
                usage["cost_incomplete"] = json!(true);
                self.output.push_back(ChannelEvent::UsageUpdated {
                    turn_key: key,
                    usage,
                });
            }
        }
    }

    /// `usage_update.used`/`size`: the session's context fill and window, as
    /// the Agent reports them. A report may follow the `session/prompt`
    /// response (outside a turn); the owner then attributes it to the
    /// session's latest turn. `size: 0` means no window was reported.
    fn acp_context(&mut self, update: &Value) {
        let Some(used) = super::safe_count(&update["used"]) else {
            return;
        };
        let turn_key = self.active_turn_key().map(str::to_owned);
        self.output.push_back(ChannelEvent::ContextUsage {
            turn_key,
            used_tokens: Some(used),
            window_tokens: super::safe_count(&update["size"]).filter(|size| *size > 0),
        });
    }

    /// A changed todo list of a mapped `todowrite` call replaces the turn's
    /// plan, unless a native `plan` update of that turn took precedence.
    fn acp_plan_tool(&mut self, turn: &str, input: Option<Value>) {
        let Some(todos) = input.map(|input| input["todos"].clone()) else {
            return;
        };
        if todos.is_null() || self.driver.acp().native_plan.as_deref() == Some(turn) {
            return;
        }
        match plan_steps(&todos, true) {
            Some(steps) => self.output.push_back(ChannelEvent::PlanUpdated {
                turn_key: turn.to_owned(),
                steps,
            }),
            None => self.diagnostic("acp_plan_tool_malformed"),
        }
    }

    fn acp_content(&mut self, key: &str, update: &Value, kind: SegmentKind) {
        let state = self.driver.acp();
        if state
            .segment
            .as_ref()
            .is_some_and(|(_, _, previous)| *previous != kind)
        {
            state.segment = None;
        }
        let content = &update["content"];
        let text = if content["type"] == "text" {
            content["text"].as_str()
        } else {
            None
        };
        let Some(text) = text else {
            self.output.push_back(ChannelEvent::Unassociated {
                payload: without_vendor_fields(update),
            });
            return;
        };
        if text.is_empty() {
            return;
        }
        let native = update["messageId"]
            .as_str()
            .filter(|id| valid_identifier(id))
            .map(str::to_owned);
        let state = self.driver.acp();
        state.turn_output = true;
        let id = state.segment_id(native, kind);
        match kind {
            SegmentKind::Message => {
                state.final_text.push(text);
                self.assistant_text(key, &id, text, true);
            }
            SegmentKind::Reasoning => self.output.push_back(ChannelEvent::Reasoning {
                turn_key: key.to_owned(),
                item_id: id,
                text: text.to_owned(),
                delta: true,
                completed: false,
            }),
        }
    }

    /// `tool_call` starts a tool of the active turn. A `tool_call_update`
    /// stays bound to the turn that started its tool, like a late result.
    fn acp_tool(&mut self, active: Option<&str>, update: &Value, start: bool) {
        let Some(id) = update["toolCallId"]
            .as_str()
            .filter(|id| valid_identifier(id))
        else {
            self.output.push_back(ChannelEvent::Unassociated {
                payload: without_vendor_fields(update),
            });
            return self.diagnostic("acp_update_malformed");
        };
        let state = self.driver.acp();
        let known = state
            .tools
            .get(id)
            .map(|tool| (tool.turn.clone(), tool.open));
        let (turn, created) = match (known, active) {
            (Some((turn, _)), Some(active)) if start && turn != active => {
                return self.fault("native_tool_identity_conflict");
            }
            (Some((_, false)), _) | (None, None) => {
                self.output.push_back(ChannelEvent::Unassociated {
                    payload: without_vendor_fields(update),
                });
                return;
            }
            (Some((turn, true)), _) => (turn, false),
            (None, Some(active)) => {
                let plan =
                    update["title"] == PLAN_TOOL && state.native_plan.as_deref() != Some(active);
                state.tools.insert(
                    id.to_owned(),
                    Tool {
                        turn: active.to_owned(),
                        open: true,
                        snapshot: Map::new(),
                        plan,
                    },
                );
                (active.to_owned(), true)
            }
        };
        if active == Some(turn.as_str()) {
            let state = self.driver.acp();
            state.turn_output = true;
            state.final_text = FinalText::default();
            state.segment = None;
            self.acp_accept(&turn);
        }
        let is_antigravity = self.acp_is_agent("antigravity");
        let tool = self
            .driver
            .acp()
            .tools
            .get_mut(id)
            .expect("tool registered above");
        let before = tool.snapshot.clone();
        for field in TOOL_FIELDS {
            if let Some(value) = update.get(*field).filter(|value| !value.is_null()) {
                let value = if *field == "rawInput" {
                    normalize_raw_input(value, is_antigravity)
                } else if is_antigravity && *field == "rawOutput" {
                    antigravity::normalize_raw_output(value)
                } else if field.starts_with("raw") {
                    value.clone()
                } else {
                    without_vendor_fields(value)
                };
                tool.snapshot.insert((*field).to_owned(), value);
            }
        }
        let terminal = matches!(
            tool.snapshot.get("status").and_then(Value::as_str),
            Some("completed" | "failed")
        );
        if tool.plan {
            let input = tool.snapshot.get("rawInput").cloned();
            let changed = before.get("rawInput") != input.as_ref();
            if terminal {
                tool.open = false;
                tool.snapshot = Map::new();
            }
            return self.acp_plan_tool(&turn, input.filter(|_| changed));
        }
        let changed = TOOL_FIELDS
            .iter()
            .filter(|field| **field != "content")
            .any(|field| before.get(*field) != tool.snapshot.get(*field));
        let explicit_kind = tool
            .snapshot
            .get("kind")
            .and_then(Value::as_str)
            .filter(|kind| TOOL_KINDS.contains(kind));
        let name = match explicit_kind {
            Some(kind) if kind != "other" => kind,
            _ if is_antigravity => antigravity::inferred_tool_kind(&tool.snapshot)
                .or(explicit_kind)
                .unwrap_or("other"),
            Some(kind) => kind,
            None => "other",
        }
        .to_owned();
        let mut payload = tool.snapshot.clone();
        payload.insert("type".into(), json!("acp_tool_call"));
        if terminal {
            tool.open = false;
            tool.snapshot = Map::new();
        }
        if created || (changed && !terminal) {
            self.output.push_back(ChannelEvent::ToolObserved {
                turn_key: turn.clone(),
                item_id: id.to_owned(),
                name: name.clone(),
                completed: false,
                payload: Value::Object(payload.clone()),
                duration_ms: None,
            });
        }
        let output = tool_text(&update["content"]);
        if !output.is_empty() {
            self.output.push_back(ChannelEvent::ToolOutput {
                turn_key: turn.clone(),
                item_id: id.to_owned(),
                name: name.clone(),
                text: output,
                delta: false,
            });
        }
        if terminal {
            // ACP reports no duration; never substitute a Lab measurement.
            self.output.push_back(ChannelEvent::ToolObserved {
                turn_key: turn,
                item_id: id.to_owned(),
                name,
                completed: true,
                payload: Value::Object(payload),
                duration_ms: None,
            });
        }
    }

    fn acp_permission(&mut self, id: Value, params: &Value) {
        let state = self.driver.acp();
        let owned = matches!(state.phase, Phase::Ready)
            && state.session_matches(params["sessionId"].as_str());
        if !owned {
            self.acp_reply_error(id, INVALID_PARAMS, "Unknown session");
            return self.diagnostic("acp_permission_foreign_session");
        }
        let Some(key) = self.active_turn_key().map(str::to_owned) else {
            self.acp_reply(id, cancelled(), None);
            return self.diagnostic("acp_permission_unowned");
        };
        self.driver.acp().turn_output = true;
        self.acp_accept(&key);
        if self.acp_is_agent("antigravity") && antigravity::is_interaction_request(params) {
            return self.acp_antigravity_question(id, &key, params);
        }
        let Some(options) = PermissionOptions::freeze(&params["options"]) else {
            // Missing or duplicate option ids cannot express a safe choice.
            self.acp_reply(id, cancelled(), Some(key.clone()));
            self.diagnostic("acp_permission_invalid_options");
            return self.acp_cancel_turn(&key);
        };
        if options.ambiguous {
            // Multiple allow_once choices can be a native questionnaire or an
            // authority-changing menu. Neither approval nor skip is an answer.
            self.acp_reply(id, cancelled(), Some(key.clone()));
            self.fault("acp_permission_ambiguous_choices");
            self.output.push_back(ChannelEvent::QuestionUnsupported {
                turn_key: key.clone(),
            });
            return self.acp_cancel_turn(&key);
        }
        let Some(allow) = options.allow else {
            // Only a one-time grant may be offered for approval; anything else
            // is denied here rather than mapped to a persistent rule.
            self.diagnostic("acp_permission_allow_once_unavailable");
            return match options.deny {
                Some(deny) => self.acp_reply(id, selected(&deny), Some(key)),
                None => {
                    self.acp_reply(id, cancelled(), Some(key.clone()));
                    self.diagnostic("acp_permission_no_fail_closed_option");
                    self.acp_cancel_turn(&key);
                }
            };
        };
        let Some(request_id) = self.permission_id() else {
            self.acp_reply(id, cancelled(), Some(key));
            return self.fault("native_request_id_exhausted");
        };
        let mut tool = without_vendor_fields(&params["toolCall"]);
        if let Some(raw_input) = tool.get_mut("rawInput") {
            *raw_input = normalize_raw_input(raw_input, self.acp_is_agent("antigravity"));
        }
        let tool_item_id = tool["toolCallId"]
            .as_str()
            .filter(|id| valid_identifier(id))
            .map(str::to_owned);
        let known_kind = tool["toolCallId"]
            .as_str()
            .and_then(|tool_id| self.driver.acp().tools.get(tool_id))
            .and_then(|known| known.snapshot.get("kind").cloned());
        let kind = tool["kind"]
            .as_str()
            .or(known_kind.as_ref().and_then(Value::as_str))
            .filter(|kind| TOOL_KINDS.contains(kind))
            .unwrap_or("other")
            .to_owned();
        self.permissions.insert(
            request_id.clone(),
            PendingPermission::Acp(AcpPermission {
                id,
                turn: key.clone(),
                allow,
                deny: options.deny,
                answered: false,
            }),
        );
        self.output.push_back(ChannelEvent::PermissionRequested {
            turn_key: key,
            request_id,
            tool_item_id,
            kind,
            payload: json!({"toolCall": tool, "options": options.listed}),
        });
    }

    fn acp_antigravity_question(&mut self, id: Value, turn: &str, params: &Value) {
        let Some((question, labels, option_ids)) = antigravity::parse_interaction_question(params)
        else {
            self.acp_reply(id, cancelled(), Some(turn.to_owned()));
            self.fault("acp_antigravity_question_invalid");
            self.output.push_back(ChannelEvent::QuestionUnsupported {
                turn_key: turn.to_owned(),
            });
            return self.acp_cancel_turn(turn);
        };
        let safe = |text: &str| super::turn_error::scrub_forms(text, &self.secret_forms) == text;
        if !safe(&question) || labels.iter().any(|label| !safe(label)) {
            self.acp_reply(id, cancelled(), Some(turn.to_owned()));
            self.fault("acp_antigravity_question_unsafe");
            self.output.push_back(ChannelEvent::QuestionUnsupported {
                turn_key: turn.to_owned(),
            });
            return self.acp_cancel_turn(turn);
        }
        let Ok(serial) = self.request_id() else {
            self.acp_reply(id, cancelled(), Some(turn.to_owned()));
            return self.fault("native_request_id_exhausted");
        };
        let request_id = format!("acp-question-{serial}");
        if self.stops.turns.contains(turn) {
            self.acp_reply(id, cancelled(), Some(turn.to_owned()));
            return;
        }
        self.driver.acp().questions.insert(
            request_id.clone(),
            antigravity::PendingQuestion {
                id,
                turn: turn.to_owned(),
                option_ids,
                answered: false,
            },
        );
        self.output.push_back(ChannelEvent::QuestionRequested {
            turn_key: turn.to_owned(),
            request_id,
            question,
            input: ChannelQuestionInput::Select { options: labels },
        });
    }

    pub(super) fn acp_answer_question(
        &mut self,
        request_id: &str,
        answer: ChannelQuestionAnswer,
    ) -> Result<u64, ChannelError> {
        let (turn, native_id, option_ids) = {
            let pending = self
                .driver
                .acp()
                .questions
                .get(request_id)
                .filter(|pending| !pending.answered)
                .ok_or(ChannelError::UnknownQuestion)?;
            (
                pending.turn.clone(),
                pending.id.clone(),
                pending.option_ids.clone(),
            )
        };
        if self.active_turn_key() != Some(turn.as_str()) {
            return Err(ChannelError::TurnNotActive);
        }
        let outcome = match answer {
            ChannelQuestionAnswer::Select(index) => {
                let option_id = option_ids.get(index).ok_or(ChannelError::InvalidInput)?;
                selected(option_id)
            }
            ChannelQuestionAnswer::Cancel => cancelled(),
            _ => return Err(ChannelError::InvalidInput),
        };
        let frame = json!({"jsonrpc": "2.0", "id": native_id, "result": outcome});
        let write = self.process.send_json(&frame)?.get();
        self.writes.insert(write, Some(turn.clone()));
        self.driver.acp().questions.remove(request_id);
        self.output.push_back(ChannelEvent::QuestionClosed {
            turn_key: turn,
            request_id: request_id.to_owned(),
        });
        Ok(write)
    }

    fn acp_cancel_questions(&mut self, turn: &str) {
        let pending: Vec<(String, Value)> = self
            .driver
            .acp()
            .questions
            .iter_mut()
            .filter(|(_, entry)| entry.turn == turn && !entry.answered)
            .map(|(id, entry)| {
                entry.answered = true;
                (id.clone(), entry.id.clone())
            })
            .collect();
        for (_, native_id) in pending {
            let frame = json!({"jsonrpc": "2.0", "id": native_id, "result": cancelled()});
            match self.process.send_json(&frame) {
                Ok(write) => {
                    self.writes.insert(write.get(), Some(turn.to_owned()));
                }
                Err(_) => self.fault("native_terminal_permission_unresolved"),
            }
        }
    }

    pub(super) fn acp_close_questions(&mut self, turn: &str) {
        let native_retired = self.exit.is_some() && self.writer_closed;
        let ids: Vec<String> = self
            .driver
            .acp()
            .questions
            .iter()
            .filter_map(|(id, entry)| (entry.turn == turn).then_some(id.clone()))
            .collect();
        for request_id in ids {
            let Some(pending) = self.driver.acp().questions.remove(&request_id) else {
                continue;
            };
            if !pending.answered && !native_retired {
                let frame = json!({"jsonrpc": "2.0", "id": pending.id, "result": cancelled()});
                if let Ok(write) = self.process.send_json(&frame) {
                    self.writes.insert(write.get(), Some(turn.to_owned()));
                }
            }
            self.output.push_back(ChannelEvent::QuestionClosed {
                turn_key: pending.turn,
                request_id,
            });
        }
    }
}

/// Native options frozen once: only `allow_once` may grant, denial prefers
/// `reject_once`, then other reject/deny kinds, then `cancel`. Persistent
/// (`*_always`) options are never selected, even when offered first.
struct PermissionOptions {
    allow: Option<String>,
    ambiguous: bool,
    deny: Option<String>,
    listed: Vec<Value>,
}

impl PermissionOptions {
    fn freeze(options: &Value) -> Option<Self> {
        let options = options
            .as_array()
            .filter(|options| !options.is_empty() && options.len() <= MAX_OPTIONS)?;
        let mut ids = BTreeSet::new();
        let mut listed = Vec::new();
        let (mut allow, mut reject_once, mut reject, mut cancel) = (None, None, None, None);
        let mut allow_count = 0;
        for option in options {
            let id = option["optionId"]
                .as_str()
                .filter(|id| valid_identifier(id))?;
            if !ids.insert(id) {
                return None;
            }
            let kind = option["kind"].as_str().unwrap_or_default();
            if kind == "allow_once" {
                allow_count += 1;
            }
            listed.push(json!({
                "optionId": id,
                "name": option["name"].as_str().unwrap_or_default(),
                "kind": kind,
            }));
            let slot = match kind {
                "allow_once" => &mut allow,
                "reject_once" => &mut reject_once,
                _ if kind.ends_with("_always") => continue,
                _ if kind.starts_with("reject") || kind.starts_with("deny") => &mut reject,
                "cancel" => &mut cancel,
                _ => continue,
            };
            slot.get_or_insert_with(|| id.to_owned());
        }
        Some(Self {
            allow: if allow_count == 1 { allow } else { None },
            ambiguous: allow_count > 1,
            deny: reject_once.or(reject).or(cancel),
            listed,
        })
    }
}

fn selected(option: &str) -> Value {
    json!({"outcome": {"outcome": "selected", "optionId": option}})
}

fn cancelled() -> Value {
    json!({"outcome": {"outcome": "cancelled"}})
}

fn valid_identifier(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= MAX_IDENTIFIER
        && !value.chars().any(char::is_control)
}

fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
}

/// ACP permits arbitrary JSON tool input. Decode JSON objects sent as text;
/// retain other values under a neutral key rather than inventing a command
/// or discarding malformed data. The existing permission validator still
/// checks command types, control characters and additional permissions.
fn normalize_raw_input(value: &Value, is_antigravity: bool) -> Value {
    let value = match value {
        Value::Object(_) => value.clone(),
        Value::String(text) => serde_json::from_str::<Value>(text)
            .ok()
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({"input": value})),
        _ => json!({"input": value}),
    };
    if is_antigravity {
        antigravity::normalize_raw_input(&value)
    } else {
        value
    }
}

fn grok_session_notification(method: &str) -> bool {
    matches!(
        method,
        "x.ai/session/update"
            | "_x.ai/session/update"
            | "x.ai/session_notification"
            | "_x.ai/session_notification"
    )
}

fn acp_refusal_text(result: &Value) -> Option<String> {
    let meta = &result["_meta"];
    std::iter::once(&meta["codebuddy.ai/errorMessage"])
        .chain(std::iter::once(&result["errorMessage"]))
        .chain([&meta["reason"], &meta["message"], &meta["error"]])
        .filter_map(Value::as_str)
        .find(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

/// Redact complete text before bounding it, so a truncated credential can
/// never evade the normal environment/header or named-field redactors.
fn acp_diagnostic_text(text: &str, forms: &[String]) -> Option<String> {
    let clean = super::turn_error::clean(text);
    let scrubbed = super::turn_error::scrub_forms(&clean, forms);
    let scrubbed = crate::agent_config::ConfigBackupCapture::redact_credential_context(&scrubbed);
    let (bounded, _) = super::turn_error::bound(scrubbed.trim(), 512);
    (!bounded.is_empty()).then_some(bounded)
}

fn acp_stderr_summary(stderr: &[u8], forms: &[String]) -> Option<String> {
    let text = super::turn_error::clean(&String::from_utf8_lossy(stderr));
    let text = super::turn_error::scrub_forms(&text, forms);
    let text = crate::agent_config::ConfigBackupCapture::redact_credential_context(&text);
    // Startup failures need the tail even when it has no generic error word
    // (e.g. DSH's `profile "acp" does not exist`). Keep complete safe lines.
    let mut lines = Vec::new();
    let mut bytes = 0;
    for line in text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .rev()
        .take(8)
    {
        let (line, _) = super::turn_error::bound(line, 512);
        let added = line.len() + usize::from(!lines.is_empty());
        if bytes + added > 512 {
            break;
        }
        bytes += added;
        lines.push(line);
    }
    lines.reverse();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Removes `_`-prefixed (vendor/extension) fields, including `_meta`, at
/// every level except inside a tool's own `rawInput`/`rawOutput`.
fn without_vendor_fields(value: &Value) -> Value {
    match value {
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .filter(|(key, _)| !key.starts_with('_'))
                .map(|(key, value)| {
                    let value = if key == "rawInput" || key == "rawOutput" {
                        value.clone()
                    } else {
                        without_vendor_fields(value)
                    };
                    (key.clone(), value)
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(without_vendor_fields).collect()),
        other => other.clone(),
    }
}

/// Text blocks of a tool's `content` (`{type:"content", content:{type:"text"}}`).
/// Diffs and terminals stay in the tool snapshot, not in its text output.
fn tool_text(content: &Value) -> String {
    content
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter(|entry| entry["type"] == "content" && entry["content"]["type"] == "text")
                .filter_map(|entry| entry["content"]["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// Steps of a plan list (`content`, `status`). A todo tool's `cancelled`
/// items are no longer part of its plan and are left out; any other status
/// or a missing text makes the whole list unusable.
fn plan_steps(entries: &Value, todos: bool) -> Option<Vec<ChannelPlanStep>> {
    let entries = entries.as_array()?;
    let mut steps = Vec::with_capacity(entries.len());
    for entry in entries {
        let text = entry["content"].as_str()?;
        let status = match entry["status"].as_str()? {
            "pending" => ChannelPlanStepStatus::Pending,
            "in_progress" => ChannelPlanStepStatus::InProgress,
            "completed" => ChannelPlanStepStatus::Completed,
            "cancelled" if todos => continue,
            _ => return None,
        };
        steps.push(ChannelPlanStep {
            text: text.to_owned(),
            status,
        });
    }
    Some(steps)
}

/// The standard model selector wins over a peer's stale legacy model state,
/// matching the selection/menu contract. An ambiguous selector stays unknown.
fn session_model(result: &Value) -> Option<String> {
    let configured = result["configOptions"].as_array().and_then(|options| {
        let mut models = options
            .iter()
            .filter(|option| option["category"] == "model" || option["id"] == "model");
        let model = models.next()?;
        Some(if models.next().is_none() {
            model["currentValue"].as_str()
        } else {
            None
        })
    });
    configured
        .unwrap_or_else(|| result["models"]["currentModelId"].as_str())
        .map(str::trim)
        .filter(|model| valid_identifier(model))
        .map(str::to_owned)
}

/// A turn's usage: the `session/prompt` result `usage` and the session's
/// running cost from the turn's last `usage_update`. OpenCode reports exclusive
/// token buckets (their sum is `totalTokens`): input excludes the cache
/// reads/writes, and output adds the separately reported thought tokens
/// (OpenCode omits a zero thought count). OpenCode fills `usage` from its
/// latest assistant message only. Other peers have no verified accounting
/// window here (Hermes can report session counters), so their token coverage
/// remains unknown. A present but invalid counter makes its value
/// unknown. The running cost stays `session_cost_usd`; the turn's own cost is
/// not reported.
fn turn_usage(usage: &Value, session_cost: Option<f64>, last_message: bool) -> Option<Value> {
    let count = |name: &str| usage[name].as_u64();
    let thought = match usage.get("thoughtTokens") {
        None | Some(Value::Null) => Some(0),
        Some(value) => value.as_u64(),
    };
    let mut report = Map::new();
    if let Some(input) = count("inputTokens") {
        report.insert("input".into(), json!(input));
        if last_message {
            report.insert("input_includes_cache".into(), json!(false));
        }
    }
    let output = if last_message {
        count("outputTokens")
            .zip(thought)
            .map(|(output, thought)| output.saturating_add(thought))
    } else {
        count("outputTokens")
    };
    if let Some(output) = output {
        report.insert("output".into(), json!(output));
    }
    if !report.is_empty() {
        for (native, name) in [
            ("cachedReadTokens", "cacheRead"),
            ("cachedWriteTokens", "cacheWrite"),
            ("totalTokens", "totalTokens"),
        ] {
            if let Some(value) = count(native) {
                report.insert(name.into(), json!(value));
            }
        }
    }
    if let Some(cost) = session_cost {
        report.insert("session_cost_usd".into(), json!(cost));
    }
    if report.is_empty() {
        return None;
    }
    report.insert("source".into(), json!("upstream"));
    if last_message {
        report.insert("scope".into(), json!("last_message"));
    }
    report.insert(
        "token_coverage".into(),
        json!(if last_message {
            "last_message"
        } else {
            "unknown"
        }),
    );
    Some(Value::Object(report))
}

fn parse_acp_available_commands(
    update: &Value,
    is_qwen: bool,
) -> (Vec<crate::NativeSlashCommand>, bool) {
    let mut raw = Vec::new();
    let mut saw_compact = false;
    let mut saw_compress = false;
    if let Some(items) = update["availableCommands"].as_array() {
        for item in items {
            let Some(name) = item["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let clean = name.trim_start_matches('/');
            if clean.eq_ignore_ascii_case("compact") {
                saw_compact = true;
            }
            if clean.eq_ignore_ascii_case("compress") {
                saw_compress = true;
            }
            let description = item["description"].as_str().unwrap_or("").to_owned();
            let argument_hint = item["input"]["hint"]
                .as_str()
                .or_else(|| item["argumentHint"].as_str())
                .map(str::to_owned);
            let kind = item["kind"]
                .as_str()
                .filter(|k| !k.is_empty())
                .unwrap_or("command")
                .to_owned();
            raw.push(crate::NativeSlashCommand {
                name: clean.to_owned(),
                description,
                argument_hint,
                kind,
            });
        }
    }
    let compress_alias = !saw_compact && (saw_compress || is_qwen);
    if compress_alias {
        raw.insert(
            0,
            crate::NativeSlashCommand {
                name: "compact".into(),
                description: "压缩当前会话上下文，保留核心工作记忆".into(),
                argument_hint: Some("[focus]".into()),
                kind: "command".into(),
            },
        );
    }
    (crate::sanitize_native_commands(raw), compress_alias)
}

fn agent_info(result: &Value, protocol_version: u64) -> AcpAgentInfo {
    let caps = &result["agentCapabilities"];
    let methods = auth::methods(result);
    let flag = |value: &Value| value.as_bool() == Some(true);
    let text = |value: &Value| {
        value
            .as_str()
            .filter(|text| valid_identifier(text))
            .map(str::to_owned)
    };
    AcpAgentInfo {
        protocol_version: protocol_version as u16,
        load_session: flag(&caps["loadSession"]),
        resume_session: caps["sessionCapabilities"]["resume"].is_object(),
        prompt_image: flag(&caps["promptCapabilities"]["image"]),
        prompt_audio: flag(&caps["promptCapabilities"]["audio"]),
        prompt_embedded_context: flag(&caps["promptCapabilities"]["embeddedContext"]),
        mcp_http: flag(&caps["mcpCapabilities"]["http"]),
        mcp_sse: flag(&caps["mcpCapabilities"]["sse"]),
        auth_methods: methods.iter().map(|method| method.id.clone()).collect(),
        auth_method_details: methods,
        supports_logout: caps["auth"]["logout"].is_object(),
        agent_name: text(&result["agentInfo"]["name"]),
        agent_version: text(&result["agentInfo"]["version"]),
    }
}

/// Only fixed, protocol-advertised methods are eligible for an automatic
/// handshake. OAuth/token values remain in the native agent's own store.
fn automatic_auth_method(
    agent: &str,
    methods: &[String],
    grok_api_key_available: bool,
    antigravity_api_key_available: bool,
    antigravity_auth: Option<AntigravityAuthMode>,
) -> Option<&'static str> {
    let advertised = |candidate: &str| methods.iter().any(|method| method == candidate);
    match agent {
        "antigravity"
            if antigravity_auth == Some(AntigravityAuthMode::GoogleAccount)
                && advertised("oauth-personal") =>
        {
            Some("oauth-personal")
        }
        "antigravity" if antigravity_auth == Some(AntigravityAuthMode::GoogleAccount) => None,
        "antigravity"
            if antigravity_auth == Some(AntigravityAuthMode::LocalApiKey)
                && antigravity_api_key_available
                && advertised("gemini-api-key") =>
        {
            Some("gemini-api-key")
        }
        "antigravity" if antigravity_auth == Some(AntigravityAuthMode::LocalApiKey) => None,
        "antigravity" if antigravity_api_key_available && advertised("gemini-api-key") => {
            Some("gemini-api-key")
        }
        "antigravity" if advertised("oauth-personal") => Some("oauth-personal"),
        "grok-build" if grok_api_key_available && advertised("xai.api_key") => Some("xai.api_key"),
        "grok-build" if advertised("cached_token") => Some("cached_token"),
        // Grok Build advertises `xai.api_key` when `~/.grok/config.toml` has
        // BYOK per-model `api_key` / `env_key` credentials without `XAI_API_KEY`.
        "grok-build" if advertised("xai.api_key") => Some("xai.api_key"),
        _ => None,
    }
}

fn grok_api_key_available(environment: &[(std::ffi::OsString, std::ffi::OsString)]) -> bool {
    environment
        .iter()
        .any(|(name, value)| name == std::ffi::OsStr::new("XAI_API_KEY") && !value.is_empty())
        || std::env::var_os("XAI_API_KEY").is_some_and(|value| !value.is_empty())
}

/// An error response's `message` with its JSON-RPC code, then the readable
/// lines of `data` (see `error_text`; other `data` fields are not copied).
fn acp_error_text(code: i64, error: &Value) -> Option<String> {
    let message = error["message"].as_str().map(str::trim).unwrap_or_default();
    let head = (!message.is_empty()).then(|| format!("{message} (JSON-RPC {code})"));
    let detail = error_text(&error["data"]);
    match (head, detail) {
        (Some(head), Some(detail)) => Some(format!("{head}\n{detail}")),
        (head, detail) => head.or(detail),
    }
}

#[cfg(test)]
#[path = "../tests/channel_acp.rs"]
mod tests;

#[cfg(test)]
mod available_commands_tests {
    use super::*;

    #[test]
    fn parse_acp_available_commands_extracts_hints_and_aliases_qwen_compress() {
        let (commands, compress_alias) = parse_acp_available_commands(
            &json!({
                "sessionUpdate": "available_commands_update",
                "availableCommands": [
                    {"name": "compress", "description": "Compress conversation history", "input": {"hint": "[focus]"}},
                    {"name": "clear", "description": "Reset"},
                    {"name": "init", "description": "Init project", "kind": "command"}
                ]
            }),
            true,
        );
        assert!(compress_alias);
        assert_eq!(commands.len(), 3);
        assert_eq!(commands[0].name, "compact");
        assert_eq!(commands[1].name, "compress");
        assert_eq!(commands[1].argument_hint.as_deref(), Some("[focus]"));
        assert_eq!(commands[2].name, "init");

        let (native_compact, compress_alias2) = parse_acp_available_commands(
            &json!({
                "sessionUpdate": "available_commands_update",
                "availableCommands": [
                    {"name": "compact", "description": "Compact context", "input": {"hint": "[instructions]"}}
                ]
            }),
            false,
        );
        assert!(!compress_alias2);
        assert_eq!(native_compact.len(), 1);
        assert_eq!(native_compact[0].name, "compact");
        assert_eq!(
            native_compact[0].argument_hint.as_deref(),
            Some("[instructions]")
        );
    }
}
