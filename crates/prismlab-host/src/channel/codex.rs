//! Codex app-server driver: thread and turn JSON-RPC through the runtime codec.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use prismlab_runtime::{
    ScopedNativeEvent,
    codex::{
        ApprovalDecision, ApprovalKind, ClientInfo, ClientRequestKind, CodexError, CodexEvent,
        CodexProtocol, McpStartupUpdate, NotificationKind, RequestId, TurnOutcome,
    },
};
use serde_json::{Map, Value, json};

use super::{
    Driver, PendingPermission, SessionChannel,
    turn_error::{Draft, Rank, codex_hint, error_text},
};
use crate::{
    ChannelError, ChannelEvent, ChannelPermissionDecision, ChannelPlanStep, ChannelPlanStepStatus,
    ChannelTurnOutcome, NativeControlMode, NativeModelReport,
};

const MAX_PENDING_NATIVE: usize = 64;
mod pinned;
mod questions;
mod reasoning;

pub(super) struct CodexState {
    protocol: CodexProtocol,
    steering: BTreeMap<RequestId, (String, crate::ChannelSteeringTarget)>,
    /// A method-not-found response applies to this actual process lifetime.
    steering_supported: bool,
    questions: BTreeMap<String, questions::PendingQuestion>,
    /// Active explicit `thread/compact/start` operation and its adopted native turn.
    compaction: Option<CodexCompaction>,
    /// Native turn identity -> Lab turn key, once the start was accepted.
    turns: BTreeMap<String, String>,
    /// Only currently open native MCP items can identify a tool approval.
    mcp_tools: BTreeMap<(String, String), Value>,
    /// Summary part boundaries only. Text streams to the bounded projection;
    /// the host does not retain a second, unbounded reasoning transcript.
    reasoning_items: BTreeMap<(String, String), ReasoningItem>,
    /// Turn-scoped events that arrived before their turn start was accepted.
    pending: VecDeque<CodexEvent>,
    /// Startup may precede thread/start's response. Only bounded, already
    /// sanitized facts wait for the response to establish exact ownership.
    mcp_startup: BTreeMap<(String, String), McpStartupUpdate>,
    /// `model`/`modelProvider` of the `thread/start|resume` result.
    reported: Option<NativeModelReport>,
    /// Model/effort resolved by initial thread handshake when not pinned in `plan`.
    baseline_model: Option<String>,
    baseline_effort: Option<String>,
    /// Active model/effort overrides sent on subsequent `turn/start` frames.
    turn_model: Option<String>,
    turn_effort: Option<String>,
    turn_service_tier: Option<Option<String>>,
    approval_policy: Option<String>,
    sandbox_policy: Option<String>,
    reasoning_reset: reasoning::ResetState,
    pinned: Option<pinned::PinnedState>,
    /// Latest thread-cumulative `tokenUsage.total`, including a resume replay.
    usage_total: Option<Tokens>,
    /// Usage windows survive completion for precisely scoped late reports.
    usage_windows: BTreeMap<String, UsageWindow>,
    /// Only this turn can advance the baseline for a subsequent turn.
    usage_latest_key: Option<String>,
}

struct UsageWindow {
    base: Tokens,
    latest: Tokens,
    trusted: bool,
    regressed: bool,
}

/// The reported components of one Codex `TokenUsageBreakdown`. Input already
/// includes cached reads/writes; cache fields retain their own native counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Tokens {
    input: Option<u64>,
    output: Option<u64>,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
}

impl Tokens {
    fn read(value: &Value) -> Option<Self> {
        let tokens = Self {
            input: value["inputTokens"].as_u64(),
            output: value["outputTokens"].as_u64(),
            cache_read: value["cachedInputTokens"].as_u64(),
            cache_write: value["cacheWriteInputTokens"].as_u64(),
        };
        (tokens.input.is_some()
            || tokens.output.is_some()
            || tokens.cache_read.is_some()
            || tokens.cache_write.is_some())
        .then_some(tokens)
    }

    /// Known components replace older ones; unknown components keep them.
    fn or(self, previous: Option<Self>) -> Self {
        let previous = previous.unwrap_or_default();
        Self {
            input: self.input.or(previous.input),
            output: self.output.or(previous.output),
            cache_read: self.cache_read.or(previous.cache_read),
            cache_write: self.cache_write.or(previous.cache_write),
        }
    }

    fn regressed(self, previous: Self) -> bool {
        [
            (self.input, previous.input),
            (self.output, previous.output),
            (self.cache_read, previous.cache_read),
            (self.cache_write, previous.cache_write),
        ]
        .into_iter()
        .any(|(now, before)| now.zip(before).is_some_and(|(now, before)| now < before))
    }
}

/// Turn usage from a cumulative counter: a total below the baseline means
/// the counter restarted, and the total itself is this turn's usage.
fn since(total: Option<u64>, base: Option<u64>) -> Option<u64> {
    let (total, base) = (total?, base?);
    Some(if total >= base { total - base } else { total })
}

struct CodexCompaction {
    request_id: RequestId,
    /// `None` for idle maintenance compaction; `Some(turn_key)` for a user `/compact` turn.
    turn_key: Option<String>,
    accepted: bool,
    native_turn: Option<String>,
    compacted: bool,
    error: Option<String>,
    completed: Option<Result<(), String>>,
}

#[derive(Debug, PartialEq, Eq)]
struct CodexCompactionAccepted {
    turn_key: Option<String>,
    native_turn: Option<String>,
    completed: Option<Result<(), String>>,
}

#[derive(Default)]
struct ReasoningItem {
    parts: BTreeSet<u64>,
    emitted: bool,
    completed: bool,
}

impl CodexState {
    pub(super) fn start() -> Result<(Self, Value), ChannelError> {
        let mut protocol = CodexProtocol::new();
        // Codex `app-server` turns `clientInfo.name` into the upstream HTTP
        // `originator` header and the `User-Agent` prefix. Keep Codex's own
        // `DEFAULT_ORIGINATOR` (`codex_cli_rs`) so upstream API channels see
        // Codex's native identity instead of a custom PrismLab UA.
        let frame = protocol
            .initialize(
                RequestId::Integer(1),
                ClientInfo {
                    name: "codex_cli_rs".into(),
                    title: None,
                    version: env!("CARGO_PKG_VERSION").into(),
                },
            )
            .map_err(|_| ChannelError::Protocol)?
            .into_value();
        Ok((
            Self {
                protocol,
                steering: BTreeMap::new(),
                steering_supported: true,
                questions: BTreeMap::new(),
                compaction: None,
                turns: BTreeMap::new(),
                mcp_tools: BTreeMap::new(),
                reasoning_items: BTreeMap::new(),
                pending: VecDeque::new(),
                mcp_startup: BTreeMap::new(),
                reported: None,
                baseline_model: None,
                baseline_effort: None,
                turn_model: None,
                turn_effort: None,
                turn_service_tier: None,
                approval_policy: None,
                sandbox_policy: None,
                reasoning_reset: reasoning::ResetState::default(),
                pinned: None,
                usage_total: None,
                usage_windows: BTreeMap::new(),
                usage_latest_key: None,
            },
            frame,
        ))
    }

    pub(super) fn can_steer(&self) -> bool {
        self.steering_supported && self.steering.is_empty()
    }

    pub(super) fn native_model(&self) -> Option<NativeModelReport> {
        self.reported.clone()
    }

    pub(super) fn init_launch_options(&mut self, options: &Map<String, Value>) {
        self.turn_service_tier = options
            .get("serviceTier")
            .map(|value| value.as_str().map(str::to_owned));
        self.turn_model = options
            .get("model")
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.turn_effort = options
            .get("effort")
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.approval_policy = options
            .get("approvalPolicy")
            .and_then(Value::as_str)
            .map(str::to_owned);
        self.sandbox_policy = options
            .get("sandbox")
            .and_then(Value::as_str)
            .map(str::to_owned);
    }

    pub(super) fn update_control_mode(&mut self, mode: NativeControlMode) {
        let (approval_policy, sandbox_policy) = match mode {
            NativeControlMode::Automatic => ("never", "dangerFullAccess"),
            NativeControlMode::Fine => ("untrusted", "workspaceWrite"),
            NativeControlMode::SummaryOnly => return,
        };
        self.approval_policy = Some(approval_policy.into());
        self.sandbox_policy = Some(sandbox_policy.into());
    }

    pub(super) fn request_pending(&self, id: &RequestId) -> bool {
        self.protocol.is_server_request_pending(id)
    }

