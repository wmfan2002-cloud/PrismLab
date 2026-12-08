//! Pi/Step JSONL RPC. `prompt` acknowledges receipt, `agent_settled` ends
//! the turn; pipe writes, agent_end and abort replies do neither. The shared
//! transport frames only LF bytes, leaving U+2028/U+2029 inside JSON strings.

use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
    time::{Duration, Instant},
};

use prismlab_runtime::process::WriteOutcome;
use serde_json::{Value, json};

use super::{
    SessionChannel,
    turn_error::{Draft, Rank, classify},
};
use crate::{
    ChannelError, ChannelEvent, ChannelLaunch, ChannelTurnOutcome, NativeModelReport,
    NativeProfileError, NativeSkillsFailure, NativeSkillsReport, PiRpcLaunch, TurnErrorCategory,
    check_pi_bridge_conflicts,
};

const MAX_RESULT_BYTES: usize = 8 * 1024 * 1024;
const MAX_EARLY_EVENTS: usize = 256;
const MAX_IDENTIFIER: usize = 256;
const COMMANDS_TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(test)]
#[path = "../tests/pi_skills.rs"]
mod skills_tests;

enum Request {
    State,
    SetModel,
    SetReasoning,
    Commands,
    Prompt(String),
    TurnCompact(String),
    Abort,
    Compact,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LiveRequestKind {
    Model,
    Reasoning,
    RefreshState,
}

impl Request {
    fn command(&self) -> &'static str {
        match self {
            Self::State => "get_state",
            Self::SetModel => "set_model",
            Self::SetReasoning => "set_thinking_level",
            Self::Commands => "get_commands",
            Self::Prompt(_) => "prompt",
            Self::TurnCompact(_) => "compact",
            Self::Abort => "abort",
            Self::Compact => "compact",
        }
    }
}

/// Retain the current message's text blocks separately so text_end and the
/// final message snapshot replace, rather than duplicate, streamed deltas.
#[derive(Default)]
struct FinalText {
    prefix: String,
    blocks: BTreeMap<u64, String>,
    overflow: bool,
}

impl FinalText {
    fn current(&self) -> String {
        self.blocks.values().cloned().collect()
    }

    fn next_message(&mut self) {
        if !self.overflow {
            self.prefix.push_str(&self.current());
        }
        self.blocks.clear();
    }

    fn update(&mut self, index: u64, text: &str, delta: bool) {
        if self.overflow {
            return;
        }
        let previous = self.blocks.get(&index).map_or(0, String::len);
        let size = self.prefix.len() + self.blocks.values().map(String::len).sum::<usize>()
            - if delta { 0 } else { previous };
        if size.saturating_add(text.len()) > MAX_RESULT_BYTES {
            self.overflow = true;
            self.prefix.clear();
            self.blocks.clear();
        } else if delta {
            self.blocks.entry(index).or_default().push_str(text);
        } else {
            self.blocks.insert(index, text.to_owned());
        }
    }

    fn snapshot(&mut self, text: &str) {
        self.blocks.clear();
        self.update(0, text, false);
    }

    fn result(&self) -> Option<String> {
        let text = format!("{}{}", self.prefix, self.current());
        (!self.overflow && !text.is_empty()).then_some(text)
    }
}

struct Turn {
    started: bool,
    message: Option<String>,
    /// Nonempty reasoning blocks of the current message and their native
    /// completion state. Text itself belongs only to the display projection.
    reasoning: BTreeMap<usize, bool>,
    text: FinalText,
    stop: Option<Stop>,
    /// Failure path and `errorMessage` of the latest assistant status. A later
    /// successful retry clears both, as it replaces the stop reason.
    stop_code: Option<&'static str>,
    error: Option<String>,
    usage: UsageSum,
    early_events: Vec<Value>,
    early_bytes: usize,
    ui_notification_dropped: bool,
    ui_cancelled: bool,
    is_slash_command: bool,
    is_compact_turn: bool,
}

#[derive(Clone, Copy)]
enum Stop {
    Completed,
    Failed,
    Interrupted,
}

struct Tool {
    turn: String,
    name: String,
    args: Value,
    open: bool,
}

struct PiCompaction {
    request_id: String,
    observed_compacted: bool,
    error: Option<String>,
}

#[derive(Clone)]
struct PiRetryExhaustion {
    attempt: Option<u32>,
    max_attempts: Option<u32>,
    final_error: Option<String>,
}

/// Native retry counts are turn-local. Successful retry cycles still consume
/// attempts in the shared three-retry budget if a later request in this turn
/// fails; a failed `auto_retry_end` additionally retains its final cause.
struct PiNativeRetries {
    total_attempts: Option<u32>,
    retry_active: bool,
    current_attempt: Option<u32>,
    current_max_attempts: Option<u32>,
    current_error: Option<String>,
    last_error: Option<String>,
    exhausted: Option<PiRetryExhaustion>,
}

impl Default for PiNativeRetries {
    fn default() -> Self {
        Self {
            total_attempts: Some(0),
            retry_active: false,
            current_attempt: None,
            current_max_attempts: None,
            current_error: None,
            last_error: None,
            exhausted: None,
        }
    }
}

impl PiNativeRetries {
    fn retry_started(&mut self, frame: &Value) {
        self.retry_active = true;
        self.current_attempt = positive_u32(&frame["attempt"]);
        self.current_max_attempts = positive_u32(&frame["maxAttempts"]);
        self.current_error = frame["errorMessage"].as_str().map(str::to_owned);
        self.last_error = self.current_error.clone();
        self.exhausted = None;
        if self.current_attempt.is_none() {
            self.total_attempts = None;
        }
    }

    fn retry_ended(&mut self, frame: &Value) {
        let attempt = positive_u32(&frame["attempt"]).or(self.current_attempt);
        let max_attempts = positive_u32(&frame["maxAttempts"]).or(self.current_max_attempts);
        if frame["success"] == true {
            // A recovered native retry is no longer the latest failure if a
            // later request in this turn fails for another reason.
            self.last_error = None;
        } else if frame["finalError"].as_str() != Some("Retry cancelled") {
            self.last_error = frame["finalError"]
                .as_str()
                .filter(|error| !error.trim().is_empty())
                .map(str::to_owned)
                .or_else(|| self.current_error.clone());
        }
        if let Some(attempt) = attempt {
            self.total_attempts = self
                .total_attempts
                .map(|total| total.saturating_add(attempt));
        } else {
            self.total_attempts = None;
        }
        self.exhausted = (frame["success"] == false
            && frame["finalError"].as_str() != Some("Retry cancelled"))
        .then(|| PiRetryExhaustion {
            attempt,
            max_attempts,
            final_error: frame["finalError"]
                .as_str()
                .filter(|error| !error.trim().is_empty())
                .map(str::to_owned)
                .or_else(|| self.current_error.clone()),
        });
        self.current_attempt = None;
        self.current_max_attempts = None;
        self.current_error = None;
        self.retry_active = false;
    }
}

pub(super) struct PiState {
    deadline: Option<Instant>,
    commands_deadline: Option<Instant>,
    commands_id: Option<String>,
    commands_write: Option<u64>,
    commands_finished: bool,
    requests: BTreeMap<String, Request>,
    turn: Option<Turn>,
    compacting: Option<PiCompaction>,
    session_record: Option<PathBuf>,
    messages: u64,
    tools: BTreeMap<String, Tool>,
    pub(super) questions: BTreeMap<String, super::pi_questions::PendingQuestion>,
    pub(super) question_stop_writes: BTreeMap<u64, String>,
    tree_terminated: bool,
    /// The handshake `get_state` model's `id` and `provider`, updated on live switch.
    model: Option<NativeModelReport>,
    requested_effort: Option<String>,
    reasoning_applied: bool,
    reasoning_options: Option<crate::NativeReasoningOptions>,
    /// Unpinned baseline reported at initial handshake (provider, modelId) & thinkingLevel.
    baseline_model: Option<(String, String)>,
    baseline_thinking: Option<String>,
    /// Current desired explicit effort, preserved across `set_model` resets.
    effective_effort: Option<String>,
    /// Post-handshake live requests tracked independently of initial handshake.
    live_requests: BTreeMap<String, LiveRequestKind>,
    /// Live updates queued during an active turn and dispatched when idle / before next prompt.
    pending_model_switch: Option<(String, String)>,
    pending_effort_switch: Option<String>,
    /// Only this pricing fact survives the handshake; no prices are retained.
    zero_model_rates: bool,
    /// The handshake model's configured `contextWindow`, when positive.
    context_window: Option<u64>,
    native_retries: PiNativeRetries,
}

impl PiState {
    pub(super) fn start(launch: &PiRpcLaunch) -> (Self, Value) {
        (
            Self {
                deadline: Some(Instant::now() + launch.handshake_timeout),
                commands_deadline: None,
                commands_id: None,
                commands_write: None,
                commands_finished: false,
                requests: BTreeMap::from([("pi-1".into(), Request::State)]),
                turn: None,
                compacting: None,
                session_record: None,
                messages: 0,
                tools: BTreeMap::new(),
                questions: BTreeMap::new(),
                question_stop_writes: BTreeMap::new(),
                tree_terminated: false,
                model: None,
                requested_effort: launch.requested_effort.clone(),
                reasoning_applied: false,
                reasoning_options: None,
                baseline_model: None,
                baseline_thinking: None,
                effective_effort: launch.requested_effort.clone(),
                live_requests: BTreeMap::new(),
                pending_model_switch: None,
                pending_effort_switch: None,
                zero_model_rates: false,
                context_window: None,
                native_retries: PiNativeRetries::default(),
            },
            json!({"id":"pi-1", "type":"get_state"}),
        )
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        [self.deadline, self.commands_deadline]
            .into_iter()
            .flatten()
            .min()
    }

    pub(super) fn session_record(&self) -> Option<&Path> {
        self.session_record.as_deref()
    }

    /// The model the handshake reported for this session, once ready; a
    /// resumed session reports the model it continues with.
    pub(super) fn native_model(&self) -> Option<NativeModelReport> {
        self.model.clone()
    }

    pub(super) fn reasoning_options(&self) -> Option<crate::NativeReasoningOptions> {
        self.reasoning_options.clone()
    }

    pub(super) fn clear_compaction(&mut self) {
        if let Some(compaction) = self.compacting.take() {
            self.requests.remove(&compaction.request_id);
        }
    }

    fn prepare_compact(&self, id: i64) -> Result<(String, Value), ChannelError> {
        // Pi's `AgentSession.compact()` aborts any running turn first, so we
        // only allow explicit compaction while the session is strictly idle.
        if self.turn.is_some() || self.compacting.is_some() {
            return Err(ChannelError::TurnActive);
        }
        let req_id = format!("pi-{id}");
        Ok((req_id.clone(), json!({"id": req_id, "type": "compact"})))
    }

    fn commit_compact(&mut self, id: String) {
        self.requests.insert(id.clone(), Request::Compact);
        self.compacting = Some(PiCompaction {
            request_id: id,
            observed_compacted: false,
            error: None,
        });
    }

    fn observe_idle_compaction_event(&mut self, frame: &Value) -> bool {
        if self.turn.is_some() {
            return false;
        }
        let Some(compaction) = &mut self.compacting else {
            return false;
        };
        match frame["type"].as_str() {
            Some("compaction_start" | "auto_compaction_start") => true,
            Some("compaction_end" | "auto_compaction_end") => {
                if pi_compaction_completed(frame) {
                    compaction.observed_compacted = true;
                } else if compaction.error.is_none() {
                    compaction.error = frame["errorMessage"].as_str().map(str::to_owned);
                }
                true
            }
            _ => false,
        }
    }

    fn finish_compact_response(&mut self, frame: &Value) -> Result<(), String> {
        let compaction = self.compacting.take();
        if frame["success"] == true
            && (frame["data"].is_object()
                || compaction
                    .as_ref()
                    .is_some_and(|state| state.observed_compacted))
        {
            Ok(())
        } else {
            Err(frame["error"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| compaction.and_then(|state| state.error))
                .unwrap_or_else(|| "Pi 上下文压缩失败".into()))
        }
    }

    pub(super) fn turn_ended(&mut self, key: &str) {
        self.turn = None;
        for tool in self.tools.values_mut().filter(|tool| tool.turn == key) {
            tool.open = false;
            tool.args = Value::Null;
        }
    }

    pub(super) fn question_tool(&self, key: &str) -> Option<String> {
        let mut tools = self
            .tools
            .iter()
            .filter(|(_, tool)| tool.turn == key && tool.open && tool.name == "ask_user_question");
        let (id, _) = tools.next()?;
        tools.next().is_none().then(|| id.clone())
    }

    pub(super) fn has_question_tool(&self, key: &str) -> bool {
        self.tools
            .values()
            .any(|tool| tool.turn == key && tool.open && tool.name == "ask_user_question")
    }
}

pub(super) fn validate(plan: &ChannelLaunch, launch: &PiRpcLaunch) -> Result<(), ChannelError> {
    let valid = uuid(launch.native_session.as_str())
        && !launch.handshake_timeout.is_zero()
        && launch.handshake_timeout <= Duration::from_secs(24 * 60 * 60)
        && plan.codex_thread_options.is_empty()
        && launch
            .model
            .as_ref()
            .is_none_or(|model| valid_text(model, 512))
        && prismlab_runtime::reasoning::valid_reasoning_effort(
            "pi",
            launch.requested_effort.as_deref(),
        )
        && regular_file(&launch.extension_file)
        && launch.extension_file.canonicalize().is_ok_and(|file| {
            plan.private_state
                .canonicalize()
                .is_ok_and(|root| file.starts_with(root))
        })
        && match (&plan.resume_native, &launch.resume_record) {
            (None, None) => true,
            (Some(id), Some(record)) => id == &launch.native_session && regular_file(record),
            _ => false,
        };
    if !valid || !valid_arguments(plan, launch) {
        return Err(ChannelError::InvalidLaunch);
    }
    Ok(())
}

/// Configuration contents are only read after the channel launch policy grants
/// this new capability. Existing drivers keep their original validation order.
pub(super) fn check_configuration(launch: &PiRpcLaunch) -> Result<(), ChannelError> {
    check_pi_bridge_conflicts(&launch.mcp_config_paths).map_err(|error| match error {
        NativeProfileError::BridgeNameConflict => ChannelError::BridgeNameConflict,
        _ => ChannelError::InvalidLaunch,
    })
}

fn uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| {
            if [8, 13, 18, 23].contains(&index) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
            }
        })
}

fn regular_file(path: &Path) -> bool {
    path.is_absolute()
        && !path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
        && std::fs::symlink_metadata(path).is_ok_and(|file| {
            #[cfg(windows)]
            let linked = {
                use std::os::windows::fs::MetadataExt;
                file.file_attributes() & 0x400 != 0
            };
            #[cfg(not(windows))]
            let linked = file.file_type().is_symlink();
            file.is_file() && !linked
        })
}

fn canonical_paths_match(
    actual: std::io::Result<PathBuf>,
    expected: std::io::Result<PathBuf>,
) -> bool {
    matches!((actual, expected), (Ok(actual), Ok(expected)) if actual == expected)
}

fn valid_text(value: &str, limit: usize) -> bool {
    !value.is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
}

/// Pi's getSupportedThinkingLevels: non-reasoning models expose off only;
/// explicit null removes a level, xhigh/max require a native mapping.
fn pi_reasoning_options(data: &Value) -> Option<crate::NativeReasoningOptions> {
    let options = crate::agent_config::native_models::pi_reasoning_choices(&data["model"])?;
    Some(crate::NativeReasoningOptions {
        model: super::native_identifier(&data["model"]["id"]),
        current: super::native_identifier(&data["thinkingLevel"]),
        selectable: data["model"]["reasoning"] == true && !options.is_empty(),
        options,
    })
}

/// Compare trusted argv to the explicit intent. Never construct a shell or
/// silently accept a recent/partial session selector or a second override.
fn valid_arguments(plan: &ChannelLaunch, launch: &PiRpcLaunch) -> bool {
    let Some(args) = plan
        .arguments
        .iter()
        .map(|arg| arg.to_str())
        .collect::<Option<Vec<_>>>()
    else {
        return false;
    };
    let values = |names: &[&str]| -> Vec<Option<&str>> {
        args.iter()
            .enumerate()
            .filter_map(|(index, arg)| {
                names.iter().find_map(|name| {
                    if arg == name {
                        Some(args.get(index + 1).copied())
                    } else {
                        // The native Pi parser documents separated argv and
                        // does not implement --option=value spellings.
                        arg.strip_prefix(name)
                            .and_then(|tail| tail.strip_prefix('='))
                            .map(|_| None)
                    }
                })
            })
            .collect()
    };
    let forbidden = [
        "--continue",
        "-c",
        "--resume",
        "-r",
        "--session",
        "--fork",
        "--no-session",
        "--print",
        "-p",
        "-m",
    ];
    let unsafe_selector = args.iter().any(|arg| {
        forbidden.iter().any(|flag| {
            arg == flag
                || arg
                    .strip_prefix(flag)
                    .is_some_and(|tail| tail.starts_with('='))
        })
    });
    let model = values(&["--model"]);
    !unsafe_selector
        && values(&["--mode"]) == [Some("rpc")]
        && values(&["--session-id"]) == [Some(launch.native_session.as_str())]
        && values(&["-e", "--extension"]) == [launch.extension_file.to_str()]
        && match &launch.model {
            Some(expected) => model == [Some(expected.as_str())],
            None => model.is_empty(),
        }
        && (!launch.summary_only
            || ["--no-tools", "--no-mcp"]
                .iter()
                .all(|flag| args.iter().filter(|arg| *arg == flag).count() == 1))
}