    pub(super) fn clear_compaction(&mut self) {
        self.compaction = None;
    }

    fn prepare_compact(
        &self,
        request_id: i64,
    ) -> Result<(CodexProtocol, RequestId, Value), ChannelError> {
        let id = RequestId::Integer(request_id);
        let mut next = self.protocol.clone();
        let frame = next
            .compact_thread(id.clone())
            .map_err(|error| match error {
                CodexError::TurnAlreadyActive => ChannelError::TurnActive,
                _ => ChannelError::Protocol,
            })?
            .into_value();
        Ok((next, id, frame))
    }

    fn commit_compact(
        &mut self,
        next: CodexProtocol,
        request_id: RequestId,
        turn_key: Option<String>,
    ) {
        self.protocol = next;
        self.compaction = Some(CodexCompaction {
            request_id,
            turn_key,
            accepted: false,
            native_turn: None,
            compacted: false,
            error: None,
            completed: None,
        });
    }

    fn on_compact_accepted(
        &mut self,
        request_id: &RequestId,
        scope: &prismlab_runtime::NativeEventScope,
    ) -> Result<CodexCompactionAccepted, &'static str> {
        let Some(compaction) = &mut self.compaction else {
            return Err("native_compaction_unowned");
        };
        if &compaction.request_id != request_id {
            return Err("native_compaction_unowned");
        }
        compaction.accepted = true;
        if let Some(turn) = scope.turn_id() {
            compaction.native_turn = Some(turn.as_str().to_owned());
        }
        let turn_key = compaction.turn_key.clone();
        let native_turn = compaction.native_turn.clone();
        if let Some(result) = compaction.completed.take() {
            self.compaction = None;
            return Ok(CodexCompactionAccepted {
                turn_key,
                native_turn,
                completed: Some(result),
            });
        }
        Ok(CodexCompactionAccepted {
            turn_key,
            native_turn,
            completed: None,
        })
    }

    fn on_compact_rejected(
        &mut self,
        request_id: &RequestId,
        error: &Value,
    ) -> Option<(Option<String>, String)> {
        if self
            .compaction
            .as_ref()
            .is_some_and(|compaction| &compaction.request_id == request_id)
        {
            let turn_key = self.compaction.take().and_then(|c| c.turn_key);
            Some((
                turn_key,
                codex_error_text(error).unwrap_or_else(|| "Codex 拒绝了上下文压缩请求".into()),
            ))
        } else {
            None
        }
    }

    fn adopt_compaction_turn(&mut self, native_turn: &str) -> bool {
        let Some(compaction) = &mut self.compaction else {
            return false;
        };
        match &compaction.native_turn {
            Some(expected) => expected == native_turn,
            None => {
                compaction.native_turn = Some(native_turn.to_owned());
                true
            }
        }
    }

    #[allow(clippy::type_complexity)]
    fn observe_compaction_notification(
        &mut self,
        kind: NotificationKind,
        params: &Value,
    ) -> (
        Option<ChannelEvent>,
        Option<(Option<String>, Result<(), String>)>,
    ) {
        let compaction_turn_key = self.compaction.as_ref().and_then(|c| c.turn_key.clone());
        match kind {
            NotificationKind::ContextCompacted => {
                if let Some(compaction) = &mut self.compaction {
                    compaction.compacted = true;
                }
                (None, None)
            }
            NotificationKind::ItemCompleted if params["item"]["type"] == "contextCompaction" => {
                if let Some(compaction) = &mut self.compaction {
                    compaction.compacted = true;
                }
                (None, None)
            }
            NotificationKind::TokenUsageUpdated => {
                if let Some(total) = Tokens::read(&params["tokenUsage"]["total"]) {
                    self.usage_total = Some(total.or(self.usage_total));
                    self.usage_latest_key = None;
                }
                let context = codex_context(&params["tokenUsage"]).map(|(used, window)| {
                    ChannelEvent::ContextUsage {
                        turn_key: compaction_turn_key,
                        used_tokens: Some(used),
                        window_tokens: window,
                    }
                });
                (context, None)
            }
            NotificationKind::Error { will_retry: false } => {
                if let Some(compaction) = &mut self.compaction
                    && compaction.error.is_none()
                {
                    compaction.error = codex_error_text(&params["error"]);
                }
                (None, None)
            }
            NotificationKind::TurnCompleted(outcome) => {
                let Some(compaction) = &mut self.compaction else {
                    return (None, None);
                };
                let error = &params["turn"]["error"];
                let result = if outcome == TurnOutcome::Completed
                    && !error.is_object()
                    && compaction.compacted
                {
                    Ok(())
                } else {
                    Err(codex_error_text(error)
                        .or_else(|| compaction.error.clone())
                        .unwrap_or_else(|| match outcome {
                            TurnOutcome::Interrupted => "Codex 上下文压缩被中断".into(),
                            TurnOutcome::Completed => {
                                "Codex 压缩轮次结束但未报告上下文压缩完成".into()
                            }
                            TurnOutcome::Failed => "Codex 上下文压缩失败".into(),
                        }))
                };
                if compaction.accepted {
                    let turn_key = self.compaction.take().and_then(|c| c.turn_key);
                    (None, Some((turn_key, result)))
                } else {
                    compaction.completed = Some(result);
                    (None, None)
                }
            }
            _ => (None, None),
        }
    }

    pub(super) fn turn_ended(&mut self, key: &str) {
        self.mcp_tools.retain(|(turn, _), _| turn != key);
        self.reasoning_items.retain(|(turn, _), _| turn != key);
    }

    pub(super) fn drain_pending(&mut self) -> Vec<Value> {
        self.pending
            .drain(..)
            .map(|event| unassociated_payload(&event))
            .collect()
    }

    fn unique_lab_mcp_item(
        &self,
        turn_key: &str,
        server: &Value,
        arguments: &Value,
    ) -> Option<(&str, &Value)> {
        if server != "prismlab" {
            return None;
        }
        // An unknown tool with the same server and arguments is still an
        // ambiguity: the elicitation carries no trustworthy tool identity.
        let mut candidates = self.mcp_tools.iter().filter(|((turn, _), item)| {
            turn == turn_key && item["server"] == *server && item["arguments"] == *arguments
        });
        let ((_, item_id), item) = candidates.next()?;
        if candidates.next().is_some()
            || !matches!(
                item["tool"].as_str(),
                Some(
                    "lab_dispatch"
                        | "lab_dispatch_batch"
                        | "lab_continue_task"
                        | "lab_continue_batch"
                        | "lab_review_batch"
                        | "lab_deliver_revision"
                        | "lab_adopt_revision"
                        | "lab_task_status"
                        | "lab_submit"
                        | "lab_question"
                        | "lab_send_message"
                        | "lab_review"
                        | "lab_answer"
                )
            )
        {
            return None;
        }
        Some((item_id, item))
    }
}

pub(super) fn validate_thread_options(options: &Map<String, Value>) -> Result<(), ChannelError> {
    const OPTIONS: &[&str] = &[
        "model",
        "modelProvider",
        "approvalPolicy",
        "sandbox",
        "config",
        "baseInstructions",
        "developerInstructions",
        "serviceTier",
        "effort",
        "_prismlabReasoningReset",
    ];
    if options.keys().any(|key| !OPTIONS.contains(&key.as_str())) {
        return Err(ChannelError::InvalidLaunch);
    }
    if options.get("serviceTier").is_some_and(|value| {
        !value.is_null()
            && value
                .as_str()
                .and_then(crate::agent_config::native_models::codex_service_tier)
                .is_none()
    }) {
        return Err(ChannelError::InvalidLaunch);
    }
    if options.get("effort").is_some_and(|value| {
        value.as_str().is_none_or(|value| {
            !prismlab_runtime::reasoning::valid_reasoning_effort("codex", Some(value))
        })
    }) || options
        .get("_prismlabReasoningReset")
        .is_some_and(|value| value != &json!(true))
    {
        return Err(ChannelError::InvalidLaunch);
    }
    if (options.contains_key("effort") || options.contains_key("_prismlabReasoningReset"))
        && options
            .get("config")
            .is_some_and(|value| !value.is_object())
    {
        return Err(ChannelError::InvalidLaunch);
    }
    Ok(())
}