impl SessionChannel {
    pub(super) fn pi_apply_runtime_settings(
        &mut self,
        update: &crate::RuntimeSettingsUpdate,
    ) -> Result<crate::LiveSettingsOutcome, ChannelError> {
        if !self.is_ready() {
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
        let active = self.active.is_some() || self.compacting;
        let desired_model = if update.model_changed {
            let target = match update.model.as_deref() {
                Some(raw) => match raw.split_once('/') {
                    Some((provider, model_id)) if !provider.is_empty() && !model_id.is_empty() => {
                        Some((provider.to_owned(), model_id.to_owned()))
                    }
                    Some(_) => None,
                    None => self
                        .driver
                        .pi()
                        .model
                        .as_ref()
                        .and_then(|reported| reported.provider.clone())
                        .map(|provider| (provider, raw.to_owned())),
                },
                None => self.driver.pi().baseline_model.clone().or_else(|| {
                    let (provider, model) =
                        update.fallback_default_model.as_deref()?.split_once('/')?;
                    (!provider.is_empty() && !model.is_empty())
                        .then(|| (provider.to_owned(), model.to_owned()))
                }),
            };
            match target {
                Some(pair) => {
                    outcome.model = Some(if active {
                        crate::LiveSettingStatus::NextTurn
                    } else {
                        crate::LiveSettingStatus::AppliedNow
                    });
                    Some(pair)
                }
                None => {
                    outcome.model = Some(crate::LiveSettingStatus::RequiresRestart);
                    None
                }
            }
        } else {
            None
        };
        if update.reasoning_effort_changed {
            self.driver.pi().effective_effort = update.reasoning_effort.clone();
        }
        let desired_effort = if update.reasoning_effort_changed {
            match update.reasoning_effort.as_deref() {
                Some(effort) => {
                    let invalid = desired_model.is_none()
                        && self
                            .driver
                            .pi()
                            .reasoning_options
                            .as_ref()
                            .is_some_and(|opts| {
                                !opts.options.iter().any(|choice| choice.value == effort)
                            });
                    if invalid {
                        outcome.reasoning_effort = Some(crate::LiveSettingStatus::RequiresRestart);
                        None
                    } else {
                        outcome.reasoning_effort = Some(if active {
                            crate::LiveSettingStatus::NextTurn
                        } else {
                            crate::LiveSettingStatus::AppliedNow
                        });
                        Some(effort.to_owned())
                    }
                }
                None => {
                    let current_pair =
                        self.driver.pi().model.as_ref().and_then(|reported| {
                            reported.provider.clone().zip(reported.model.clone())
                        });
                    let model_changed_live = desired_model.is_some()
                        && !matches!(
                            outcome.model,
                            Some(crate::LiveSettingStatus::RequiresRestart)
                        );
                    if model_changed_live {
                        // Pi `set_model` resets thinking level to the newly chosen model's default.
                        outcome.reasoning_effort = Some(if active {
                            crate::LiveSettingStatus::NextTurn
                        } else {
                            crate::LiveSettingStatus::AppliedNow
                        });
                        None
                    } else if self.driver.pi().baseline_thinking.is_some()
                        && self.driver.pi().baseline_model.is_some()
                        && current_pair == self.driver.pi().baseline_model
                    {
                        outcome.reasoning_effort = Some(if active {
                            crate::LiveSettingStatus::NextTurn
                        } else {
                            crate::LiveSettingStatus::AppliedNow
                        });
                        self.driver.pi().baseline_thinking.clone()
                    } else {
                        outcome.reasoning_effort = Some(crate::LiveSettingStatus::RequiresRestart);
                        None
                    }
                }
            }
        } else if desired_model.is_some() {
            // `set_model` resets thinking level to the new model's default; re-apply explicit effort.
            self.driver.pi().effective_effort.clone()
        } else {
            None
        };

        if active || !self.driver.pi().live_requests.is_empty() {
            let state = self.driver.pi();
            if desired_model.is_some() {
                state.pending_model_switch = desired_model;
            }
            if desired_effort.is_some() {
                state.pending_effort_switch = desired_effort;
            } else if update.reasoning_effort_changed && update.reasoning_effort.is_none() {
                state.pending_effort_switch = None;
            }
            return Ok(outcome);
        }

        if let Some((provider, model_id)) = desired_model {
            self.driver.pi().pending_model_switch = None;
            if self
                .pi_send_live_request(
                    Request::SetModel,
                    LiveRequestKind::Model,
                    json!({"type": "set_model", "provider": provider, "modelId": model_id}),
                )
                .is_err()
            {
                self.driver.pi().pending_effort_switch = None;
                outcome.model = Some(crate::LiveSettingStatus::RequiresRestart);
                if desired_effort.is_some() {
                    outcome.reasoning_effort = Some(crate::LiveSettingStatus::RequiresRestart);
                }
                outcome.reason = Some("pi_live_setting_write_failed".into());
            } else {
                self.driver.pi().pending_effort_switch = desired_effort;
            }
        } else if let Some(effort) = desired_effort {
            self.driver.pi().pending_effort_switch = None;
            if self
                .pi_send_live_request(
                    Request::SetReasoning,
                    LiveRequestKind::Reasoning,
                    json!({"type": "set_thinking_level", "level": effort}),
                )
                .is_err()
            {
                outcome.reasoning_effort = Some(crate::LiveSettingStatus::RequiresRestart);
                outcome.reason = Some("pi_live_setting_write_failed".into());
            }
        }
        Ok(outcome)
    }

    pub(super) fn pi_live_settings_pending(&self) -> bool {
        let state = match &self.driver {
            super::Driver::Pi(state) => state,
            _ => return false,
        };
        !state.live_requests.is_empty()
            || (self.is_ready()
                && self.active.is_none()
                && !self.compacting
                && (state.pending_model_switch.is_some() || state.pending_effort_switch.is_some()))
    }

    pub(super) fn pi_fail_pending_live_settings(&mut self) {
        let state = self.driver.pi();
        let mut categories = std::collections::BTreeSet::new();
        for (id, kind) in std::mem::take(&mut state.live_requests) {
            state.requests.remove(&id);
            match kind {
                LiveRequestKind::Model => {
                    categories.insert("model".to_owned());
                }
                LiveRequestKind::Reasoning => {
                    categories.insert("reasoning_effort".to_owned());
                }
                LiveRequestKind::RefreshState => {}
            }
        }
        if state.pending_model_switch.take().is_some() {
            categories.insert("model".to_owned());
        }
        if state.pending_effort_switch.take().is_some() {
            categories.insert("reasoning_effort".to_owned());
        }
        if !categories.is_empty() {
            self.diagnostic("pi_live_setting_timeout");
            self.output.push_back(ChannelEvent::LiveSettingRejected {
                categories: categories.into_iter().collect(),
                reason: Some("live_setting_ack_timeout".into()),
            });
        }
    }

    pub(super) fn pi_flush_pending_settings(&mut self) {
        if !self.is_ready()
            || self.active.is_some()
            || self.compacting
            || !self.driver.pi().live_requests.is_empty()
        {
            return;
        }
        if let Some((provider, model_id)) = self.driver.pi().pending_model_switch.take() {
            if self
                .pi_send_live_request(
                    Request::SetModel,
                    LiveRequestKind::Model,
                    json!({"type": "set_model", "provider": provider, "modelId": model_id}),
                )
                .is_err()
            {
                self.driver.pi().pending_effort_switch = None;
                self.diagnostic("pi_live_setting_write_failed");
            }
            return;
        }
        if let Some(effort) = self.driver.pi().pending_effort_switch.take()
            && self
                .pi_send_live_request(
                    Request::SetReasoning,
                    LiveRequestKind::Reasoning,
                    json!({"type": "set_thinking_level", "level": effort}),
                )
                .is_err()
        {
            self.diagnostic("pi_live_setting_write_failed");
        }
    }

    fn pi_send_live_request(
        &mut self,
        request: Request,
        kind: LiveRequestKind,
        mut frame: Value,
    ) -> Result<(), ChannelError> {
        let id_num = self.request_id()?;
        let id = format!("pi-{id_num}");
        frame["id"] = json!(id);
        self.process.send_json(&frame)?;
        let state = self.driver.pi();
        state.requests.insert(id.clone(), request);
        state.live_requests.insert(id, kind);
        Ok(())
    }

    pub(super) fn pi_send_turn(
        &mut self,
        id: i64,
        key: &str,
        text: &str,
    ) -> Result<u64, ChannelError> {
        if self.driver.pi().live_requests.is_empty()
            && let Some((provider, model_id)) = self.driver.pi().pending_model_switch.take()
        {
            self.pi_send_live_request(
                Request::SetModel,
                LiveRequestKind::Model,
                json!({"type": "set_model", "provider": provider, "modelId": model_id}),
            )?;
        }
        if self.driver.pi().live_requests.is_empty()
            && let Some(effort) = self.driver.pi().pending_effort_switch.take()
        {
            self.pi_send_live_request(
                Request::SetReasoning,
                LiveRequestKind::Reasoning,
                json!({"type": "set_thinking_level", "level": effort}),
            )?;
        }
        let id = format!("pi-{id}");
        if let Some((cmd, rest)) = crate::parse_native_slash_command(text)
            && cmd.eq_ignore_ascii_case("compact")
        {
            let mut frame = json!({"id": id, "type": "compact"});
            if !rest.is_empty() {
                frame["customInstructions"] = json!(rest);
            }
            let write = self.process.send_json(&frame)?.get();
            let state = self.driver.pi();
            state.requests.insert(id, Request::TurnCompact(key.into()));
            state.turn = Some(Turn {
                started: true,
                message: None,
                reasoning: BTreeMap::new(),
                text: FinalText::default(),
                stop: None,
                stop_code: None,
                error: None,
                usage: UsageSum::default(),
                early_events: Vec::new(),
                early_bytes: 0,
                ui_notification_dropped: false,
                ui_cancelled: false,
                is_slash_command: true,
                is_compact_turn: true,
            });
            state.native_retries = PiNativeRetries::default();
            return Ok(write);
        }
        let is_slash_command = crate::is_native_slash_command(text);
        let write = self
            .process
            .send_json(&json!({"id":id,"type":"prompt","message":text}))?
            .get();
        let state = self.driver.pi();
        state.requests.insert(id, Request::Prompt(key.into()));
        state.turn = Some(Turn {
            started: false,
            message: None,
            reasoning: BTreeMap::new(),
            text: FinalText::default(),
            stop: None,
            stop_code: None,
            error: None,
            usage: UsageSum::default(),
            early_events: Vec::new(),
            early_bytes: 0,
            ui_notification_dropped: false,
            ui_cancelled: false,
            is_slash_command,
            is_compact_turn: false,
        });
        state.native_retries = PiNativeRetries::default();
        Ok(write)
    }

    pub(super) fn pi_interrupt(&mut self, id: i64) -> Result<u64, ChannelError> {
        let id = format!("pi-{id}");
        let write = self
            .process
            .send_json(&json!({"id":id,"type":"abort"}))?
            .get();
        self.driver.pi().requests.insert(id, Request::Abort);
        Ok(write)
    }

    pub(super) fn pi_compact(&mut self, id: i64) -> Result<u64, ChannelError> {
        let (req_id, frame) = self.driver.pi().prepare_compact(id)?;
        let write = self.process.send_json(&frame)?.get();
        self.driver.pi().commit_compact(req_id);
        Ok(write)
    }

    pub(super) fn pi_tick(&mut self) {
        if self
            .driver
            .pi()
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.pi_fail("pi_handshake_timeout");
        }
        if self
            .driver
            .pi()
            .commands_deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            self.pi_skills_failed(NativeSkillsFailure::Timeout);
        }
    }

    pub(super) fn pi_leader_exited(&mut self) {
        if self.driver.pi().commands_deadline.is_some() {
            self.pi_skills_failed(NativeSkillsFailure::ProcessExited);
        }
        let state = self.driver.pi();
        if !state.tree_terminated {
            state.tree_terminated = true;
            if self.process.terminate().is_err() {
                self.diagnostic("pi_process_tree_termination_failed");
            }
        }
    }

    fn pi_fail(&mut self, code: &'static str) {
        self.driver.pi().deadline = None;
        self.fault(code);
    }

    pub(super) fn pi_frame(&mut self, frame: Value) {
        let Some(kind) = frame["type"].as_str() else {
            return self.fault("pi_protocol_error");
        };
        if kind == "response" {
            return self.pi_response(&frame);
        }
        if kind == "thinking_level_changed" {
            if let Some(level) = super::native_identifier(&frame["level"]).filter(|level| {
                prismlab_runtime::reasoning::valid_reasoning_effort("pi", Some(level))
            }) {
                let state = self.driver.pi();
                if let Some(model) = &mut state.model {
                    model.reasoning_effort = Some(level.clone());
                }
                if let Some(options) = &mut state.reasoning_options {
                    options.current = Some(level);
                }
            }
            return;
        }
        if self.driver.pi().observe_idle_compaction_event(&frame) {
            return;
        }
        if self.driver.pi().turn.is_none() && pi_compaction_completed(&frame) {
            if self.native_announced && !self.poisoned {
                self.pi_compacted(None);
            } else {
                self.diagnostic("pi_event_without_turn");
            }
            return;
        }
        if kind == "extension_ui_request"
            && (super::pi_questions::notification(&frame) || self.driver.pi().turn.is_none())
        {
            return self.pi_reject_ui(&frame);
        }
        let state = self.driver.pi();
        let Some(turn) = &mut state.turn else {
            return self.diagnostic("pi_event_without_turn");
        };
        if !turn.started {
            turn.early_bytes = turn.early_bytes.saturating_add(frame.to_string().len());
            if turn.early_events.len() >= MAX_EARLY_EVENTS || turn.early_bytes > MAX_RESULT_BYTES {
                return self.fault("pi_pre_prompt_budget_exceeded");
            }
            turn.early_events.push(frame);
            return;
        }
        self.pi_event(&frame);
    }

    fn pi_response(&mut self, frame: &Value) {
        let Some(id) = frame["id"].as_str() else {
            if frame["command"] == "get_commands" {
                return self.diagnostic("pi_skills_unassociated");
            }
            return self.fault("pi_unexpected_response");
        };
        if self.driver.pi().commands_finished && self.driver.pi().commands_id.as_deref() == Some(id)
        {
            return;
        }
        if frame["command"] == "get_commands"
            && !matches!(self.driver.pi().requests.get(id), Some(Request::Commands))
        {
            return self.diagnostic("pi_skills_unassociated");
        }
        let Some(request) = self.driver.pi().requests.remove(id) else {
            if frame["command"] == "get_commands" {
                return self.diagnostic("pi_skills_unassociated");
            }
            return self.fault("pi_unexpected_response");
        };
        let live_kind = self.driver.pi().live_requests.remove(id);
        if matches!(request, Request::Commands) {
            let commands = parse_pi_native_commands(frame);
            if !commands.is_empty() {
                self.output
                    .push_back(ChannelEvent::NativeCommandsUpdated { commands });
            }
            return self.pi_skills_finished(crate::channel_skills::pi_skills_report(frame));
        }
        if frame["command"].as_str() != Some(request.command()) || !frame["success"].is_boolean() {
            return self.pi_fail("pi_protocol_error");
        }
        if let Some(kind) = live_kind {
            match (request, kind) {
                (Request::SetModel, LiveRequestKind::Model) => {
                    if frame["success"] != true {
                        self.driver.pi().pending_effort_switch = None;
                        self.diagnostic("pi_live_setting_rejected");
                        self.output.push_back(ChannelEvent::LiveSettingRejected {
                            categories: vec!["model".into()],
                            reason: frame["error"].as_str().map(str::to_owned),
                        });
                        return;
                    }
                    if let Some(effort) = self.driver.pi().pending_effort_switch.take() {
                        if self
                            .pi_send_live_request(
                                Request::SetReasoning,
                                LiveRequestKind::Reasoning,
                                json!({"type": "set_thinking_level", "level": effort}),
                            )
                            .is_err()
                        {
                            self.diagnostic("pi_live_setting_write_failed");
                        }
                    } else if self
                        .pi_send_live_request(
                            Request::State,
                            LiveRequestKind::RefreshState,
                            json!({"type": "get_state"}),
                        )
                        .is_err()
                    {
                        self.diagnostic("pi_live_setting_write_failed");
                    }
                }
                (Request::SetReasoning, LiveRequestKind::Reasoning) => {
                    if frame["success"] != true {
                        self.diagnostic("pi_live_setting_rejected");
                        self.output.push_back(ChannelEvent::LiveSettingRejected {
                            categories: vec!["reasoning_effort".into()],
                            reason: frame["error"].as_str().map(str::to_owned),
                        });
                    }
                    if self
                        .pi_send_live_request(
                            Request::State,
                            LiveRequestKind::RefreshState,
                            json!({"type": "get_state"}),
                        )
                        .is_err()
                    {
                        self.diagnostic("pi_live_setting_write_failed");
                    }
                }
                (Request::State, LiveRequestKind::RefreshState) => {
                    if frame["success"] == true {
                        self.pi_refresh_state(&frame["data"]);
                    }
                    self.pi_flush_pending_settings();
                }
                _ => {}
            }
            if self.driver.pi().live_requests.is_empty() {
                self.pi_flush_pending_settings();
            }
            return;
        }
        match request {
            Request::State => {
                if self.driver.pi().deadline.is_none() {
                    return;
                }
                if frame["success"] == true {
                    self.pi_ready(&frame["data"]);
                } else {
                    self.pi_fail("pi_handshake_failed");
                }
            }
            Request::Prompt(key) => self.pi_prompt_response(&key, frame),
            Request::TurnCompact(key) => {
                if self.active_turn_key() != Some(key.as_str()) {
                    return self.fault("pi_unexpected_response");
                }
                self.pi_accept(&key, true);
                if frame["success"] == true {
                    self.pi_compacted(Some(&key));
                    let note = "上下文已压缩。";
                    self.assistant_text(&key, &format!("compact-{key}"), note, false);
                    self.output.push_back(ChannelEvent::FinalResult {
                        turn_key: key.clone(),
                        outcome: ChannelTurnOutcome::Completed,
                        result: Some(note.to_owned()),
                    });
                    self.end_turn(key, ChannelTurnOutcome::Completed, None);
                } else {
                    self.note_failure(
                        &key,
                        Draft::new("pi_compaction_failed", Rank::Terminal)
                            .message(frame["error"].as_str().map(str::to_owned)),
                    );
                    self.end_turn(key, ChannelTurnOutcome::Failed, None);
                }
                self.pi_flush_pending_settings();
            }
            Request::SetReasoning => {
                if frame["success"] != true {
                    return self.pi_fail("pi_reasoning_selection_rejected");
                }
                self.pi_reasoning_request(Request::State, json!({"type":"get_state"}));
            }
            Request::SetModel => {}
            Request::Abort if frame["success"] == false => self.diagnostic("pi_abort_rejected"),
            Request::Abort => {}
            Request::Compact => {
                match self.driver.pi().finish_compact_response(frame) {
                    Ok(()) => {
                        self.compacting = false;
                        self.compaction_write = None;
                        self.pi_compacted(None);
                    }
                    Err(reason) => self.fail_compaction(reason),
                }
                self.pi_flush_pending_settings();
            }
            Request::Commands => unreachable!(),
        }
    }

    fn pi_ready(&mut self, data: &Value) {
        if self.poisoned {
            self.driver.pi().deadline = None;
            return;
        }
        let crate::ChannelRuntime::PiRpc(launch) = &self.plan.runtime else {
            unreachable!()
        };
        let native = launch.native_session.clone();
        if data["sessionId"].as_str() != Some(native.as_str()) {
            return self.pi_fail("pi_session_mismatch");
        }
        if data["isStreaming"] != false
            || data["isCompacting"] != false
            || data["pendingMessageCount"].as_u64() != Some(0)
        {
            return self.pi_fail("pi_state_not_idle");
        }
        let record = data["sessionFile"].as_str().map(PathBuf::from);
        if let Some(expected) = &launch.resume_record {
            let matches = record.as_ref().is_some_and(|actual| {
                regular_file(actual)
                    && canonical_paths_match(actual.canonicalize(), expected.canonicalize())
            });
            if !matches {
                return self.pi_fail("pi_resume_record_mismatch");
            }
        }
        let current = super::native_identifier(&data["thinkingLevel"]);
        let options = pi_reasoning_options(data);
        let state = self.driver.pi();
        state.reasoning_options = options;
        if let Some(requested) = state.requested_effort.clone()
            && current.as_deref() != Some(&requested)
        {
            if state.reasoning_applied {
                return self.pi_fail("pi_reasoning_selection_unconfirmed");
            }
            if state.reasoning_options.as_ref().is_some_and(|options| {
                !options
                    .options
                    .iter()
                    .any(|choice| choice.value == requested)
            }) {
                return self.pi_fail("pi_reasoning_unavailable");
            }
            state.reasoning_applied = true;
            return self.pi_reasoning_request(
                Request::SetReasoning,
                json!({"type":"set_thinking_level", "level":requested}),
            );
        }
        let model_id = super::native_identifier(&data["model"]["id"]);
        let provider = super::native_identifier(&data["model"]["provider"]);
        let baseline_model = launch
            .model
            .is_none()
            .then(|| provider.clone().zip(model_id.clone()))
            .flatten();
        let baseline_thinking = self
            .driver
            .pi()
            .requested_effort
            .is_none()
            .then(|| current.clone())
            .flatten();
        let state = self.driver.pi();
        state.deadline = None;
        state.baseline_model = baseline_model;
        state.baseline_thinking = baseline_thinking;
        // Only bounded identifiers, a boolean pricing fact and the context
        // window survive; model endpoints and individual prices are not
        // retained.
        state.model = Some(NativeModelReport {
            reasoning_effort: current,
            model: model_id,
            provider,
        });
        state.zero_model_rates = zero_model_rates(&data["model"]);
        state.context_window =
            super::safe_count(&data["model"]["contextWindow"]).filter(|window| *window > 0);
        state.session_record = record.filter(|path| {
            path.is_absolute()
                && !path
                    .components()
                    .any(|part| matches!(part, Component::ParentDir))
        });
        self.ready = true;
        self.native = Some(native.clone());
        self.native_announced = true;
        self.output.push_back(ChannelEvent::InputReady);
        self.output.push_back(ChannelEvent::Ready {
            native_session: native,
            resumed: self.plan.resume_native.is_some(),
        });
        self.pi_request_skills();
    }

    fn pi_refresh_state(&mut self, data: &Value) {
        if self.poisoned {
            return;
        }
        let current = super::native_identifier(&data["thinkingLevel"]);
        let options = pi_reasoning_options(data);
        let report = NativeModelReport {
            reasoning_effort: current,
            model: super::native_identifier(&data["model"]["id"]),
            provider: super::native_identifier(&data["model"]["provider"]),
        };
        let state = self.driver.pi();
        state.reasoning_options = options;
        state.model = Some(report.clone());
        state.zero_model_rates = zero_model_rates(&data["model"]);
        state.context_window =
            super::safe_count(&data["model"]["contextWindow"]).filter(|window| *window > 0);
        self.output.push_back(ChannelEvent::InputReady);
        self.output
            .push_back(ChannelEvent::RuntimeModelUpdated(report));
    }

    fn pi_reasoning_request(&mut self, request: Request, mut frame: Value) {
        let Ok(id) = self.request_id() else {
            return self.pi_fail("native_request_id_exhausted");
        };
        let id = format!("pi-{id}");
        frame["id"] = json!(id);
        self.driver.pi().requests.insert(id, request);
        self.write_control(frame);
    }

    fn pi_request_skills(&mut self) {
        let Ok(id) = self.request_id() else {
            return self.pi_skills_failed(NativeSkillsFailure::TransportUnavailable);
        };
        let id = format!("pi-{id}");
        self.driver.pi().commands_id = Some(id.clone());
        match self
            .process
            .send_json(&json!({"id":id,"type":"get_commands"}))
        {
            Ok(write) => {
                let state = self.driver.pi();
                state.requests.insert(id, Request::Commands);
                state.commands_write = Some(write.get());
                state.commands_deadline = Some(Instant::now() + COMMANDS_TIMEOUT);
            }
            Err(_) => self.pi_skills_failed(NativeSkillsFailure::TransportUnavailable),
        }
    }

    /// Observation receipts never become input/control failures. The request
    /// has no execution side effect; a missing result is a failed inventory.
    pub(super) fn pi_skills_write_completed(&mut self, id: u64, outcome: &WriteOutcome) -> bool {
        if self.driver.pi().commands_write != Some(id) {
            return false;
        }
        self.driver.pi().commands_write = None;
        if !matches!(outcome, WriteOutcome::Written { .. }) {
            self.pi_skills_failed(NativeSkillsFailure::TransportUnavailable);
        }
        true
    }

    fn pi_skills_failed(&mut self, reason: NativeSkillsFailure) {
        self.pi_skills_finished(NativeSkillsReport::Failed { reason });
    }

    fn pi_skills_finished(&mut self, report: NativeSkillsReport) {
        let Some(native_session) = self.native.clone() else {
            return;
        };
        let state = self.driver.pi();
        if state.commands_finished {
            return;
        }
        state.commands_finished = true;
        state.commands_deadline = None;
        if let Some(id) = &state.commands_id {
            state.requests.remove(id);
        }
        self.output.push_back(ChannelEvent::PiSkillsReported {
            native_session,
            report,
        });
    }

    fn pi_accept(&mut self, key: &str, started: bool) {
        if let Some(turn) = &mut self.active
            && turn.key == key
            && !turn.accepted
        {
            turn.accepted = true;
            self.output.push_back(ChannelEvent::InputAccepted {
                turn_key: key.into(),
                native_turn: None,
            });
        }
        if started {
            self.mark_started(key);
        }
    }

    fn pi_prompt_response(&mut self, key: &str, frame: &Value) {
        if self.active_turn_key() != Some(key) {
            return self.fault("pi_unexpected_response");
        }
        let starts_run = frame["success"] == true && frame["data"]["disposition"] == "started";
        if !starts_run
            && self
                .driver
                .pi()
                .turn
                .as_ref()
                .is_some_and(|turn| !turn.early_events.is_empty())
        {
            // Retain the observation, not content from extension work that
            // cannot be associated with this Lab prompt.
            self.diagnostic("pi_pre_prompt_events_unassociated");
        }
        if frame["success"] == false {
            self.diagnostic("pi_prompt_rejected");
            self.note_failure(
                key,
                Draft::new("pi_prompt_rejected", Rank::Terminal)
                    .message(frame["error"].as_str().map(str::to_owned)),
            );
            return self.end_turn(key.into(), ChannelTurnOutcome::Failed, None);
        }
        match frame["data"].get("disposition").and_then(Value::as_str) {
            Some("handled") => {
                let is_slash = self
                    .driver
                    .pi()
                    .turn
                    .as_ref()
                    .is_some_and(|turn| turn.is_slash_command);
                if is_slash {
                    self.pi_accept(key, true);
                    self.end_turn(key.into(), ChannelTurnOutcome::Completed, None);
                    self.pi_flush_pending_settings();
                    return;
                }
                self.note_failure(
                    key,
                    Draft::new("pi_prompt_handled_without_run", Rank::Terminal),
                );
                self.pi_accept(key, false);
                // An extension may have started independent work while
                // handling this command. Do not accept another Lab prompt on
                // an unverified idle state, nor adopt that work as this turn.
                self.fault("pi_prompt_handled_without_run");
                self.pi_cancel();
                self.end_turn(key.into(), ChannelTurnOutcome::Failed, None);
            }
            Some("queued") => {
                self.note_failure(
                    key,
                    Draft::new("pi_prompt_queued_unexpected", Rank::Terminal),
                );
                self.fault("pi_prompt_queued_unexpected");
                self.pi_cancel();
                self.end_turn(key.into(), ChannelTurnOutcome::Failed, None);
            }
            Some("started") => {
                self.pi_accept(key, true);
                let Some(turn) = &mut self.driver.pi().turn else {
                    return;
                };
                turn.started = true;
                let events = std::mem::take(&mut turn.early_events);
                for event in events {
                    self.pi_event(&event);
                }
            }
            _ => self.fault("pi_protocol_error"),
        }
    }

    pub(super) fn pi_reject_ui(&mut self, frame: &Value) {
        if matches!(
            frame["method"].as_str(),
            Some("notify" | "setStatus" | "setWidget" | "setTitle" | "set_editor_text")
        ) {
            // Notifications carry IDs too, but never expect a response. Drop
            // their payloads and report at most once per active Lab turn.
            if let Some(turn) = &mut self.driver.pi().turn
                && !turn.ui_notification_dropped
            {
                turn.ui_notification_dropped = true;
                self.diagnostic("pi_extension_ui_notification_dropped");
            }
            return;
        }
        self.diagnostic("pi_extension_ui_rejected");
        if let Some(id) = frame["id"]
            .as_str()
            .filter(|id| valid_text(id, MAX_IDENTIFIER))
        {
            // Unknown dialog kinds (including a future Step approval UI) are
            // cancelled too; never leave them waiting or infer an approval.
            self.write_control(json!({"type":"extension_ui_response","id":id,"cancelled":true}));
        } else {
            self.fault("pi_protocol_error");
        }
        let Some(turn) = &mut self.driver.pi().turn else {
            return;
        };
        if !turn.ui_cancelled {
            turn.ui_cancelled = true;
            self.pi_cancel();
        }
    }

    fn pi_cancel(&mut self) {
        let Ok(id) = self.request_id() else {
            return self.fault("native_request_id_exhausted");
        };
        match self.pi_interrupt(id) {
            Ok(write) => {
                self.writes
                    .insert(write, self.active_turn_key().map(str::to_owned));
            }
            Err(_) => self.fault("native_control_write_failed"),
        }
    }

    fn pi_event(&mut self, frame: &Value) {
        let Some(key) = self.active_turn_key().map(str::to_owned) else {
            return self.diagnostic("pi_event_without_turn");
        };
        match frame["type"].as_str() {
            Some("extension_ui_request") => self.pi_question_request(&key, frame),
            Some("message_start") => {
                if frame["message"]["role"] == "assistant" {
                    self.pi_message_id(true);
                }
            }
            Some("message_update") => self.pi_message_update(&key, &frame["assistantMessageEvent"]),
            Some("message_end") => self.pi_message_end(&key, &frame["message"]),
            Some("tool_execution_start" | "tool_execution_update" | "tool_execution_end") => {
                self.pi_tool(&key, frame)
            }
            Some("agent_end") => {
                if let Some(message) = frame["messages"].as_array().and_then(|messages| {
                    messages
                        .iter()
                        .rev()
                        .find(|message| message["role"] == "assistant")
                }) {
                    self.pi_message_status(message);
                }
            }
            Some("agent_settled") => self.pi_settled(&key, frame),
            Some("extension_error") => {
                // Evidence only; the native run decides whether it failed.
                self.note_failure(
                    &key,
                    Draft::new("pi_extension_error", Rank::Notified)
                        .message(frame["error"].as_str().map(str::to_owned)),
                );
                self.diagnostic("pi_extension_error")
            }
            Some(
                "agent_start"
                | "turn_start"
                | "turn_end"
                | "auto_compaction_start"
                | "auto_compaction_end"
                | "compaction_start"
                | "compaction_end"
                | "auto_retry_start"
                | "auto_retry_end",
            ) => {
                if frame["type"] == "auto_retry_start" {
                    self.driver.pi().native_retries.retry_started(frame);
                    let message = frame["errorMessage"].as_str().map(str::to_owned);
                    self.note_failure(
                        &key,
                        Draft::new("pi_auto_retry", Rank::Retrying)
                            .hint(pi_error_hint(message.as_deref()))
                            .message(message),
                    );
                    self.failure.retry_details(
                        positive_u32(&frame["attempt"]),
                        positive_u32(&frame["maxAttempts"]),
                        frame["delayMs"]
                            .as_u64()
                            .filter(|value| *value <= 86_400_000),
                    );
                } else if frame["type"] == "auto_retry_end" {
                    self.failure.retry_finished();
                    self.driver.pi().native_retries.retry_ended(frame);
                    if let Some(exhaustion) = self.driver.pi().native_retries.exhausted.as_ref() {
                        let message = exhaustion.final_error.clone();
                        self.note_failure(
                            &key,
                            Draft::new("pi_auto_retry_exhausted", Rank::Notified)
                                .hint(pi_error_hint(message.as_deref()))
                                .message(message),
                        );
                    }
                }
                // Pi itself reports the context count as unknown after a
                // compaction until the next assistant response. A failed
                // compaction ends with no result and compacted nothing, so
                // the last reading still holds.
                let compact_turn = self
                    .driver
                    .pi()
                    .turn
                    .as_ref()
                    .is_some_and(|turn| turn.is_compact_turn);
                if !compact_turn && pi_compaction_completed(frame) {
                    self.pi_compacted(Some(&key));
                }
                self.output.push_back(ChannelEvent::Unassociated {
                    payload: json!({"type":frame["type"]}),
                });
            }
            _ => self.diagnostic("pi_unknown_event"),
        }
    }

    fn pi_message_id(&mut self, start: bool) -> String {
        let state = self.driver.pi();
        let turn = state.turn.as_mut().expect("active Pi turn");
        if start || turn.message.is_none() {
            turn.text.next_message();
            turn.reasoning.clear();
            state.messages += 1;
            turn.message = Some(format!("pi-message-{}", state.messages));
        }
        turn.message.clone().expect("Pi message assigned")
    }

    fn pi_message_update(&mut self, key: &str, event: &Value) {
        let kind = event["type"].as_str();
        match kind {
            // These lifecycle hints contain no independently authoritative
            // display text. Tool execution and message_end have their own
            // handlers; copying `partial` would duplicate their payloads.
            Some(
                "start" | "text_start" | "thinking_start" | "toolcall_start" | "toolcall_delta"
                | "toolcall_end" | "done",
            ) => return,
            Some("thinking_delta" | "thinking_end") => {
                return self.pi_reasoning_update(key, event);
            }
            Some("text_delta" | "text_end") => {}
            Some("error") => {
                self.note_failure(
                    key,
                    Draft::new("pi_assistant_error", Rank::Notified)
                        .message(event["error"]["errorMessage"].as_str().map(str::to_owned)),
                );
                return self.diagnostic("pi_assistant_error");
            }
            _ => return self.diagnostic("pi_assistant_event_unassociated"),
        }
        let delta = kind == Some("text_delta");
        let (Some(index), Some(text)) = (
            event["contentIndex"].as_u64().filter(|index| *index < 4096),
            event[if delta { "delta" } else { "content" }].as_str(),
        ) else {
            return self.fault("pi_message_malformed");
        };
        let id = self.pi_message_id(false);
        let turn = self.driver.pi().turn.as_mut().expect("active Pi turn");
        turn.text.update(index, text, delta);
        if !delta && turn.text.overflow {
            // The result retention bound must not replace already displayed
            // deltas with an empty/truncated reconstruction. A message_end
            // snapshot, when present, remains independently authoritative.
            return self.diagnostic("pi_text_snapshot_unavailable");
        }
        let text = if delta {
            text.to_owned()
        } else {
            turn.text.current()
        };
        self.assistant_text(key, &id, &text, delta);
    }

    fn pi_reasoning_update(&mut self, key: &str, event: &Value) {
        let delta = event["type"] == "thinking_delta";
        let (Some(index), Some(text)) = (
            event["contentIndex"].as_u64().filter(|index| *index < 4096),
            event[if delta { "delta" } else { "content" }].as_str(),
        ) else {
            return self.diagnostic("pi_reasoning_malformed");
        };
        if event["partial"]["content"][index as usize]["redacted"] == true {
            return;
        }
        self.pi_reasoning(key, index as usize, text, delta);
    }

    fn pi_reasoning(&mut self, key: &str, index: usize, text: &str, delta: bool) {
        let completed = !delta;
        if text.is_empty() {
            let turn = self.driver.pi().turn.as_mut().expect("active Pi turn");
            // An empty completion can finish a previously nonempty stream,
            // never create an empty activity or erase its existing text.
            if !completed || turn.message.is_none() || turn.reasoning.get(&index) != Some(&false) {
                return;
            }
        }
        let message = self.pi_message_id(false);
        let turn = self.driver.pi().turn.as_mut().expect("active Pi turn");
        if delta && turn.reasoning.get(&index) == Some(&true) {
            return;
        }
        turn.reasoning.insert(index, completed);
        self.output.push_back(ChannelEvent::Reasoning {
            turn_key: key.to_owned(),
            item_id: format!("{message}:thinking-{index}"),
            text: text.to_owned(),
            delta: delta || text.is_empty(),
            completed,
        });
    }

    fn pi_message_status(&mut self, message: &Value) {
        let (stop, code) = match message["stopReason"].as_str() {
            Some("stop" | "toolUse") => (Some(Stop::Completed), None),
            Some("aborted") => (Some(Stop::Interrupted), None),
            Some("error") => (Some(Stop::Failed), Some("pi_stop_error")),
            Some("length") => (Some(Stop::Failed), Some("pi_stop_length")),
            Some(_) => (Some(Stop::Failed), Some("pi_stop_incomplete")),
            None => (None, None),
        };
        let turn = self.driver.pi().turn.as_mut().expect("active Pi turn");
        // Later successful retry snapshots replace an earlier error, not vice
        // versa. Only a failed message's errorMessage is kept, as the turn's
        // failure evidence; provider metadata and model config are dropped.
        turn.stop = stop;
        turn.stop_code = code;
        turn.error = code
            .and(message["errorMessage"].as_str())
            .map(str::to_owned);
    }

    fn pi_compacted(&mut self, key: Option<&str>) {
        let turn_key = key.map(str::to_owned);
        self.output.push_back(ChannelEvent::ContextCompacted {
            turn_key: turn_key.clone(),
        });
        let window = self.driver.pi().context_window;
        self.output.push_back(ChannelEvent::ContextUsage {
            turn_key,
            used_tokens: None,
            window_tokens: window,
        });
    }

    /// Pi's context fill after one assistant response: its `totalTokens`, or
    /// the sum of the four counters (Pi's `calculateContextTokens`). Aborted,
    /// failed and empty responses carry no reading. The window is the
    /// handshake model's configured `contextWindow`.
    fn pi_context(&mut self, key: &str, message: &Value) {
        if matches!(message["stopReason"].as_str(), Some("aborted" | "error")) {
            return;
        }
        let usage = &message["usage"];
        let used = super::safe_count(&usage["totalTokens"])
            .filter(|total| *total > 0)
            .or_else(|| {
                ["input", "output", "cacheRead", "cacheWrite"]
                    .iter()
                    .try_fold(0_u64, |sum, name| {
                        sum.checked_add(super::safe_count(&usage[*name])?)
                    })
                    .filter(|sum| *sum > 0 && *sum <= 9_007_199_254_740_991)
            });
        let Some(used) = used else {
            return;
        };
        let window = self.driver.pi().context_window;
        self.output.push_back(ChannelEvent::ContextUsage {
            turn_key: Some(key.to_owned()),
            used_tokens: Some(used),
            window_tokens: window,
        });
    }

    fn pi_message_end(&mut self, key: &str, message: &Value) {
        if message["role"] != "assistant" {
            return;
        }
        // Each assistant message ends exactly once; `agent_end` repeats the
        // last one and is never counted.
        let state = self.driver.pi();
        let zero_rates = state.zero_model_rates;
        let usage = state.turn.as_mut().and_then(|turn| {
            turn.usage.add(&message["usage"]);
            turn.usage.report(zero_rates)
        });
        // Persist each completed model call, so a process interruption before
        // `agent_settled` cannot discard already reported consumption.
        if let Some(mut usage) = usage {
            // Further model calls may already be in flight. Until the final
            // settled snapshot, these reported amounts are lower bounds only.
            usage["cost_incomplete"] = json!(true);
            usage["token_incomplete"] = json!(true);
            self.output.push_back(ChannelEvent::UsageUpdated {
                turn_key: key.into(),
                usage,
            });
        }
        self.pi_context(key, message);
        self.pi_message_status(message);
        let Some(text) = text_content(&message["content"]) else {
            return self.fault("pi_message_malformed");
        };
        let id = self.pi_message_id(false);
        if let Some(thinking) = thinking_content(&message["content"]) {
            for (index, text) in thinking {
                self.pi_reasoning(key, index, text, false);
            }
        } else {
            // Optional display data cannot invalidate the existing text and
            // stop-reason contract of an otherwise valid assistant message.
            self.diagnostic("pi_reasoning_malformed");
        }
        self.driver
            .pi()
            .turn
            .as_mut()
            .expect("active Pi turn")
            .text
            .snapshot(&text);
        self.assistant_text(key, &id, &text, false);
    }

    fn pi_tool(&mut self, key: &str, frame: &Value) {
        let (Some(id), Some(name)) = (
            frame["toolCallId"]
                .as_str()
                .filter(|id| valid_text(id, MAX_IDENTIFIER)),
            frame["toolName"]
                .as_str()
                .filter(|name| valid_text(name, MAX_IDENTIFIER)),
        ) else {
            return self.fault("pi_tool_malformed");
        };
        let state = self.driver.pi();
        let turn = state.turn.as_mut().expect("active Pi turn");
        turn.text = FinalText::default();
        turn.message = None;
        let start = frame["type"] == "tool_execution_start";
        let completed = frame["type"] == "tool_execution_end";
        if start {
            if state.tools.contains_key(id) {
                return self.fault("pi_tool_conflict");
            }
            state.tools.insert(
                id.into(),
                Tool {
                    turn: key.into(),
                    name: name.into(),
                    args: frame["args"].clone(),
                    open: true,
                },
            );
        }
        let Some(tool) = state
            .tools
            .get_mut(id)
            .filter(|tool| tool.turn == key && tool.name == name && tool.open)
        else {
            return self.fault("pi_unknown_tool");
        };
        let result = &frame[if completed { "result" } else { "partialResult" }];
        if !start && let Some(text) = text_content(&result["content"]) {
            self.output.push_back(ChannelEvent::ToolOutput {
                turn_key: key.into(),
                item_id: id.into(),
                name: name.into(),
                text,
                delta: false,
            });
        }
        if completed && !frame["isError"].is_boolean() {
            return self.fault("pi_tool_malformed");
        }
        let payload = json!({"type":"pi_tool_call","args":tool.args,"status":if completed { if frame["isError"] == true {"failed"} else {"completed"} } else {"in_progress"}});
        tool.open = !completed;
        if start || completed {
            self.output.push_back(ChannelEvent::ToolObserved {
                turn_key: key.into(),
                item_id: id.into(),
                name: name.into(),
                completed,
                payload,
                duration_ms: if completed {
                    frame["durationMs"].as_u64()
                } else {
                    None
                },
            });
        }
        if matches!(&self.plan.runtime, crate::ChannelRuntime::PiRpc(launch) if launch.summary_only)
        {
            self.fault("pi_summary_tool_observed");
            self.pi_cancel();
        }
        if completed {
            self.pi_close_questions(key, Some(id));
        }
    }

    fn pi_settled(&mut self, key: &str, frame: &Value) {
        let Some(aborted) = frame["aborted"].as_bool() else {
            return self.fault("pi_protocol_error");
        };
        let poisoned = self.poisoned;
        let state = self.driver.pi();
        let turn = state.turn.as_ref().expect("active Pi turn");
        let outcome = if aborted {
            ChannelTurnOutcome::Interrupted
        } else {
            match turn.stop {
                Some(Stop::Interrupted) => ChannelTurnOutcome::Interrupted,
                Some(Stop::Completed) if !poisoned => ChannelTurnOutcome::Completed,
                _ => ChannelTurnOutcome::Failed,
            }
        };
        let result = turn.text.result();
        let overflow = turn.text.overflow;
        let usage = turn.usage.report(state.zero_model_rates);
        let retry_exhaustion = (outcome == ChannelTurnOutcome::Failed)
            .then(|| state.native_retries.exhausted.clone())
            .flatten();
        let native_attempts = if !state.native_retries.retry_active {
            state.native_retries.total_attempts
        } else {
            None
        };
        let retry_counted = outcome == ChannelTurnOutcome::Failed
            && (retry_exhaustion.is_some() || native_attempts != Some(0));
        let code = if retry_exhaustion.is_some() {
            "pi_auto_retry_exhausted"
        } else if retry_counted {
            // Only rewrite the terminal code when Pi actually ran native retries
            // or its native retry count could not be confirmed; zero-retry failures
            // preserve exact stop codes and stderr fallback classification.
            "pi_native_retry_counted"
        } else {
            turn.stop_code.unwrap_or(match turn.stop {
                None => "pi_stop_missing",
                Some(_) => "pi_turn_needs_reconciliation",
            })
        };
        let error = if retry_counted {
            let total = native_attempts
                .map_or_else(|| "次数未知".to_owned(), |count| format!("{count} 次"));
            let retry_detail = retry_exhaustion.as_ref().map_or_else(
                || match native_attempts {
                    Some(0) => "本轮没有触发 Pi 原生重试".to_owned(),
                    Some(_) => "本轮的原生重试周期结束后仍失败".to_owned(),
                    None => "Pi 原生重试次数未能确认".to_owned(),
                },
                |retry| match (retry.attempt, retry.max_attempts) {
                    (Some(attempt), Some(max)) => {
                        format!("末次重试循环第 {attempt}/{max} 次后仍失败")
                    }
                    (Some(attempt), None) => format!("末次重试循环第 {attempt} 次后仍失败"),
                    _ => "末次重试循环耗尽".into(),
                },
            );
            let final_error = retry_exhaustion
                .as_ref()
                .and_then(|retry| retry.final_error.as_deref())
                .or_else(|| {
                    turn.error
                        .as_deref()
                        .filter(|error| *error != "Retry cancelled")
                })
                .or(state.native_retries.last_error.as_deref())
                .unwrap_or("原生 Agent 未提供最后错误原因");
            Some(format!(
                "Pi 原生重试计数：本轮累计 {total}（{retry_detail}）。最后错误：{final_error}"
            ))
        } else {
            turn.error.clone()
        };
        if outcome == ChannelTurnOutcome::Failed {
            self.note_failure(
                key,
                Draft::new(code, Rank::Terminal)
                    .hint(pi_error_hint(error.as_deref()))
                    .message(error),
            );
        }
        if outcome == ChannelTurnOutcome::Completed {
            if overflow {
                self.diagnostic("pi_final_result_too_large");
            }
            self.output.push_back(ChannelEvent::FinalResult {
                turn_key: key.into(),
                outcome,
                result,
            });
        } else if outcome == ChannelTurnOutcome::Failed {
            self.diagnostic("pi_turn_failed");
        }
        self.end_turn(key.into(), outcome, usage);
    }
}