impl SessionChannel {
    pub(super) fn codex_steer(
        &mut self,
        request_id: i64,
        input_id: &str,
        target: &crate::ChannelSteeringTarget,
        text: &str,
    ) -> Result<u64, ChannelError> {
        let state = self.driver.codex();
        if state.protocol.native_session_id() != Some(&target.native_session) {
            return Err(ChannelError::TurnNotActive);
        }
        let native = prismlab_runtime::NativeTurnId::new(&target.native_turn)
            .map_err(|_| ChannelError::InvalidInput)?;
        let mut next = state.protocol.clone();
        let frame = next
            .steer_turn(RequestId::Integer(request_id), &native, input_id, text)
            .map_err(|_| ChannelError::TurnNotActive)?
            .into_value();
        let write = self.process.send_json(&frame)?.get();
        let state = self.driver.codex();
        state.protocol = next;
        state.steering.insert(
            RequestId::Integer(request_id),
            (input_id.into(), target.clone()),
        );
        Ok(write)
    }

    pub(super) fn codex_steer_not_written(
        &mut self,
        request: &RequestId,
    ) -> Result<(), ChannelError> {
        let state = self.driver.codex();
        if state.steering.remove(request).is_some() {
            state
                .protocol
                .discard_unwritten_steer(request)
                .map_err(|_| ChannelError::Protocol)?;
        }
        Ok(())
    }

    pub(super) fn codex_send_turn(
        &mut self,
        request_id: i64,
        turn_key: &str,
        text: &str,
    ) -> Result<u64, ChannelError> {
        if let Some((cmd, rest)) = crate::parse_native_slash_command(text) {
            if cmd.eq_ignore_ascii_case("compact") {
                let (next, id, frame) = self.driver.codex().prepare_compact(request_id)?;
                let write = self.process.send_json(&frame)?.get();
                self.driver
                    .codex()
                    .commit_compact(next, id, Some(turn_key.to_owned()));
                return Ok(write);
            }
            if cmd.eq_ignore_ascii_case("review") {
                let mut next = self.driver.codex().protocol.clone();
                let frame = next
                    .start_review(
                        RequestId::Integer(request_id),
                        (!rest.is_empty()).then_some(rest),
                    )
                    .map_err(|_| ChannelError::Protocol)?
                    .into_value();
                let write = self.process.send_json(&frame)?.get();
                self.driver.codex().protocol = next;
                return Ok(write);
            }
        }
        let state = self.driver.codex();
        let mut next = state.protocol.clone();
        let skills = state.pinned_inputs();
        let model = state.turn_model.as_deref();
        let effort = state.turn_effort.as_deref();
        let tier = state.turn_service_tier.as_ref().map(|tier| tier.as_deref());
        let approval_policy = state.approval_policy.clone();
        let sandbox_policy = state.sandbox_policy.clone();
        let mut frame = next
            .start_turn_with_options(
                RequestId::Integer(request_id),
                text,
                model,
                effort,
                tier,
                &skills,
            )
            .map_err(|_| ChannelError::Protocol)?
            .into_value();
        let params = frame
            .get_mut("params")
            .and_then(Value::as_object_mut)
            .ok_or(ChannelError::Protocol)?;
        if let Some(policy) = approval_policy {
            params.insert("approvalPolicy".into(), json!(policy));
        }
        if let Some(policy) = sandbox_policy {
            let policy = match policy.as_str() {
                "read-only" => "readOnly",
                "workspace-write" => "workspaceWrite",
                "danger-full-access" => "dangerFullAccess",
                value => value,
            };
            params.insert("sandboxPolicy".into(), json!({"type": policy}));
        }
        let write = self.process.send_json(&frame)?.get();
        self.driver.codex().protocol = next;
        Ok(write)
    }

    pub(super) fn codex_compact(&mut self, request_id: i64) -> Result<u64, ChannelError> {
        let (next, id, frame) = self.driver.codex().prepare_compact(request_id)?;
        let write = self.process.send_json(&frame)?.get();
        self.driver.codex().commit_compact(next, id, None);
        Ok(write)
    }

    /// Applies model and/or reasoning effort changes on a running Codex channel
    /// for subsequent `turn/start` calls without restarting `app-server`.
    /// Clearing an explicit selection back to `None` succeeds on the next turn
    /// when the native baseline was observed or its configured default is known.
    pub(super) fn codex_apply_runtime_settings(
        &mut self,
        update: &crate::RuntimeSettingsUpdate,
    ) -> crate::LiveSettingsOutcome {
        let mut outcome = crate::LiveSettingsOutcome::default();
        let state = self.driver.codex();
        if update.service_tier_changed {
            state.turn_service_tier = Some(
                update
                    .service_tier
                    .clone()
                    .or_else(|| update.fallback_default_service_tier.clone()),
            );
            outcome.service_tier = Some(crate::LiveSettingStatus::NextTurn);
        }
        if update.model_changed {
            match update.model.as_deref() {
                Some(model) => {
                    state.turn_model = Some(model.to_owned());
                    outcome.model = Some(crate::LiveSettingStatus::NextTurn);
                }
                None => {
                    if let Some(baseline) = state
                        .baseline_model
                        .clone()
                        .or_else(|| update.fallback_default_model.clone())
                    {
                        state.turn_model = Some(baseline);
                        outcome.model = Some(crate::LiveSettingStatus::NextTurn);
                    } else {
                        outcome.model = Some(crate::LiveSettingStatus::RequiresRestart);
                    }
                }
            }
        }
        if update.reasoning_effort_changed {
            match update.reasoning_effort.as_deref() {
                Some(effort) => {
                    state.turn_effort = Some(effort.to_owned());
                    outcome.reasoning_effort = Some(crate::LiveSettingStatus::NextTurn);
                }
                None => {
                    let same_model =
                        state.turn_model.is_none() || state.turn_model == state.baseline_model;
                    if same_model {
                        if let Some(baseline) = state.baseline_effort.clone() {
                            state.turn_effort = Some(baseline);
                            outcome.reasoning_effort = Some(crate::LiveSettingStatus::NextTurn);
                        } else {
                            outcome.reasoning_effort =
                                Some(crate::LiveSettingStatus::RequiresRestart);
                        }
                    } else {
                        // Switching away from the launch model with default effort:
                        // omit `effort` on `turn/start` so Codex uses the new model's default.
                        state.turn_effort = None;
                        outcome.reasoning_effort = Some(crate::LiveSettingStatus::NextTurn);
                    }
                }
            }
        }
        let updated_report = if self.ready
            && (matches!(
                outcome.model,
                Some(crate::LiveSettingStatus::NextTurn | crate::LiveSettingStatus::AppliedNow)
            ) || matches!(
                outcome.reasoning_effort,
                Some(crate::LiveSettingStatus::NextTurn | crate::LiveSettingStatus::AppliedNow)
            )) {
            if let Some(reported) = &mut state.reported {
                if let Some(model) = &state.turn_model {
                    reported.model = Some(model.clone());
                }
                if update.reasoning_effort_changed {
                    reported.reasoning_effort = state.turn_effort.clone();
                }
            }
            state.reported.clone()
        } else {
            None
        };
        if let Some(report) = updated_report {
            self.output
                .push_back(ChannelEvent::RuntimeModelUpdated(report));
        }
        outcome
    }

    pub(super) fn codex_interrupt(&mut self, request_id: i64) -> Result<u64, ChannelError> {
        let mut next = self.driver.codex().protocol.clone();
        let frame = next
            .interrupt(RequestId::Integer(request_id))
            .map_err(|_| ChannelError::Protocol)?
            .into_value();
        let write = self.process.send_json(&frame)?.get();
        self.driver.codex().protocol = next;
        Ok(write)
    }

    pub(super) fn codex_answer(
        &mut self,
        request_id: &str,
        decision: ChannelPermissionDecision,
    ) -> Result<u64, ChannelError> {
        let Driver::Codex(state) = &self.driver else {
            return Err(ChannelError::UnknownPermission);
        };
        let Some(PendingPermission::Codex {
            id, turn, mcp_item, ..
        }) = self.permissions.get(request_id)
        else {
            return Err(ChannelError::UnknownPermission);
        };
        if decision == ChannelPermissionDecision::AllowOnce
            && let Some(item_id) = mcp_item
        {
            let item = state
                .mcp_tools
                .get(&(turn.clone(), item_id.clone()))
                .ok_or(ChannelError::UnknownPermission)?;
            if state
                .unique_lab_mcp_item(turn, &item["server"], &item["arguments"])
                .is_none_or(|(matched_id, _)| matched_id != item_id)
            {
                return Err(ChannelError::NeedsReconciliation);
            }
        }
        let mut next = state.protocol.clone();
        let choice = match decision {
            ChannelPermissionDecision::AllowOnce => ApprovalDecision::Accept,
            ChannelPermissionDecision::Deny => ApprovalDecision::Decline,
        };
        let frame = next
            .respond_approval(id, choice)
            .map_err(|_| ChannelError::Protocol)?
            .into_value();
        let turn = turn.clone();
        let write = self.send_permission_reply(request_id, &turn, &frame)?;
        self.driver.codex().protocol = next;
        Ok(write)
    }