fn positive_u32(value: &Value) -> Option<u32> {
    value
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value > 0)
}

/// Pi reports HTTP failures in provider text. Its common transient codes are
/// classified centrally; this adapter additionally covers the rest of 5xx
/// and explicitly keeps every 4xx out of Lab's transient continuation path.
fn pi_error_hint(text: Option<&str>) -> Option<TurnErrorCategory> {
    let text = text?;
    let classified = classify(text);
    match pi_http_status(text) {
        // An exhausted quota remains terminal even when the provider labels it
        // with the otherwise-retryable 429 status.
        Some(429) if classified == TurnErrorCategory::QuotaExceeded => Some(classified),
        Some(429) => Some(TurnErrorCategory::RateLimited),
        // Request Timeout is transient even though HTTP places it in 4xx.
        Some(408) => Some(TurnErrorCategory::UpstreamTransient),
        // An explicit 4xx status takes precedence over unrelated transient
        // wording; keep specific auth, quota and model diagnoses for the user.
        Some(400..=499) => match classified {
            TurnErrorCategory::AuthRequired
            | TurnErrorCategory::QuotaExceeded
            | TurnErrorCategory::ModelUnavailable => Some(classified),
            _ => Some(TurnErrorCategory::Other),
        },
        // An explicit 5xx response is an upstream outage, even when its prose
        // contains terms such as "model unavailable".
        Some(500..=599) => Some(TurnErrorCategory::UpstreamTransient),
        _ if classified != TurnErrorCategory::Other => Some(classified),
        _ => None,
    }
}