    pub(super) fn codex_frame(&mut self, mut frame: Value) {
        if self.codex_pinned_response(&frame) {
            return;
        }
        if frame.get("id").is_none() && frame["method"] == "account/rateLimits/updated" {
            // This notification has no thread/account ID. The exclusive,
            // already-confirmed connection is its only ownership evidence.
            if self.native_announced
                && !self.poisoned
                && let Some(native_session) = self.native.clone()
                && let Some(update) = super::quota::codex(&frame)
            {
                self.output.push_back(ChannelEvent::NativeQuotaUpdated {
                    native_session,
                    update,
                });
            }
            return;
        }
        if frame["method"] == "mcpServer/startupStatus/updated" {
            if let Some(update) = McpStartupUpdate::from_notification(&frame) {
                self.codex_mcp_startup(update);
            }
            // Invalid/unowned reports must not leak through raw-frame audit.
            return;
        }
        // Reviewed notifications for UI surfaces this host does not expose.
        // Their payloads are not errors or transcript text (and may be private).
        if frame.get("id").is_none()
            && matches!(
                frame["method"].as_str(),
                Some(
                    "account/updated"
                        | "turn/diff/updated"
                        | "mcpServer/oauthLogin/completed"
                        | "warning"
                        | "thread/name/updated"
                        | "thread/settings/updated"
                        | "skills/changed"
                        | "item/mcpToolCall/progress"
                        | "item/fileChange/patchUpdated"
                        | "item/plan/delta"
                )
            )
        {
            return;
        }
        if self.codex_reasoning_response(&frame) {
            return;
        }
        let usage_update = frame["method"] == "thread/tokenUsage/updated";
        let compaction_update = frame["method"] == "thread/compacted";
        // Drop raw reasoning before decoding, pending queues and every error
        // path. Only summary text is eligible for an owned display event.
        let raw_reasoning = frame["method"] == "item/reasoning/textDelta";
        if raw_reasoning {
            if let Some(params) = frame["params"].as_object_mut()
                && params.get("delta").is_some_and(Value::is_string)
            {
                params.insert("delta".into(), Value::String(String::new()));
            }
        } else if matches!(
            frame["method"].as_str(),
            Some("item/started" | "item/completed")
        ) && frame["params"]["item"]["type"] == "reasoning"
            && let Some(item) = frame["params"]["item"].as_object_mut()
        {
            item.remove("content");
        }
        match self.driver.codex().protocol.ingest(frame.clone()) {
            Ok(CodexEvent::Notification {
                kind: NotificationKind::ReasoningTextDelta,
                ..
            }) => {}
            Ok(event) => self.codex_event(event),
            Err(CodexError::InvalidDisplayData) => {
                if usage_update {
                    // Replayed history (before the resume response, or with
                    // no turn) can only become this thread's baseline.
                    self.codex_usage_baseline(&frame["params"]);
                }
                self.output.push_back(ChannelEvent::Diagnostic {
                    code: "native_console_update_dropped",
                });
            }
            Err(_) if compaction_update => {
                // Startup broadcasts and foreign/malformed identities do not
                // establish a compaction of this registered native session.
                self.diagnostic("native_context_compaction_unassociated");
            }
            Err(_) if frame["method"] == "item/tool/requestUserInput" => {
                // A secret or malformed prompt must not escape through the
                // generic unassociated-frame audit path.
                self.codex_question_unsupported("codex_user_question_invalid");
            }
            Err(error) => {
                let startup = !self.ready && !self.native_announced && self.active.is_none();
                // Startup evidence contains only the fixed decoder category;
                // an invalid handshake payload is not a transcript/replay.
                if !startup && !raw_reasoning {
                    self.output.push_back(ChannelEvent::Unassociated {
                        payload: if usage_update {
                            json!({"type":"codex_unassociated_usage"})
                        } else {
                            frame
                        },
                    });
                }
                self.fault("native_protocol_error");
                if startup {
                    self.startup_diagnostic(error.diagnostic_code(), Some(error.to_string()));
                }
            }
        }
    }

    fn codex_event(&mut self, event: CodexEvent) {
        // The codec keeps consuming native frames while turn/start ownership is
        // pending. Resolution or a terminal turn can therefore retire a request
        // before we replay it; the queued event is not proof it is still live.
        if let CodexEvent::ApprovalRequested { request_id, .. }
        | CodexEvent::UserInputRequested { request_id, .. } = &event
            && !self
                .driver
                .codex()
                .protocol
                .is_server_request_pending(request_id)
        {
            return;
        }
        match event {
            CodexEvent::InitializationAccepted { .. } => {
                let initialized = self
                    .driver
                    .codex()
                    .protocol
                    .initialized()
                    .map(|value| value.into_value());
                match initialized {
                    Ok(frame) => self.write_control(frame),
                    Err(_) => self.fault("native_handshake_failed"),
                }
                self.codex_pinned_or_thread();
            }
            CodexEvent::ThreadEstablished {
                session_id,
                resumed,
                active_turn,
                ready_for_new_turn,
                payload,
                ..
            } => {
                // The thread's effective selection as the app-server reports
                // it (ThreadStartResponse/ThreadResumeResponse `model`,
                // `modelProvider`). Kept only as bounded identifiers.
                let result = &payload.as_value()["result"];
                let report = NativeModelReport {
                    model: super::native_identifier(&result["model"]),
                    provider: super::native_identifier(&result["modelProvider"]),
                    reasoning_effort: super::native_identifier(&result["reasoningEffort"]),
                };
                self.resolve_header_selection(&report);
                let has_model_override = self.plan.codex_thread_options.contains_key("model");
                let has_effort_override = self.plan.codex_thread_options.contains_key("effort");
                let state = self.driver.codex();
                if !has_model_override {
                    state.baseline_model = report.model.clone();
                }
                if !has_effort_override {
                    state.baseline_effort = report.reasoning_effort.clone();
                } else if let Some(reset_effort) = state.reasoning_reset.expected.clone() {
                    state.baseline_effort = Some(reset_effort);
                }
                state.reported = Some(report);
                self.native = Some(session_id.clone());
                if !self.codex_reasoning_confirmed(result) {
                    return;
                }
                // Retain the response identity for reconciliation, but a
                // later success cannot undo an earlier protocol fault.
                if self.poisoned {
                    return;
                }
                if active_turn.is_some() || !ready_for_new_turn {
                    self.fault("native_resume_requires_reconciliation");
                    self.startup_diagnostic(
                        "native_resume_requires_reconciliation",
                        Some(format!(
                            "Codex thread is not ready for a new turn (status={}, active_turn_present={})",
                            result["thread"]["status"]["type"]
                                .as_str()
                                .unwrap_or("unreported"),
                            active_turn.is_some()
                        )),
                    );
                    return;
                }
                self.ready = true;
                self.native_announced = true;
                self.output.push_back(ChannelEvent::InputReady);
                self.output.push_back(ChannelEvent::Ready {
                    native_session: session_id,
                    resumed,
                });
                self.output.push_back(ChannelEvent::NativeCommandsUpdated {
                    commands: vec![
                        crate::NativeSlashCommand {
                            name: "compact".into(),
                            description: "压缩当前线程上下文，保留核心工作记忆".into(),
                            argument_hint: None,
                            kind: "command".into(),
                        },
                        crate::NativeSlashCommand {
                            name: "review".into(),
                            description: "审查当前未提交改动或指定分支".into(),
                            argument_hint: Some("[branch]".into()),
                            kind: "command".into(),
                        },
                    ],
                });
                for (_, update) in std::mem::take(&mut self.driver.codex().mcp_startup) {
                    self.codex_mcp_startup(update);
                }
            }
            CodexEvent::TurnStartAccepted { scope, .. } => {
                let Some(native) = scope.turn_id() else {
                    self.fault("native_turn_identity_missing");
                    return;
                };
                let Some(turn) = &mut self.active else {
                    self.fault("native_turn_unowned");
                    return;
                };
                turn.native = Some(native.as_str().to_owned());
                turn.accepted = true;
                let key = turn.key.clone();
                let native_turn = turn.native.clone();
                self.driver
                    .codex()
                    .turns
                    .insert(native.as_str().to_owned(), key.clone());
                self.output.push_back(ChannelEvent::InputAccepted {
                    turn_key: key,
                    native_turn,
                });
                while let Some(event) = self.driver.codex().pending.pop_front() {
                    self.codex_event(event);
                }
            }
            CodexEvent::CompactThreadAccepted {
                request_id, scope, ..
            } => match self.driver.codex().on_compact_accepted(&request_id, &scope) {
                Ok(accepted) => {
                    if let Some(key) = accepted.turn_key.as_deref() {
                        if let Some(turn) = &mut self.active
                            && turn.key == key
                        {
                            turn.native = accepted.native_turn.clone();
                            if !turn.accepted {
                                turn.accepted = true;
                                self.output.push_back(ChannelEvent::InputAccepted {
                                    turn_key: key.to_owned(),
                                    native_turn: accepted.native_turn.clone(),
                                });
                            }
                        }
                        self.mark_started(key);
                    }
                    if let Some(result) = accepted.completed {
                        self.finish_codex_compaction(accepted.turn_key, result);
                    }
                }
                Err(code) => self.fault(code),
            },
            CodexEvent::TurnSteerAccepted {
                request_id, scope, ..
            } => {
                let Some((input_id, target)) = self.driver.codex().steering.remove(&request_id)
                else {
                    self.fault("native_steering_request_unowned");
                    return;
                };
                if scope.native_session_id() != &target.native_session
                    || scope.turn_id().map(|turn| turn.as_str())
                        != Some(target.native_turn.as_str())
                {
                    self.fault("native_steering_scope_mismatch");
                    return;
                }
                self.output
                    .push_back(ChannelEvent::SteeringAccepted { input_id, target });
            }
            CodexEvent::Notification { .. }
            | CodexEvent::ApprovalRequested { .. }
            | CodexEvent::UserInputRequested { .. } => {
                let scope = event.scope();
                let native = scope
                    .as_ref()
                    .and_then(|scope| scope.turn_id())
                    .map(|id| id.as_str());
                let owned = native.and_then(|id| self.driver.codex().turns.get(id).cloned());
                if let Some(key) = owned {
                    self.codex_scoped(event, key);
                } else if let Some(turn_id) = native
                    && self.driver.codex().adopt_compaction_turn(turn_id)
                {
                    self.codex_compaction_event(event);
                } else if native.is_some()
                    && self
                        .active
                        .as_ref()
                        .is_some_and(|turn| turn.native.is_none())
                {
                    if self.driver.codex().pending.len() >= MAX_PENDING_NATIVE {
                        self.output.push_back(ChannelEvent::Unassociated {
                            payload: unassociated_payload(&event),
                        });
                        self.fault("native_pending_events_full");
                    } else {
                        self.driver.codex().pending.push_back(event);
                    }
                } else if native.is_some() {
                    if matches!(
                        event,
                        CodexEvent::Notification {
                            kind: NotificationKind::TokenUsageUpdated,
                            ..
                        }
                    ) {
                        self.codex_usage_baseline(&event.payload().as_value()["params"]);
                    }
                    if codex_compaction_completed(&event) {
                        self.output
                            .push_back(ChannelEvent::ContextCompacted { turn_key: None });
                    }
                    self.output.push_back(ChannelEvent::Unassociated {
                        payload: unassociated_payload(&event),
                    });
                }
            }
            CodexEvent::RequestFailed {
                request_id,
                operation,
                code: rpc,
                payload,
                ..
            } => {
                if operation == ClientRequestKind::SteerTurn {
                    let Some((input_id, target)) = self.driver.codex().steering.remove(&request_id)
                    else {
                        self.fault("native_steering_request_unowned");
                        return;
                    };
                    if rpc == -32601 {
                        self.driver.codex().steering_supported = false;
                    }
                    self.output.push_back(ChannelEvent::SteeringRejected {
                        input_id,
                        target,
                        code: rpc,
                    });
                } else if operation == ClientRequestKind::CompactThread {
                    if let Some((turn_key, reason)) = self
                        .driver
                        .codex()
                        .on_compact_rejected(&request_id, &payload.as_value()["error"])
                    {
                        self.finish_codex_compaction(turn_key, Err(reason));
                    } else {
                        self.fault("native_request_failed");
                    }
                } else if operation == ClientRequestKind::StartTurn {
                    if let Some(turn) = self.active.take() {
                        let message = payload.as_value()["error"]["message"]
                            .as_str()
                            .map(str::to_owned);
                        self.note_failure(
                            &turn.key,
                            Draft::new("codex_turn_start_rejected", Rank::Terminal)
                                .message(message),
                        );
                        self.end_turn(turn.key, ChannelTurnOutcome::Failed, None);
                    }
                } else {
                    self.fault("native_request_failed");
                    if !self.native_announced
                        && matches!(
                            operation,
                            ClientRequestKind::Initialize
                                | ClientRequestKind::StartThread
                                | ClientRequestKind::ResumeThread
                        )
                    {
                        let error = &payload.as_value()["error"];
                        self.startup_failure(
                            "native_request_failed",
                            codex_startup_error_text(rpc, error),
                            codex_hint(&error["data"]["codexErrorInfo"]),
                        );
                    }
                }
            }
            CodexEvent::UnsupportedRequest { request_id, .. } => {
                self.output.push_back(ChannelEvent::Diagnostic {
                    code: "native_unsupported_request",
                });
                match self.driver.codex().protocol.reject_unsupported(&request_id) {
                    Ok(frame) => self.write_control(frame.into_value()),
                    Err(_) => self.fault("native_unsupported_request_unresolved"),
                }
            }
            CodexEvent::UnknownNotification { .. } => {
                self.output.push_back(ChannelEvent::Diagnostic {
                    code: "native_unknown_notification",
                })
            }
            CodexEvent::RequestResolved { request_id, .. } => {
                self.codex_resolve_question(&request_id);
                // This notification is thread-scoped, not turn-scoped. The
                // original request binds it to the exact Lab turn even after
                // our response was queued or written.
                let found =
                    self.permissions
                        .iter()
                        .find_map(|(key, permission)| match permission {
                            PendingPermission::Codex { id, turn, .. } if *id == request_id => {
                                Some((key.clone(), turn.clone()))
                            }
                            _ => None,
                        });
                if let Some((id, turn_key)) = found {
                    self.permissions.remove(&id);
                    self.output.push_back(ChannelEvent::PermissionResolved {
                        turn_key,
                        request_id: id,
                    });
                }
            }
            CodexEvent::InterruptAccepted { .. } => {}
        }
    }

    fn finish_codex_compaction(&mut self, turn_key: Option<String>, result: Result<(), String>) {
        match turn_key {
            None => match result {
                Ok(()) => self.complete_compaction(),
                Err(reason) => self.fail_compaction(reason),
            },
            Some(key) => match result {
                Ok(()) => {
                    self.output.push_back(ChannelEvent::ContextCompacted {
                        turn_key: Some(key.clone()),
                    });
                    let note = "上下文已压缩。";
                    self.assistant_text(&key, &format!("compact-{key}"), note, false);
                    self.output.push_back(ChannelEvent::FinalResult {
                        turn_key: key.clone(),
                        outcome: ChannelTurnOutcome::Completed,
                        result: Some(note.to_owned()),
                    });
                    self.end_turn(key, ChannelTurnOutcome::Completed, None);
                }
                Err(reason) => {
                    self.note_failure(
                        &key,
                        Draft::new("codex_compaction_failed", Rank::Terminal).message(Some(reason)),
                    );
                    self.end_turn(key, ChannelTurnOutcome::Failed, None);
                }
            },
        }
    }

    fn codex_compaction_event(&mut self, event: CodexEvent) {
        match event {
            CodexEvent::Notification { kind, payload, .. } => {
                let params = &payload.as_value()["params"];
                let (context, outcome) = self
                    .driver
                    .codex()
                    .observe_compaction_notification(kind, params);
                if let Some(event) = context {
                    self.output.push_back(event);
                }
                if let Some((turn_key, result)) = outcome {
                    self.finish_codex_compaction(turn_key, result);
                }
            }
            CodexEvent::ApprovalRequested { request_id, .. } => {
                match self
                    .driver
                    .codex()
                    .protocol
                    .respond_approval(&request_id, ApprovalDecision::Decline)
                {
                    Ok(frame) => self.write_control(frame.into_value()),
                    Err(_) => self.fault("native_compaction_approval_unresolved"),
                }
            }
            CodexEvent::UserInputRequested { request_id, .. } => {
                match self
                    .driver
                    .codex()
                    .protocol
                    .respond_user_input(&request_id, None)
                {
                    Ok(frame) => self.write_control(frame.into_value()),
                    Err(_) => self.fault("native_compaction_question_unresolved"),
                }
            }
            _ => {}
        }
    }