fn pi_http_status(text: &str) -> Option<u16> {
    let lower = text.to_ascii_lowercase();
    // Parse only codes immediately following known status labels. Scanning
    // arbitrary nearby digits can mistake a timeout duration or model ID for
    // the HTTP status (for example, "HTTP request failed after 500 ms; status 404").
    for marker in ["api error", "apierror", "status code", "status", "http"] {
        for (index, _) in lower.match_indices(marker) {
            let tail = &lower[index + marker.len()..];
            let status = if marker == "http" {
                http_status_after_http_marker(tail).or_else(|| status_after_label(tail))
            } else {
                status_after_label(tail)
            };
            if status.is_some() {
                return status;
            }
        }
    }
    None
}

/// Parse both `HTTP 503` and a standard status line such as
/// `HTTP/1.1 503 Service Unavailable` without treating digits in an HTTP URL
/// or request duration as the status.
fn http_status_after_http_marker(tail: &str) -> Option<u16> {
    let versioned = tail.trim_start().strip_prefix('/')?;
    let version_end = versioned.find(char::is_whitespace)?;
    let version = &versioned[..version_end];
    let valid_version = version.split_once('.').map_or_else(
        || !version.is_empty() && version.bytes().all(|byte| byte.is_ascii_digit()),
        |(major, minor)| {
            !major.is_empty()
                && !minor.is_empty()
                && major.bytes().all(|byte| byte.is_ascii_digit())
                && minor.bytes().all(|byte| byte.is_ascii_digit())
        },
    );
    valid_version.then(|| status_after_label(&versioned[version_end..]))?
}