    fn codex_mcp_startup(&mut self, update: McpStartupUpdate) {
        if self.poisoned {
            return;
        }
        if let Some(native) = &self.native {
            if self.native_announced && native == &update.thread {
                self.output.push_back(ChannelEvent::McpStartupStatus {
                    native_session: update.thread,
                    name: update.name,
                    status: update.status,
                });
            }
        } else {
            let pending = &mut self.driver.codex().mcp_startup;
            let key = (update.thread.as_str().into(), update.name.clone());
            if pending.contains_key(&key) || pending.len() < MAX_PENDING_NATIVE {
                pending.insert(key, update);
            }
        }
    }

    fn codex_scoped(&mut self, event: CodexEvent, key: String) {
        match event {
            CodexEvent::Notification { kind, payload, .. } => {
                let params = &payload.as_value()["params"];
                match kind {
                    NotificationKind::ContextCompacted => {
                        self.output.push_back(ChannelEvent::ContextCompacted {
                            turn_key: Some(key),
                        });
                    }
                    NotificationKind::TurnStarted => self.mark_started(&key),
                    NotificationKind::TurnCompleted(outcome) => {
                        let error = &params["turn"]["error"];
                        // A terminal error is a failure, whatever the status
                        // or a later process exit code says.
                        let code = match outcome {
                            TurnOutcome::Failed => Some("codex_turn_failed"),
                            TurnOutcome::Completed if error.is_object() => {
                                Some("codex_turn_completed_with_error")
                            }
                            _ => None,
                        };
                        let outcome = match outcome {
                            _ if code.is_some() => ChannelTurnOutcome::Failed,
                            TurnOutcome::Interrupted => ChannelTurnOutcome::Interrupted,
                            _ => ChannelTurnOutcome::Completed,
                        };
                        if let Some(code) = code {
                            self.note_failure(
                                &key,
                                Draft::new(code, Rank::Terminal)
                                    .message(codex_error_text(error))
                                    .hint(codex_hint(&error["codexErrorInfo"])),
                            );
                        }
                        self.end_turn(key, outcome, None);
                    }
                    NotificationKind::AgentMessageDelta => {
                        if let (Some(id), Some(text)) =
                            (params["itemId"].as_str(), params["delta"].as_str())
                        {
                            self.assistant_text(&key, id, text, true);
                        }
                    }
                    NotificationKind::ReasoningSummaryDelta
                    | NotificationKind::ReasoningSummaryPartAdded => {
                        if self.finished_turns.contains(&key) {
                            return;
                        }
                        let id = params["itemId"].as_str().expect("validated item ID");
                        let index = params["summaryIndex"].as_u64().expect("validated index");
                        let item = self
                            .driver
                            .codex()
                            .reasoning_items
                            .entry((key.clone(), id.into()))
                            .or_default();
                        if item.completed {
                            return;
                        }
                        let text = params["delta"].as_str().unwrap_or_default();
                        if text.is_empty() {
                            return;
                        }
                        let first = item.parts.insert(index);
                        let text = if first && item.emitted {
                            format!("\n{text}")
                        } else {
                            text.into()
                        };
                        item.emitted = true;
                        self.output.push_back(ChannelEvent::Reasoning {
                            turn_key: key,
                            item_id: id.into(),
                            text,
                            delta: true,
                            completed: false,
                        });
                    }
                    NotificationKind::PlanUpdated => {
                        if self.finished_turns.contains(&key) {
                            return;
                        }
                        let steps = params["plan"]
                            .as_array()
                            .expect("validated plan")
                            .iter()
                            .map(|step| ChannelPlanStep {
                                text: step["step"].as_str().expect("validated text").into(),
                                status: match step["status"].as_str() {
                                    Some("inProgress") => ChannelPlanStepStatus::InProgress,
                                    Some("completed") => ChannelPlanStepStatus::Completed,
                                    _ => ChannelPlanStepStatus::Pending,
                                },
                            })
                            .collect();
                        self.output.push_back(ChannelEvent::PlanUpdated {
                            turn_key: key,
                            steps,
                        });
                    }
                    NotificationKind::TokenUsageUpdated => {
                        let usage = self.codex_turn_usage(&key, &params["tokenUsage"]);
                        let context = codex_context(&params["tokenUsage"]);
                        self.output.push_back(ChannelEvent::UsageUpdated {
                            turn_key: key.clone(),
                            usage,
                        });
                        if let Some((used, window)) = context {
                            self.output.push_back(ChannelEvent::ContextUsage {
                                turn_key: Some(key),
                                used_tokens: Some(used),
                                window_tokens: window,
                            });
                        }
                    }
                    NotificationKind::CommandOutputDelta
                    | NotificationKind::FileChangeOutputDelta => {
                        if let (Some(id), Some(text)) =
                            (params["itemId"].as_str(), params["delta"].as_str())
                        {
                            self.output.push_back(ChannelEvent::ToolOutput {
                                turn_key: key,
                                item_id: id.into(),
                                name: if kind == NotificationKind::CommandOutputDelta {
                                    "commandExecution"
                                } else {
                                    "fileChange"
                                }
                                .into(),
                                text: text.into(),
                                delta: true,
                            });
                        }
                    }
                    NotificationKind::ItemStarted | NotificationKind::ItemCompleted => {
                        let item = &params["item"];
                        let completed = matches!(kind, NotificationKind::ItemCompleted);
                        if completed && item["type"] == "contextCompaction" {
                            self.output.push_back(ChannelEvent::ContextCompacted {
                                turn_key: Some(key.clone()),
                            });
                        }
                        if completed && let Some(item_id) = item["id"].as_str() {
                            self.codex_close_questions(&key, Some(item_id));
                        }
                        if item["type"] == "mcpToolCall"
                            && let Some(id) = item["id"].as_str()
                        {
                            let identity = (key.clone(), id.to_owned());
                            let tools = &mut self.driver.codex().mcp_tools;
                            if completed {
                                tools.remove(&identity);
                            } else if tools.get(&identity).is_some_and(|previous| {
                                previous["server"] != item["server"]
                                    || previous["tool"] != item["tool"]
                                    || previous["arguments"] != item["arguments"]
                            }) {
                                self.fault("native_tool_identity_conflict");
                            } else {
                                tools.insert(identity, item.clone());
                            }
                        }
                        if item["type"] == "reasoning" {
                            if self.finished_turns.contains(&key) {
                                return;
                            }
                            let id = item["id"].as_str().expect("validated item ID");
                            let state = self
                                .driver
                                .codex()
                                .reasoning_items
                                .entry((key.clone(), id.into()))
                                .or_default();
                            if state.completed {
                                return;
                            }
                            state.completed = completed;
                            let parts = item["summary"].as_array();
                            let text = parts
                                .map(|parts| {
                                    parts
                                        .iter()
                                        .filter_map(Value::as_str)
                                        .filter(|part| !part.is_empty())
                                        .collect::<Vec<_>>()
                                        .join("\n")
                                })
                                .unwrap_or_default();
                            if !text.is_empty() || (completed && state.emitted) {
                                if let Some(parts) = parts {
                                    state.parts = (0..parts.len() as u64).collect();
                                }
                                state.emitted = true;
                                self.output.push_back(ChannelEvent::Reasoning {
                                    turn_key: key,
                                    item_id: id.into(),
                                    delta: text.is_empty(),
                                    text,
                                    completed,
                                });
                            }
                        } else if item["type"] == "agentMessage" && completed {
                            if let (Some(id), Some(text)) =
                                (item["id"].as_str(), item["text"].as_str())
                            {
                                self.assistant_text(&key, id, text, false);
                            }
                        } else if let (Some(id), Some(name)) =
                            (item["id"].as_str(), item["type"].as_str())
                            && !matches!(
                                name,
                                "agentMessage"
                                    | "userMessage"
                                    | "reasoning"
                                    | "plan"
                                    | "contextCompaction"
                            )
                        {
                            self.output.push_back(ChannelEvent::ToolObserved {
                                turn_key: key,
                                item_id: id.into(),
                                name: name.into(),
                                completed,
                                payload: item.clone(),
                                duration_ms: if completed {
                                    item["durationMs"].as_u64()
                                } else {
                                    None
                                },
                            });
                        }
                    }
                    NotificationKind::Error { will_retry } => {
                        let error = &params["error"];
                        self.note_failure(
                            &key,
                            Draft::new(
                                "codex_error_notification",
                                if will_retry {
                                    Rank::Retrying
                                } else {
                                    Rank::Notified
                                },
                            )
                            .message(codex_error_text(error))
                            .hint(codex_hint(&error["codexErrorInfo"])),
                        );
                        if !will_retry {
                            self.output.push_back(ChannelEvent::Diagnostic {
                                code: "native_turn_error",
                            })
                        }
                    }
                    _ => {}
                }
            }
            CodexEvent::UserInputRequested {
                request_id,
                input,
                payload,
                ..
            } => {
                self.codex_question(&key, request_id, input, &payload.as_value()["params"]);
            }
            CodexEvent::ApprovalRequested {
                request_id,
                kind,
                payload,
                ..
            } => {
                if self.active_turn_key() != Some(key.as_str()) {
                    self.output.push_back(ChannelEvent::Unassociated {
                        payload: payload.as_value().clone(),
                    });
                    return;
                }
                let (permission_kind, permission_payload, mcp_item) =
                    if kind == ApprovalKind::McpElicitation {
                        let params = &payload.as_value()["params"];
                        let matched = self
                            .driver
                            .codex()
                            .unique_lab_mcp_item(
                                &key,
                                &params["serverName"],
                                &params["_meta"]["tool_params"],
                            )
                            .map(|(item_id, item)| {
                                (
                                    format!(
                                        "mcp__prismlab__{}",
                                        item["tool"].as_str().expect("matched tool")
                                    ),
                                    item["arguments"].clone(),
                                    Some(item_id.to_owned()),
                                )
                            });
                        if let Some(matched) = matched {
                            matched
                        } else {
                            // Do not guess an operation from the human description
                            // or treat an arbitrary MCP form as an executable grant.
                            match self
                                .driver
                                .codex()
                                .protocol
                                .respond_approval(&request_id, ApprovalDecision::Decline)
                            {
                                Ok(frame) => self.write_control(frame.into_value()),
                                Err(_) => self.fault("native_mcp_approval_unresolved"),
                            }
                            self.output.push_back(ChannelEvent::Diagnostic {
                                code: "native_mcp_approval_not_supported",
                            });
                            return;
                        }
                    } else {
                        (
                            format!("{kind:?}"),
                            payload.as_value()["params"].clone(),
                            None,
                        )
                    };
                let Some(id) = self.permission_id() else {
                    self.fault("native_request_id_exhausted");
                    return;
                };
                let tool_item_id = mcp_item.clone().or_else(|| {
                    payload.as_value()["params"]["itemId"]
                        .as_str()
                        .map(str::to_owned)
                });
                self.permissions.insert(
                    id.clone(),
                    PendingPermission::Codex {
                        id: request_id,
                        turn: key.clone(),
                        mcp_item,
                        answered: false,
                    },
                );
                self.output.push_back(ChannelEvent::PermissionRequested {
                    turn_key: key,
                    request_id: id,
                    tool_item_id,
                    kind: permission_kind,
                    payload: permission_payload,
                });
            }
            _ => {}
        }
    }
}