fn status_after_label(tail: &str) -> Option<u16> {
    let digits = tail.trim_start_matches(|character: char| {
        character.is_ascii_whitespace() || matches!(character, ':' | '=' | '-')
    });
    let length = digits.bytes().take_while(u8::is_ascii_digit).count();
    if length != 3
        || digits
            .as_bytes()
            .get(length)
            .is_some_and(u8::is_ascii_digit)
    {
        return None;
    }
    let status = digits[..length].parse::<u16>().ok()?;
    (400..=599).contains(&status).then_some(status)
}

fn pi_compaction_completed(frame: &Value) -> bool {
    matches!(
        frame["type"].as_str(),
        Some("auto_compaction_end" | "compaction_end")
    ) && frame["aborted"] != true
        && frame["result"].is_object()
}

fn text_content(content: &Value) -> Option<String> {
    let blocks = content.as_array()?;
    let mut text = String::new();
    for block in blocks.iter().filter(|block| block["type"] == "text") {
        text.push_str(block["text"].as_str()?);
    }
    Some(text)
}

/// Only native thinking text is displayable. Provider replay signatures and
/// explicitly redacted blocks never leave the driver.
fn thinking_content(content: &Value) -> Option<Vec<(usize, &str)>> {
    content
        .as_array()?
        .iter()
        .enumerate()
        .filter(|(_, block)| block["type"] == "thinking" && block["redacted"] != true)
        .map(|(index, block)| Some((index, block["thinking"].as_str()?)))
        .collect()
}

/// Recognized counters of a Pi `Usage`; `cost.total` is kept separately.
const USAGE_COUNTERS: [&str; 5] = ["input", "output", "cacheRead", "cacheWrite", "totalTokens"];

fn zero_model_rates(model: &Value) -> bool {
    ["input", "output", "cacheRead", "cacheWrite"]
        .iter()
        .all(|name| model["cost"][name].as_f64() == Some(0.0))
}

/// Usage of every assistant message of one turn (each model call, including
/// failed and retried ones). A counter or the cost is the turn's sum only
/// while every message reported it; one message without it makes it unknown,
/// never a partial sum. Known costs remain a separate lower bound even after
/// an unpriced message. Other calls, such as compaction summaries, are not
/// assistant messages and are not included.
#[derive(Default)]
struct UsageSum {
    messages: u64,
    counters: [Option<u64>; 5],
    cost: Option<f64>,
    known_cost: Option<f64>,
}

impl UsageSum {
    fn add(&mut self, usage: &Value) {
        let first = self.messages == 0;
        self.messages += 1;
        for (total, name) in self.counters.iter_mut().zip(USAGE_COUNTERS) {
            *total = match (first, *total, usage[name].as_u64()) {
                (true, _, value) => value,
                (false, Some(total), Some(value)) => Some(total.saturating_add(value)),
                _ => None,
            };
        }
        let cost = usage["cost"]["total"]
            .as_f64()
            .filter(|cost| cost.is_finite() && *cost >= 0.0);
        if let Some(cost) = cost {
            self.known_cost = Some(self.known_cost.unwrap_or(0.0) + cost);
        }
        self.cost = match (first, self.cost, cost) {
            (true, _, cost) => cost,
            (false, Some(total), Some(cost)) => Some(total + cost),
            _ => None,
        };
    }