impl SessionChannel {
    /// Usage of `key` so far: thread-cumulative `total` minus the turn's
    /// baseline. The baseline is the total observed before this turn (an
    /// earlier turn or a resume replay), else 0 for a thread this process
    /// created, else `total - last` of the turn's first report (the total
    /// before its first request). Without a `total`, the report keeps its
    /// `last_request` scope.
    fn codex_turn_usage(&mut self, key: &str, usage: &Value) -> Value {
        let historical_without_window = self.finished_turns.contains(key)
            && !self.driver.codex().usage_windows.contains_key(key);
        let last = Tokens::read(&usage["last"]);
        let Some(total) = Tokens::read(&usage["total"]).filter(|_| !historical_without_window)
        else {
            let last = last.unwrap_or_default();
            return json!({
                "source": "upstream", "scope": "last_request", "token_coverage":"last_request", "input_includes_cache": true,
                "input_tokens": last.input, "output_tokens": last.output, "cost_usd": null, "cost_source": "unknown",
                "cache_read_input_tokens": last.cache_read,
                "cache_creation_input_tokens": last.cache_write,
            });
        };
        let fresh = self.plan.resume_native.is_none();
        let state = self.driver.codex();
        if !state.usage_windows.contains_key(key) {
            let known = state.usage_total.unwrap_or_default();
            let trusted = (known.input.is_some() && known.output.is_some())
                || (fresh && state.turns.len() == 1);
            let last = last.unwrap_or_default();
            let first = |total: Option<u64>, last: Option<u64>| {
                total
                    .zip(last)
                    .map(|(total, last)| total.saturating_sub(last))
            };
            let base = Tokens {
                input: known
                    .input
                    .or(fresh.then_some(0))
                    .or_else(|| first(total.input, last.input)),
                output: known
                    .output
                    .or(fresh.then_some(0))
                    .or_else(|| first(total.output, last.output)),
                // A `total - last` fallback covers only the latest native
                // call. It cannot prove the cache split of this whole turn.
                cache_read: known.cache_read.or(fresh.then_some(0)),
                cache_write: known.cache_write.or(fresh.then_some(0)),
            };
            state.usage_windows.insert(
                key.to_owned(),
                UsageWindow {
                    base,
                    latest: known,
                    trusted,
                    regressed: false,
                },
            );
            state.usage_latest_key = Some(key.to_owned());
        }
        let window = state
            .usage_windows
            .get_mut(key)
            .expect("usage window inserted");
        let base = window.base;
        let merged = total.or(Some(window.latest));
        let latest_window = state.usage_latest_key.as_deref() == Some(key);
        if total.regressed(base) || total.regressed(window.latest) {
            window.trusted = false;
            window.regressed = true;
        }
        // A successor may already include spend after the earlier observed
        // total. Changed historical counters make the old window ambiguous,
        // not regressed; identical repeats keep their established coverage.
        if !latest_window && merged != window.latest {
            window.trusted = false;
        }
        window.latest = merged;
        let trusted = window.trusted;
        let regressed = window.regressed;
        if latest_window {
            state.usage_total = Some(total.or(state.usage_total));
        }
        let mut report = json!({
            "source": "upstream", "scope": "turn_total", "input_includes_cache": true,
            "token_coverage":if trusted {"native_turn"} else {"unknown"},
            "input_tokens": since(total.input, base.input),
            "output_tokens": since(total.output, base.output),
            "cache_read_input_tokens": since(total.cache_read, base.cache_read),
            "cache_creation_input_tokens": since(total.cache_write, base.cache_write),
            "cost_usd": null, "cost_source": "unknown",
        });
        if regressed {
            report["token_counter_regressed"] = json!(true);
        }
        report
    }

    /// A replayed usage report of this thread that belongs to no Lab turn
    /// is a baseline only, and only before any turn of this process reported.
    fn codex_usage_baseline(&mut self, params: &Value) {
        let thread = params["threadId"].as_str();
        let ours = self
            .native
            .as_ref()
            .or(self.plan.resume_native.as_ref())
            .is_some_and(|native| Some(native.as_str()) == thread);
        let state = self.driver.codex();
        if ours && state.usage_total.is_none() {
            state.usage_total = Tokens::read(&params["tokenUsage"]["total"]);
        }
        // The context reading is display only: a replay restores the
        // session's latest one, and the last replayed report wins.
        if ours && let Some((used, window)) = codex_context(&params["tokenUsage"]) {
            self.output.push_back(ChannelEvent::ContextUsage {
                turn_key: None,
                used_tokens: Some(used),
                window_tokens: window,
            });
        }
    }
}

fn codex_compaction_completed(event: &CodexEvent) -> bool {
    match event {
        CodexEvent::Notification {
            kind: NotificationKind::ContextCompacted,
            ..
        } => true,
        CodexEvent::Notification {
            kind: NotificationKind::ItemCompleted,
            payload,
            ..
        } => payload.as_value()["params"]["item"]["type"] == "contextCompaction",
        _ => false,
    }
}

/// Codex's context fill is `last.totalTokens` (its own post-compaction
/// estimate also lands there) against `modelContextWindow`, which may be
/// null. Its TUI's "% left" subtracts a 12k baseline; Lab shows the raw ratio.
fn codex_context(token_usage: &Value) -> Option<(u64, Option<u64>)> {
    let used = super::safe_count(&token_usage["last"]["totalTokens"])?;
    let window = super::safe_count(&token_usage["modelContextWindow"]).filter(|window| *window > 0);
    Some((used, window))
}

/// `TurnError.message`, plus distinct `additionalDetails`.
fn codex_error_text(error: &Value) -> Option<String> {
    let message = error["message"].as_str().map(str::trim).unwrap_or_default();
    let details = error["additionalDetails"]
        .as_str()
        .map(str::trim)
        .unwrap_or_default();
    let text = if details.is_empty() || message.contains(details) {
        message.to_owned()
    } else if message.is_empty() {
        details.to_owned()
    } else {
        format!("{message}\n{details}")
    };
    (!text.is_empty()).then_some(text)
}

/// A failed initialize/thread request has no Lab turn. Preserve its RPC code
/// and readable native cause fields, without retaining arbitrary error data.
fn codex_startup_error_text(rpc: i64, error: &Value) -> Option<String> {
    let head = codex_error_text(error).map(|message| format!("{message} (JSON-RPC {rpc})"));
    let detail = error_text(&error["data"]);
    match (head, detail) {
        (Some(head), Some(detail)) if !head.contains(detail.as_str()) => {
            Some(format!("{head}\n{detail}"))
        }
        (head, detail) => head.or(detail),
    }
}

fn unassociated_payload(event: &CodexEvent) -> Value {
    if matches!(event, CodexEvent::UserInputRequested { .. }) {
        return json!({"type":"codex_unassociated_user_question"});
    }
    if matches!(
        event,
        CodexEvent::Notification {
            kind: NotificationKind::TokenUsageUpdated,
            ..
        }
    ) {
        // Historical usage is not owned by this Lab turn. Expose only a
        // harmless category, never the replayed usage/provider payload.
        json!({"type":"codex_unassociated_usage"})
    } else {
        event.payload().as_value().clone()
    }
}

#[cfg(test)]
mod compaction_tests {
    use super::*;

    fn ready_codex_state() -> CodexState {
        let (mut state, _) = CodexState::start().unwrap();
        state
            .protocol
            .ingest(json!({"id": 1, "result": {"userAgent": "codex-test"}}))
            .unwrap();
        state.protocol.initialized().unwrap();
        state
            .protocol
            .start_thread(RequestId::Integer(2), "D:/workspace")
            .unwrap();
        state
            .protocol
            .ingest(json!({
                "id": 2,
                "result": {"thread": {"id": "thread-1", "status": {"type": "idle"}}}
            }))
            .unwrap();
        state
    }

    #[test]
    fn codex_driver_adopts_compaction_turn_and_recovers_on_rejection() {
        // Flow 1: empty `{}` response, turn adopted from `turn/started`, context updated, completes cleanly.
        let mut state = ready_codex_state();
        let (next, id, frame) = state.prepare_compact(3).unwrap();
        assert_eq!(frame["method"], "thread/compact/start");
        assert_eq!(frame["params"]["threadId"], "thread-1");
        state.commit_compact(next, id, None);

        let accepted = state
            .protocol
            .ingest(json!({"id": 3, "result": {}}))
            .unwrap();
        let CodexEvent::CompactThreadAccepted {
            request_id, scope, ..
        } = accepted
        else {
            panic!("expected CompactThreadAccepted");
        };
        assert_eq!(
            state.on_compact_accepted(&request_id, &scope),
            Ok(CodexCompactionAccepted {
                turn_key: None,
                native_turn: None,
                completed: None,
            })
        );

        state
            .protocol
            .ingest(json!({
                "method": "turn/started",
                "params": {
                    "threadId": "thread-1",
                    "turn": {"id": "compact-1", "status": "inProgress"}
                }
            }))
            .unwrap();
        assert!(state.adopt_compaction_turn("compact-1"));
        assert!(!state.adopt_compaction_turn("foreign-turn"));

        let (ctx, done) = state.observe_compaction_notification(
            NotificationKind::ItemCompleted,
            &json!({"item": {"id": "item-1", "type": "contextCompaction"}}),
        );
        assert!(ctx.is_none() && done.is_none());

        let (ctx, done) = state.observe_compaction_notification(
            NotificationKind::TokenUsageUpdated,
            &json!({
                "tokenUsage": {
                    "last": {"totalTokens": 1500},
                    "total": {"inputTokens": 2000, "outputTokens": 500},
                    "modelContextWindow": 200000
                }
            }),
        );
        assert!(matches!(
            ctx,
            Some(ChannelEvent::ContextUsage {
                turn_key: None,
                used_tokens: Some(1500),
                window_tokens: Some(200000)
            })
        ));
        assert!(done.is_none());

        state
            .protocol
            .ingest(json!({
                "method": "turn/completed",
                "params": {
                    "threadId": "thread-1",
                    "turn": {"id": "compact-1", "status": "completed"}
                }
            }))
            .unwrap();
        let (_, done) = state.observe_compaction_notification(
            NotificationKind::TurnCompleted(TurnOutcome::Completed),
            &json!({"turn": {"id": "compact-1", "status": "completed"}}),
        );
        assert_eq!(done, Some((None, Ok(()))));
        assert!(state.compaction.is_none());

        // Flow 2: out-of-order completion before response still settles on CompactThreadAccepted
        // and preserves the user-initiated `/compact` turn_key.
        let (next, id, _) = state.prepare_compact(4).unwrap();
        state.commit_compact(next, id, Some("turn-compact".into()));
        state
            .protocol
            .ingest(json!({
                "method": "turn/started",
                "params": {
                    "threadId": "thread-1",
                    "turn": {"id": "compact-2", "status": "inProgress"}
                }
            }))
            .unwrap();
        assert!(state.adopt_compaction_turn("compact-2"));
        state
            .protocol
            .ingest(json!({
                "method": "thread/compacted",
                "params": {"threadId": "thread-1", "turnId": "compact-2"}
            }))
            .unwrap();
        state.observe_compaction_notification(NotificationKind::ContextCompacted, &json!({}));
        state
            .protocol
            .ingest(json!({
                "method": "turn/completed",
                "params": {
                    "threadId": "thread-1",
                    "turn": {"id": "compact-2", "status": "completed"}
                }
            }))
            .unwrap();
        let (_, early_done) = state.observe_compaction_notification(
            NotificationKind::TurnCompleted(TurnOutcome::Completed),
            &json!({"turn": {"id": "compact-2", "status": "completed"}}),
        );
        assert!(early_done.is_none(), "waits for CompactThreadAccepted");
        let accepted = state
            .protocol
            .ingest(json!({"id": 4, "result": {}}))
            .unwrap();
        let CodexEvent::CompactThreadAccepted {
            request_id, scope, ..
        } = accepted
        else {
            panic!("expected CompactThreadAccepted");
        };
        assert_eq!(
            state.on_compact_accepted(&request_id, &scope),
            Ok(CodexCompactionAccepted {
                turn_key: Some("turn-compact".into()),
                native_turn: Some("compact-2".into()),
                completed: Some(Ok(())),
            })
        );

        // Flow 3: JSON-RPC rejection returns reason without breaking subsequent turns.
        let (next, id, _) = state.prepare_compact(5).unwrap();
        state.commit_compact(next, id.clone(), Some("turn-fail".into()));
        let rejected = state
            .protocol
            .ingest(json!({
                "id": 5,
                "error": {"code": -32600, "message": "thread too short"}
            }))
            .unwrap();
        let CodexEvent::RequestFailed {
            request_id,
            operation: ClientRequestKind::CompactThread,
            payload,
            ..
        } = rejected
        else {
            panic!("expected CompactThread RequestFailed");
        };
        let (turn_key, reason) = state
            .on_compact_rejected(&request_id, &payload.as_value()["error"])
            .unwrap();
        assert_eq!(turn_key.as_deref(), Some("turn-fail"));
        assert_eq!(reason, "thread too short");
        assert!(state.compaction.is_none());
        assert!(
            state
                .protocol
                .start_turn(RequestId::Integer(6), "continue")
                .is_ok()
        );
    }

    #[test]
    fn start_uses_native_codex_originator_instead_of_custom_prismlab_user_agent() {
        let (_, frame) = CodexState::start().expect("codex initialize frame");
        assert_eq!(frame["method"], "initialize");
        assert_eq!(frame["params"]["clientInfo"]["name"], "codex_cli_rs");
        assert!(frame["params"]["clientInfo"]["title"].is_null());
    }
}