    fn report(&self, zero_model_rates: bool) -> Option<Value> {
        if self.messages == 0 {
            return None;
        }
        let mut usage = USAGE_COUNTERS
            .into_iter()
            .zip(self.counters)
            .filter_map(|(name, count)| count.map(|count| (name.into(), json!(count))))
            .collect::<serde_json::Map<_, _>>();
        let cost = self.cost.filter(|_| !zero_model_rates);
        let lower_bound = self.known_cost.filter(|_| !zero_model_rates);
        if let Some(cost) = cost {
            // Keep a sum of decimal reports free of binary noise.
            usage.insert("cost_usd".into(), json!((cost * 1e9).round() / 1e9));
        } else if let Some(cost) = lower_bound {
            usage.insert(
                "cost_lower_bound_usd".into(),
                json!((cost * 1e9).round() / 1e9),
            );
        }
        // This is the complete cumulative snapshot, not a patch. Missing
        // fields invalidate completeness without discarding known consumption.
        usage.insert("usage_snapshot".into(), json!(true));
        usage.insert("cost_incomplete".into(), json!(cost.is_none()));
        usage.insert("token_incomplete".into(), json!(false));
        usage.insert("source".into(), json!("upstream"));
        usage.insert(
            "cost_source".into(),
            json!(if cost.is_some() || lower_bound.is_some() {
                "native"
            } else {
                "unknown"
            }),
        );
        usage.insert("scope".into(), json!("turn_total"));
        usage.insert("token_coverage".into(), json!("assistant_messages"));
        usage.insert("input_includes_cache".into(), json!(false));
        Some(Value::Object(usage))
    }
}

fn parse_pi_native_commands(frame: &Value) -> Vec<crate::NativeSlashCommand> {
    let mut raw = vec![crate::NativeSlashCommand {
        name: "compact".into(),
        description: "压缩当前会话上下文，保留核心工作记忆".into(),
        argument_hint: Some("[focus]".into()),
        kind: "command".into(),
    }];
    if frame["success"] == true
        && let Some(commands) = frame["data"]["commands"].as_array()
    {
        for entry in commands {
            let Some(name) = entry["name"]
                .as_str()
                .map(str::trim)
                .filter(|name| !name.is_empty())
            else {
                continue;
            };
            let source = entry["source"].as_str().unwrap_or("extension");
            let description = entry["description"].as_str().unwrap_or("").to_owned();
            let kind = if source == "skill" {
                "skill"
            } else {
                "command"
            };
            raw.push(crate::NativeSlashCommand {
                name: name.to_owned(),
                description,
                argument_hint: None,
                kind: kind.to_owned(),
            });
        }
    }
    crate::sanitize_native_commands(raw)
}

#[cfg(test)]
#[path = "../tests/pi.rs"]
mod tests;

#[cfg(test)]
mod compaction_tests {
    use super::*;
    use prismlab_domain::NativeSessionId;

    fn idle_pi_state() -> PiState {
        let launch = PiRpcLaunch::new(
            NativeSessionId::new("11111111-2222-4333-8444-555555555555").unwrap(),
            PathBuf::from("D:/private/ext.ts"),
        );
        let (state, _) = PiState::start(&launch);
        state
    }

    #[test]
    fn pi_compact_encodes_rpc_refuses_busy_turn_and_settles_on_response() {
        let mut state = idle_pi_state();
        let (req_id, frame) = state.prepare_compact(2).unwrap();
        assert_eq!(req_id, "pi-2");
        assert_eq!(frame, json!({"id": "pi-2", "type": "compact"}));

        state.commit_compact(req_id);
        // Duplicate compact while one is in flight is refused.
        assert_eq!(state.prepare_compact(3), Err(ChannelError::TurnActive));

        // Idle compaction events are absorbed cleanly while compacting.
        assert!(state.observe_idle_compaction_event(&json!({
            "type": "compaction_start",
            "reason": "manual"
        })));
        assert!(state.observe_idle_compaction_event(&json!({
            "type": "compaction_end",
            "reason": "manual",
            "aborted": false,
            "result": {"summary": "compacted"}
        })));
        assert_eq!(
            state.finish_compact_response(&json!({
                "id": "pi-2",
                "type": "response",
                "command": "compact",
                "success": true,
                "data": {"summary": "compacted"}
            })),
            Ok(())
        );
        assert!(state.compacting.is_none());

        // Error response propagates Pi's reason without leaving stale state.
        let (req_id, _) = state.prepare_compact(4).unwrap();
        state.commit_compact(req_id);
        assert!(state.observe_idle_compaction_event(&json!({
            "type": "compaction_end",
            "aborted": false,
            "errorMessage": "Nothing to compact"
        })));
        let err = state
            .finish_compact_response(&json!({
                "id": "pi-4",
                "type": "response",
                "command": "compact",
                "success": false,
                "error": "Nothing to compact (session too small)"
            }))
            .unwrap_err();
        assert!(err.contains("Nothing to compact"));
        assert!(state.compacting.is_none());

        // Busy turn strictly refuses `compact` (because Pi's compact() aborts active turns).
        state.turn = Some(Turn {
            started: true,
            message: None,
            reasoning: BTreeMap::new(),
            text: FinalText::default(),
            stop: None,
            stop_code: None,
            error: None,
            usage: UsageSum::default(),
            early_events: Vec::new(),
            early_bytes: 0,
            ui_notification_dropped: false,
            ui_cancelled: false,
            is_slash_command: false,
            is_compact_turn: false,
        });
        assert_eq!(state.prepare_compact(5), Err(ChannelError::TurnActive));

        let commands = parse_pi_native_commands(&json!({
            "id": "pi-commands",
            "type": "response",
            "command": "get_commands",
            "success": true,
            "data": {
                "commands": [
                    {"name": "tree", "description": "Show session tree", "source": "extension"},
                    {"name": "skill:audit", "description": "Run audit", "source": "skill"}
                ]
            }
        }));
        assert_eq!(commands.len(), 3);
        assert_eq!(commands[0].name, "compact");
        assert_eq!(commands[1].name, "tree");
        assert_eq!(commands[1].kind, "command");
        assert_eq!(commands[2].name, "skill:audit");
        assert_eq!(commands[2].kind, "skill");
    }
}
