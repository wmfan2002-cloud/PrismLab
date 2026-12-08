//! Claude Code stream-json driver: control requests and NDJSON session frames.

use std::collections::{BTreeMap, BTreeSet};

use prismlab_domain::NativeSessionId;
use prismlab_runtime::claude::{
    ClaudeCodec, ClaudeEvent, ControlOperation, NativeOutcome, PermissionDecision,
};
use serde_json::{Value, json};

use super::{
    Driver, PendingPermission, SessionChannel,
    turn_error::{Draft, Rank, claude_category},
};
use crate::{
    ChannelError, ChannelEvent, ChannelPermissionDecision, ChannelTurnOutcome,
    NativeBackgroundStatus, NativeBackgroundTaskUpdate, NativeBackgroundUpdate, NativeControlMode,
    NativeModelReport,
};

const BACKGROUND_TASK_LIMIT: usize = 1024;

#[derive(Clone, PartialEq, Eq)]
enum LiveControlKind {
    Model(Option<String>),
    Effort(String),
    Flag(&'static str),
    PermissionMode,
}

struct ClaudeCompaction {
    /// True when triggered via `SessionChannel::compact()` (`/compact` turn).
    maintenance: bool,
    started: bool,
    succeeded: bool,
    failed: Option<String>,
    /// Deduplicates `compact_boundary` and `compact_result: "success"` during
    /// passive (auto) compaction cycles.
    emitted: bool,
}

/// Active `/compact` maintenance turns are only permitted for Claude Automatic
/// launches; Fine and SummaryOnly launches pass `--bare` /
/// `--disable-slash-commands` / `--permission-prompt-tool` / `--disallowedTools`.
pub(super) fn is_automatic_launch(arguments: &[std::ffi::OsString]) -> bool {
    const RESTRICTED_FLAGS: &[&str] = &[
        "--disable-slash-commands",
        "--bare",
        "--permission-prompt-tool",
        "--disallowedTools",
    ];
    !arguments.iter().any(|arg| {
        arg.to_str().is_some_and(|text| {
            RESTRICTED_FLAGS.iter().any(|flag| {
                text == *flag
                    || text
                        .strip_prefix(flag)
                        .is_some_and(|tail| tail.starts_with('='))
            })
        })
    })
}

pub(super) fn is_bypass_permissions_launch(arguments: &[std::ffi::OsString]) -> bool {
    arguments.iter().any(|arg| {
        arg.to_str().is_some_and(|text| {
            text == "--dangerously-skip-permissions"
                || text == "--permission-mode=bypassPermissions"
        })
    }) || arguments
        .windows(2)
        .any(|pair| pair[0] == "--permission-mode" && pair[1] == "bypassPermissions")
}

fn is_claude_compaction_frame(frame: &Value) -> bool {
    if frame["type"] != "system" {
        return false;
    }
    match frame["subtype"].as_str() {
        Some("compact_boundary") => true,
        Some("status") => {
            frame["status"] == "compacting"
                || matches!(frame["compact_result"].as_str(), Some("success" | "failed"))
        }
        _ => false,
    }
}

pub(super) struct ClaudeState {
    codec: ClaudeCodec,
    init_seen: bool,
    control_ready: bool,
    /// Tool results are bound by native tool-use identity, never by whatever
    /// Lab turn happens to be active when the result arrives.
    tools: BTreeMap<String, (String, String)>,
    /// Block identities and completion facts only; reasoning text belongs to
    /// the bounded collaboration projection, not a second host-side cache.
    thinking: BTreeMap<String, ThinkingMessage>,
    /// `model` of the `system/init` frame, or updated by live `set_model`.
    model: Option<String>,
    /// True once a live `set_model` succeeded, so a delayed `system/init` frame
    /// does not overwrite the live-selected model.
    live_model_applied: bool,
    /// Initial `--effort` or live `apply_flag_settings` effort level.
    reasoning_effort: Option<String>,
    /// Queued live updates submitted during an active turn; flushed before next user input.
    pending_model: Option<Option<String>>,
    pending_effort: Option<String>,
    pending_flags: BTreeMap<&'static str, bool>,
    /// In-flight live `set_model` / `apply_flag_settings` control request IDs.
    live_controls: BTreeMap<String, LiveControlKind>,
    /// Usage of the latest root model call (stream `message_start` merged
    /// with its `message_delta` frames); child calls are filtered upstream.
    context_call: Option<ContextCall>,
    /// The context window a result frame's `modelUsage` reported, keyed by
    /// the model it was reported for. Never a Lab default.
    context_window: Option<(String, u64)>,
    /// Task lifecycle pushes are native background-work evidence, independent
    /// of a model turn. An unknown/malformed lifecycle can never imply idle.
    background_tasks: BTreeSet<String>,
    /// Settled native IDs cannot become running again through delayed pushes.
    background_terminal: BTreeMap<String, NativeBackgroundStatus>,
    background_protocol_seen: bool,
    background_incomplete: bool,
    /// Active maintenance `/compact` or passive auto-compaction observation.
    compaction: Option<ClaudeCompaction>,
    /// Native slash commands observed from `initialize`, `system/init`, or `commands_changed`.
    native_commands: Vec<crate::NativeSlashCommand>,
}

impl ClaudeState {
    pub(super) fn permission_mode_update_pending(&self) -> bool {
        self.live_controls
            .values()
            .any(|kind| matches!(kind, LiveControlKind::PermissionMode))
    }
}

/// Token counters of one root model call, exactly as streamed. The context
/// fill is the call's whole prompt plus its output (as Codex, Pi and ACP
/// report it); Claude's own status line counts the prompt only.
#[derive(Default)]
struct ContextCall {
    model: Option<String>,
    input: Option<u64>,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
    output: Option<u64>,
}

impl ContextCall {
    fn merge(&mut self, usage: &Value) {
        for (field, name) in [
            (&mut self.input, "input_tokens"),
            (&mut self.cache_read, "cache_read_input_tokens"),
            (&mut self.cache_write, "cache_creation_input_tokens"),
            (&mut self.output, "output_tokens"),
        ] {
            if let Some(count) = super::safe_count(&usage[name]) {
                *field = Some(count);
            }
        }
    }

    /// Unknown without the uncached input count; absent cache or output
    /// counters add nothing.
    fn used(&self) -> Option<u64> {
        [self.cache_read, self.cache_write, self.output]
            .into_iter()
            .try_fold(self.input?, |sum, count| {
                sum.checked_add(count.unwrap_or(0))
            })
            .filter(|sum| *sum <= 9_007_199_254_740_991)
    }
}

#[derive(Default)]
struct ThinkingMessage {
    items: Vec<ThinkingItem>,
    streams: BTreeMap<u64, usize>,
    packets: BTreeSet<String>,
    anonymous_snapshots: BTreeMap<usize, usize>,
    anonymous_complete: bool,
}

#[derive(Default)]
struct ThinkingItem {
    stream_index: Option<u64>,
    snapshot_seen: bool,
    emitted: bool,
    completed: bool,
}

impl ThinkingMessage {
    fn stream_item(&mut self, index: u64) -> usize {
        if let Some(item) = self.streams.get(&index) {
            return *item;
        }
        // A complete packet can precede a replayed partial stream. Pair by
        // native plaintext-block order, never by the content of the thought.
        let item = self
            .items
            .iter()
            .position(|item| item.stream_index.is_none())
            .unwrap_or_else(|| {
                self.items.push(ThinkingItem::default());
                self.items.len() - 1
            });
        self.items[item].stream_index = Some(index);
        self.streams.insert(index, item);
        item
    }

    fn snapshot_item(&mut self, ordinal: usize, packet: bool, whole: bool) -> usize {
        if whole {
            while self.items.len() <= ordinal {
                self.items.push(ThinkingItem::default());
            }
            self.items[ordinal].snapshot_seen = true;
            return ordinal;
        }
        // Claude may send one assistant packet for each completed block.
        // Its content[0] is not event.index, especially after redacted blocks.
        let pending = self.items.iter().position(|item| !item.snapshot_seen);
        if !packet
            && pending.is_none()
            && let Some(item) = self.anonymous_snapshots.get(&ordinal)
        {
            return *item;
        }
        let item = pending.unwrap_or_else(|| {
            self.items.push(ThinkingItem::default());
            self.items.len() - 1
        });
        self.items[item].snapshot_seen = true;
        if !packet {
            self.anonymous_snapshots.insert(ordinal, item);
        }
        item
    }
}

impl ClaudeState {
    pub(super) fn start(
        native_session: &NativeSessionId,
        initial_effort: Option<String>,
    ) -> Result<(Self, Value), ChannelError> {
        let mut codec =
            ClaudeCodec::new(native_session.clone()).map_err(|_| ChannelError::InvalidLaunch)?;
        let frame = codec
            .initialize("lab-initialize")
            .map_err(|_| ChannelError::Protocol)?
            .into_value();
        Ok((
            Self {
                codec,
                init_seen: false,
                control_ready: false,
                tools: BTreeMap::new(),
                thinking: BTreeMap::new(),
                model: None,
                live_model_applied: false,
                reasoning_effort: initial_effort,
                pending_model: None,
                pending_effort: None,
                pending_flags: BTreeMap::new(),
                live_controls: BTreeMap::new(),
                context_call: None,
                context_window: None,
                background_tasks: BTreeSet::new(),
                background_terminal: BTreeMap::new(),
                background_protocol_seen: false,
                background_incomplete: false,
                compaction: None,
                native_commands: Vec::new(),
            },
            frame,
        ))
    }

    /// Claude reports no provider identity in `system/init`.
    pub(super) fn native_model(&self) -> Option<NativeModelReport> {
        self.init_seen.then(|| NativeModelReport {
            reasoning_effort: self.reasoning_effort.clone(),
            model: self.model.clone(),
            provider: None,
        })
    }

    pub(super) fn clear_compaction(&mut self) {
        self.compaction = None;
    }

    pub(super) fn is_maintenance_compacting(&self) -> bool {
        self.compaction
            .as_ref()
            .is_some_and(|compaction| compaction.maintenance)
    }

    fn prepare_compact(&self, uuid: &str) -> Result<(ClaudeCodec, Value), ChannelError> {
        if !self.control_ready {
            return Err(ChannelError::NotReady);
        }
        if self.is_maintenance_compacting() {
            return Err(ChannelError::TurnActive);
        }
        let mut next = self.codec.clone();
        let frame = next
            .compact_input(uuid)
            .map_err(|_| ChannelError::Protocol)?
            .into_value();
        Ok((next, frame))
    }

    fn commit_compact(&mut self, next: ClaudeCodec) {
        self.codec = next;
        self.thinking.clear();
        self.context_call = None;
        self.compaction = Some(ClaudeCompaction {
            maintenance: true,
            started: false,
            succeeded: false,
            failed: None,
            emitted: false,
        });
    }

    fn cached_context_window(&self) -> Option<u64> {
        let model = self
            .context_call
            .as_ref()
            .and_then(|call| call.model.as_deref())
            .or(self.model.as_deref());
        match (&self.context_window, model) {
            (Some((reported, window)), Some(model)) if reported == model => Some(*window),
            (Some((_, window)), None) => Some(*window),
            _ => None,
        }
    }

    fn handle_compaction_frame(
        &mut self,
        frame: &Value,
        active_turn_key: Option<&str>,
    ) -> Vec<ChannelEvent> {
        let mut events = Vec::new();
        let maintenance = self.is_maintenance_compacting();
        let turn_key = if maintenance {
            None
        } else {
            active_turn_key.map(str::to_owned)
        };
        match frame["subtype"].as_str() {
            Some("status") if frame["status"] == "compacting" => {
                if let Some(compaction) = &mut self.compaction {
                    compaction.started = true;
                    if !compaction.maintenance {
                        compaction.succeeded = false;
                        compaction.failed = None;
                        compaction.emitted = false;
                    }
                } else {
                    self.compaction = Some(ClaudeCompaction {
                        maintenance: false,
                        started: true,
                        succeeded: false,
                        failed: None,
                        emitted: false,
                    });
                }
                events.push(ChannelEvent::Diagnostic {
                    code: "claude_context_compacting",
                });
            }
            Some("compact_boundary") => {
                let post_tokens = super::safe_count(&frame["compact_metadata"]["post_tokens"]);
                let window_tokens = self.cached_context_window();
                if maintenance {
                    if let Some(compaction) = &mut self.compaction {
                        compaction.succeeded = true;
                    }
                } else {
                    let already_emitted = self
                        .compaction
                        .as_ref()
                        .is_some_and(|compaction| compaction.emitted);
                    let entry = self.compaction.get_or_insert(ClaudeCompaction {
                        maintenance: false,
                        started: true,
                        succeeded: false,
                        failed: None,
                        emitted: false,
                    });
                    entry.succeeded = true;
                    if !already_emitted {
                        entry.emitted = true;
                        events.push(ChannelEvent::ContextCompacted {
                            turn_key: turn_key.clone(),
                        });
                    }
                }
                if let Some(used_tokens) = post_tokens {
                    events.push(ChannelEvent::ContextUsage {
                        turn_key,
                        used_tokens: Some(used_tokens),
                        window_tokens,
                    });
                }
            }
            Some("status") if frame["compact_result"] == "success" => {
                if maintenance {
                    if let Some(compaction) = &mut self.compaction {
                        compaction.succeeded = true;
                    }
                } else {
                    let already_emitted = self
                        .compaction
                        .as_ref()
                        .is_some_and(|compaction| compaction.emitted);
                    let entry = self.compaction.get_or_insert(ClaudeCompaction {
                        maintenance: false,
                        started: true,
                        succeeded: false,
                        failed: None,
                        emitted: false,
                    });
                    entry.succeeded = true;
                    if !already_emitted {
                        entry.emitted = true;
                        events.push(ChannelEvent::ContextCompacted { turn_key });
                    }
                }
            }
            Some("status") if frame["compact_result"] == "failed" => {
                let reason = frame["compact_error"]
                    .as_str()
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .unwrap_or("Claude 上下文压缩失败")
                    .to_owned();
                if maintenance {
                    if let Some(compaction) = &mut self.compaction {
                        compaction.failed = Some(reason);
                    }
                } else {
                    self.compaction = None;
                    events.push(ChannelEvent::CompactionFailed {
                        reason: super::sanitize_compaction_reason(&reason),
                    });
                }
            }
            _ => {}
        }
        events
    }

    fn finish_maintenance_compact(
        &mut self,
        outcome: NativeOutcome,
        frame: &Value,
    ) -> Result<(), String> {
        let Some(compaction) = self.compaction.take() else {
            return Err("Claude 上下文压缩状态丢失".into());
        };
        let refused = ["stop_reason", "stopReason"]
            .iter()
            .any(|field| frame[*field] == "refusal");
        if let Some(reason) = compaction.failed {
            return Err(reason);
        }
        if outcome == NativeOutcome::Failure || refused {
            return Err(claude_result_text(frame).unwrap_or_else(|| "Claude 上下文压缩失败".into()));
        }
        if compaction.succeeded {
            return Ok(());
        }
        let detail = claude_result_text(frame);
        Err(match detail {
            Some(text) => format!("Claude 未确认上下文压缩完成：{text}"),
            None => {
                "Claude 未返回压缩完成信号（可能上下文过短或当前版本不支持 /compact 帧）".into()
            }
        })
    }

    pub(super) fn background_work(&self) -> Option<bool> {
        if !self.background_tasks.is_empty() {
            Some(true)
        } else if self.background_protocol_seen && !self.background_incomplete {
            Some(false)
        } else {
            None
        }
    }

    fn background_update(&mut self, frame: &Value) -> NativeBackgroundUpdate {
        let kind = frame["subtype"].as_str();
        let Some(id) = background_identifier(&frame["task_id"]) else {
            self.background_incomplete = true;
            return NativeBackgroundUpdate {
                task: None,
                incomplete: true,
            };
        };
        let status = if let Some(status) = self.background_terminal.get(&id) {
            *status
        } else {
            match kind {
                Some("task_started" | "task_progress") => {
                    self.background_protocol_seen = true;
                    if self.background_tasks.contains(&id)
                        || self.background_tasks.len() + self.background_terminal.len()
                            < BACKGROUND_TASK_LIMIT
                    {
                        self.background_tasks.insert(id.clone());
                    } else {
                        self.background_incomplete = true;
                    }
                    NativeBackgroundStatus::Running
                }
                Some("task_notification")
                    if matches!(
                        frame["status"].as_str(),
                        Some("completed" | "failed" | "stopped")
                    ) =>
                {
                    self.background_tasks.remove(&id);
                    let status = match frame["status"].as_str() {
                        Some("completed") => NativeBackgroundStatus::Completed,
                        Some("failed") => NativeBackgroundStatus::Failed,
                        _ => NativeBackgroundStatus::Stopped,
                    };
                    if self.background_tasks.len() + self.background_terminal.len()
                        < BACKGROUND_TASK_LIMIT
                    {
                        self.background_terminal.insert(id.clone(), status);
                    } else {
                        self.background_incomplete = true;
                    }
                    status
                }
                _ => {
                    self.background_incomplete = true;
                    NativeBackgroundStatus::Unknown
                }
            }
        };
        NativeBackgroundUpdate {
            task: Some(NativeBackgroundTaskUpdate {
                native_task_id: id,
                status,
                task_type: background_identifier(&frame["task_type"]),
                tool_use_id: background_identifier(&frame["tool_use_id"]),
                started: kind == Some("task_started") && status == NativeBackgroundStatus::Running,
            }),
            incomplete: self.background_incomplete,
        }
    }
}

fn background_identifier(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|id| {
            !id.is_empty()
                && id.len() <= 256
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"_-.:".contains(&byte))
        })
        .map(str::to_owned)
}

impl SessionChannel {
    pub(super) fn claude_apply_runtime_settings(
        &mut self,
        update: &crate::RuntimeSettingsUpdate,
    ) -> Result<crate::LiveSettingsOutcome, ChannelError> {
        if self.poisoned || !self.ready || !self.driver.claude().control_ready {
            return Err(ChannelError::NotReady);
        }
        // Validate all fields before mutating pending state or sending any JSON frame.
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
            outcome.model = Some(if active {
                crate::LiveSettingStatus::NextTurn
            } else {
                crate::LiveSettingStatus::AppliedNow
            });
            Some(update.model.clone())
        } else {
            None
        };

        let desired_effort = if update.reasoning_effort_changed {
            match update.reasoning_effort.clone() {
                Some(effort) => {
                    outcome.reasoning_effort = Some(if active {
                        crate::LiveSettingStatus::NextTurn
                    } else {
                        crate::LiveSettingStatus::AppliedNow
                    });
                    Some(effort)
                }
                None => {
                    // Claude CLI `@9772544`: `apply_flag_settings` cannot clear `effortLevel`
                    // once explicitly set, so clearing back to native default requires restart.
                    outcome.reasoning_effort = Some(crate::LiveSettingStatus::RequiresRestart);
                    None
                }
            }
        } else {
            None
        };

        let mut desired_flags: Vec<(&'static str, bool)> = Vec::new();
        for (key, changed, value, default, status) in [
            (
                "fastMode",
                update.fast_mode_changed,
                update.fast_mode,
                update.fallback_default_fast_mode,
                &mut outcome.fast_mode,
            ),
            (
                "ultracode",
                update.ultracode_changed,
                update.ultracode,
                update.fallback_default_ultracode,
                &mut outcome.ultracode,
            ),
        ] {
            if !changed {
                continue;
            }
            if let Some(value) = value.or(default) {
                *status = Some(if active {
                    crate::LiveSettingStatus::NextTurn
                } else {
                    crate::LiveSettingStatus::AppliedNow
                });
                desired_flags.push((key, value));
            } else {
                *status = Some(crate::LiveSettingStatus::RequiresRestart);
            }
        }

        if active {
            let state = self.driver.claude();
            if let Some(model) = desired_model {
                state.pending_model = Some(model);
            }
            if update.reasoning_effort_changed {
                state.pending_effort = desired_effort;
            }
            for (key, changed, value, default) in [
                (
                    "fastMode",
                    update.fast_mode_changed,
                    update.fast_mode,
                    update.fallback_default_fast_mode,
                ),
                (
                    "ultracode",
                    update.ultracode_changed,
                    update.ultracode,
                    update.fallback_default_ultracode,
                ),
            ] {
                if !changed {
                    continue;
                }
                if let Some(value) = value.or(default) {
                    state.pending_flags.insert(key, value);
                } else {
                    state.pending_flags.remove(key);
                }
            }
            return Ok(outcome);
        }

        // Idle: clear pending state for changed categories, then send frames sequentially.
        // If any send fails mid-sequence, clear remaining pending_* and mark remaining
        // categories as RequiresRestart instead of returning Err after partial writes.
        {
            let state = self.driver.claude();
            if update.model_changed {
                state.pending_model = None;
            }
            if update.reasoning_effort_changed {
                state.pending_effort = None;
            }
            if update.fast_mode_changed {
                state.pending_flags.remove("fastMode");
            }
            if update.ultracode_changed {
                state.pending_flags.remove("ultracode");
            }
        }

        let mut failed = false;
        if let Some(model) = desired_model
            && self.claude_send_set_model(model).is_err()
        {
            failed = true;
            outcome.model = Some(crate::LiveSettingStatus::RequiresRestart);
        }
        if let Some(effort) = desired_effort
            && (failed || self.claude_send_apply_effort(effort).is_err())
        {
            failed = true;
            outcome.reasoning_effort = Some(crate::LiveSettingStatus::RequiresRestart);
        }
        for (key, value) in desired_flags {
            if failed || self.claude_send_apply_flag(key, value).is_err() {
                failed = true;
                match key {
                    "fastMode" => {
                        outcome.fast_mode = Some(crate::LiveSettingStatus::RequiresRestart)
                    }
                    "ultracode" => {
                        outcome.ultracode = Some(crate::LiveSettingStatus::RequiresRestart)
                    }
                    _ => {}
                }
            }
        }
        if failed {
            let state = self.driver.claude();
            state.pending_model = None;
            state.pending_effort = None;
            state.pending_flags.clear();
            if outcome.reason.is_none() {
                outcome.reason = Some("claude_live_setting_write_failed".into());
            }
        }
        Ok(outcome)
    }

    pub(super) fn claude_live_settings_pending(&self) -> bool {
        let state = match &self.driver {
            Driver::Claude(state) => state,
            _ => return false,
        };
        state
            .live_controls
            .values()
            .any(|kind| !matches!(kind, LiveControlKind::PermissionMode))
            || (self.is_ready()
                && state.control_ready
                && self.active.is_none()
                && !self.compacting
                && (state.pending_model.is_some()
                    || state.pending_effort.is_some()
                    || !state.pending_flags.is_empty()))
    }

    pub(super) fn claude_fail_pending_live_settings(&mut self) {
        let state = self.driver.claude();
        let mut categories = BTreeSet::new();
        let timed_out: Vec<String> = state
            .live_controls
            .iter()
            .filter_map(|(id, kind)| {
                (!matches!(kind, LiveControlKind::PermissionMode)).then_some(id.clone())
            })
            .collect();
        for id in timed_out {
            if let Some(kind) = state.live_controls.remove(&id) {
                match kind {
                    LiveControlKind::Model(_) => {
                        categories.insert("model".to_owned());
                    }
                    LiveControlKind::Effort(_) => {
                        categories.insert("reasoning_effort".to_owned());
                    }
                    LiveControlKind::Flag("fastMode") => {
                        categories.insert("fast_mode".to_owned());
                    }
                    LiveControlKind::Flag(_) => {
                        categories.insert("ultracode".to_owned());
                    }
                    LiveControlKind::PermissionMode => {}
                }
            }
        }
        if state.pending_model.take().is_some() {
            categories.insert("model".to_owned());
        }
        if state.pending_effort.take().is_some() {
            categories.insert("reasoning_effort".to_owned());
        }
        for (key, _) in std::mem::take(&mut state.pending_flags) {
            if key == "fastMode" {
                categories.insert("fast_mode".to_owned());
            } else {
                categories.insert("ultracode".to_owned());
            }
        }
        if !categories.is_empty() {
            self.diagnostic("claude_live_setting_timeout");
            self.output.push_back(ChannelEvent::LiveSettingRejected {
                categories: categories.into_iter().collect(),
                reason: Some("live_setting_ack_timeout".into()),
            });
        }
    }

    pub(super) fn claude_flush_pending_settings(&mut self) {
        if !self.is_ready()
            || !self.driver.claude().control_ready
            || self.active.is_some()
            || self.compacting
        {
            return;
        }
        if let Some(target) = self.driver.claude().pending_model.take()
            && self.claude_send_set_model(target).is_err()
        {
            self.diagnostic("claude_live_setting_write_failed");
            self.output.push_back(ChannelEvent::LiveSettingRejected {
                categories: vec!["model".to_owned()],
                reason: Some("claude_live_setting_write_failed".into()),
            });
        }
        if let Some(level) = self.driver.claude().pending_effort.take()
            && self.claude_send_apply_effort(level).is_err()
        {
            self.diagnostic("claude_live_setting_write_failed");
            self.output.push_back(ChannelEvent::LiveSettingRejected {
                categories: vec!["reasoning_effort".to_owned()],
                reason: Some("claude_live_setting_write_failed".into()),
            });
        }
        let flags = std::mem::take(&mut self.driver.claude().pending_flags);
        for (key, value) in flags {
            if self.claude_send_apply_flag(key, value).is_err() {
                self.diagnostic("claude_live_setting_write_failed");
                self.output.push_back(ChannelEvent::LiveSettingRejected {
                    categories: vec![if key == "fastMode" {
                        "fast_mode".to_owned()
                    } else {
                        "ultracode".to_owned()
                    }],
                    reason: Some("claude_live_setting_write_failed".into()),
                });
            }
        }
    }

    fn claude_send_apply_flag(
        &mut self,
        key: &'static str,
        value: bool,
    ) -> Result<(), ChannelError> {
        let req_num = self.request_id()?;
        let id = format!("lab-live-{req_num}");
        let mut next = self.driver.claude().codec.clone();
        let settings = Value::Object([(key.into(), Value::Bool(value))].into_iter().collect());
        let frame = next
            .apply_flag_settings(&id, settings)
            .map_err(|_| ChannelError::Protocol)?
            .into_value();
        self.process.send_json(&frame)?;
        let state = self.driver.claude();
        state.codec = next;
        state.live_controls.insert(id, LiveControlKind::Flag(key));
        Ok(())
    }

    fn claude_send_set_model(&mut self, target: Option<String>) -> Result<(), ChannelError> {
        let req_num = self.request_id()?;
        let id = format!("lab-live-{req_num}");
        let mut next = self.driver.claude().codec.clone();
        let model_arg = target.as_deref().unwrap_or("default");
        let frame = next
            .set_model(&id, model_arg)
            .map_err(|_| ChannelError::Protocol)?
            .into_value();
        self.process.send_json(&frame)?;
        let state = self.driver.claude();
        state.codec = next;
        state
            .live_controls
            .insert(id, LiveControlKind::Model(target));
        Ok(())
    }

    fn claude_send_permission_mode(&mut self, mode: &str) -> Result<(), ChannelError> {
        let req_num = self.request_id()?;
        let id = format!("lab-live-{req_num}");
        let mut next = self.driver.claude().codec.clone();
        let frame = next
            .set_permission_mode(&id, mode)
            .map_err(|_| ChannelError::Protocol)?
            .into_value();
        self.process.send_json(&frame)?;
        let state = self.driver.claude();
        state.codec = next;
        state
            .live_controls
            .insert(id, LiveControlKind::PermissionMode);
        Ok(())
    }

    pub(super) fn claude_update_control_mode(
        &mut self,
        mode: NativeControlMode,
    ) -> Result<(), ChannelError> {
        let permission_mode = match mode {
            NativeControlMode::Automatic => "bypassPermissions",
            NativeControlMode::Fine => "default",
            NativeControlMode::SummaryOnly => return Err(ChannelError::Unsupported),
        };
        self.claude_send_permission_mode(permission_mode)
    }

    fn claude_send_apply_effort(&mut self, level: String) -> Result<(), ChannelError> {
        let req_num = self.request_id()?;
        let id = format!("lab-live-{req_num}");
        let mut next = self.driver.claude().codec.clone();
        let frame = next
            .apply_flag_settings(&id, json!({"effortLevel": level}))
            .map_err(|_| ChannelError::Protocol)?
            .into_value();
        self.process.send_json(&frame)?;
        let state = self.driver.claude();
        state.codec = next;
        state
            .live_controls
            .insert(id, LiveControlKind::Effort(level));
        Ok(())
    }

    pub(super) fn claude_send_turn(&mut self, text: &str) -> Result<u64, ChannelError> {
        let pending_model = self.driver.claude().pending_model.take();
        if let Some(target) = pending_model {
            self.claude_send_set_model(target)?;
        }
        let pending_effort = self.driver.claude().pending_effort.take();
        if let Some(level) = pending_effort {
            self.claude_send_apply_effort(level)?;
        }
        let flags = std::mem::take(&mut self.driver.claude().pending_flags);
        for (key, value) in flags {
            self.claude_send_apply_flag(key, value)?;
        }
        let first = !self.driver.claude().codec.has_input();
        let mut next = self.driver.claude().codec.clone();
        let uuid = input_uuid()?;
        let frame = if first {
            next.user_input(&uuid, text)
        } else {
            next.next_user_input(&uuid, text)
        }
        .map_err(|_| ChannelError::Protocol)?
        .into_value();
        let write = self.process.send_json(&frame)?.get();
        let state = self.driver.claude();
        state.codec = next;
        state.thinking.clear();
        // A new turn reports only its own model calls and compaction cycle.
        state.context_call = None;
        state.compaction = None;
        Ok(write)
    }

    pub(super) fn claude_compact(&mut self) -> Result<u64, ChannelError> {
        if !is_automatic_launch(&self.plan.arguments) {
            return Err(ChannelError::Unsupported);
        }
        let uuid = input_uuid()?;
        let (next, frame) = self.driver.claude().prepare_compact(&uuid)?;
        let write = self.process.send_json(&frame)?.get();
        self.driver.claude().commit_compact(next);
        Ok(write)
    }

    pub(super) fn claude_interrupt(&mut self, request_id: i64) -> Result<u64, ChannelError> {
        let mut next = self.driver.claude().codec.clone();
        let frame = next
            .interrupt(&format!("lab-interrupt-{request_id}"))
            .map_err(|_| ChannelError::Protocol)?
            .into_value();
        let write = self.process.send_json(&frame)?.get();
        self.driver.claude().codec = next;
        Ok(write)
    }

    pub(super) fn claude_answer(
        &mut self,
        request_id: &str,
        decision: ChannelPermissionDecision,
        reason: Option<&str>,
    ) -> Result<u64, ChannelError> {
        let (Driver::Claude(state), Some(PendingPermission::Claude { id, turn, .. })) =
            (&self.driver, self.permissions.get(request_id))
        else {
            return Err(ChannelError::UnknownPermission);
        };
        let mut next = state.codec.clone();
        let choice = match decision {
            ChannelPermissionDecision::AllowOnce => PermissionDecision::AllowOriginalInput,
            ChannelPermissionDecision::Deny => PermissionDecision::Deny {
                message: reason
                    .filter(|reason| !reason.trim().is_empty())
                    .unwrap_or("The user or Lab policy declined this action.")
                    .into(),
                interrupt: false,
            },
        };
        let frame = next
            .respond_permission(id, choice)
            .map_err(|_| ChannelError::Protocol)?
            .into_value();
        let turn = turn.clone();
        let write = self.send_permission_reply(request_id, &turn, &frame)?;
        self.driver.claude().codec = next;
        Ok(write)
    }

    pub(super) fn claude_frame(&mut self, frame: Value) {
        if frame["type"] == "rate_limit_event" {
            if self.native_announced
                && !self.poisoned
                && let Some(native_session) = self
                    .native
                    .clone()
                    .filter(|session| frame["session_id"].as_str() == Some(session.as_str()))
                && let Some(update) = super::quota::claude(&frame)
            {
                self.output.push_back(ChannelEvent::NativeQuotaUpdated {
                    native_session,
                    update,
                });
            }
            return;
        }
        if frame["type"] == "system"
            && matches!(
                frame["subtype"].as_str(),
                Some("task_started" | "task_progress" | "task_notification")
            )
        {
            // The turn codec intentionally withholds unassociated prose after
            // a result. These public lifecycle pushes are session facts and
            // still need observing then; require the confirmed native identity.
            if let Some(native_session) = self
                .native
                .clone()
                .filter(|session| frame["session_id"].as_str() == Some(session.as_str()))
            {
                let update = self.driver.claude().background_update(&frame);
                self.output
                    .push_back(ChannelEvent::NativeBackgroundUpdated {
                        native_session,
                        update,
                    });
            } else {
                self.output.push_back(ChannelEvent::Diagnostic {
                    code: "native_background_unassociated",
                });
            }
            return;
        }
        if frame["type"] == "system" && frame["subtype"] == "commands_changed" {
            if self.native.as_ref().is_none_or(|session| {
                frame
                    .get("session_id")
                    .and_then(Value::as_str)
                    .is_none_or(|seen| seen == session.as_str())
            }) {
                let commands = parse_claude_command_rows(&frame["commands"], &BTreeSet::new());
                self.driver.claude().native_commands = commands.clone();
                self.output
                    .push_back(ChannelEvent::NativeCommandsUpdated { commands });
            }
            return;
        }
        if is_claude_compaction_frame(&frame) {
            let expected = self.native.as_ref().or_else(|| {
                self.compacting.then_some(match &self.plan.runtime {
                    crate::ChannelRuntime::Claude { native_session } => native_session,
                    _ => unreachable!(),
                })
            });
            if expected
                .is_some_and(|session| frame["session_id"].as_str() == Some(session.as_str()))
            {
                let active_key = self.active_turn_key().map(str::to_owned);
                let events = self
                    .driver
                    .claude()
                    .handle_compaction_frame(&frame, active_key.as_deref());
                self.output.extend(events);
            } else {
                self.diagnostic("native_context_compaction_unassociated");
            }
            return;
        }
        match self.driver.claude().codec.receive(frame.clone()) {
            Ok(event) => self.claude_event(event),
            Err(_) => {
                self.output
                    .push_back(ChannelEvent::Unassociated { payload: frame });
                self.fault("native_protocol_error");
            }
        }
    }

    /// A root `message_delta` updates the current call. Mid-turn readings
    /// are reported only with a window this process already saw for the
    /// call's model, so the meter never flips to tokens only within a turn;
    /// a process's first reading waits for the result frame.
    fn claude_context_delta(&mut self, key: &str, usage: &Value) {
        let state = self.driver.claude();
        let Some(call) = state.context_call.as_mut() else {
            return;
        };
        call.merge(usage);
        let model = call.model.as_deref().or(state.model.as_deref());
        let window = match (&state.context_window, model) {
            (Some((reported, window)), Some(model)) if reported == model => *window,
            _ => return,
        };
        let Some(used) = call.used() else {
            return;
        };
        self.output.push_back(ChannelEvent::ContextUsage {
            turn_key: Some(key.to_owned()),
            used_tokens: Some(used),
            window_tokens: Some(window),
        });
    }

    /// The result frame's `modelUsage[<model>].contextWindow` is the only
    /// window source: looked up by the call's model, then by the
    /// `system/init` model (which may carry a suffix such as `[1m]`). A
    /// window cached for the same model keeps the reading's ratio; otherwise
    /// the reading has tokens only.
    fn claude_context_result(&mut self, key: &str, frame: &Value) {
        let state = self.driver.claude();
        let Some(call) = state.context_call.as_ref() else {
            return;
        };
        let found = [call.model.as_deref(), state.model.as_deref()]
            .into_iter()
            .flatten()
            .find_map(|model| {
                super::safe_count(&frame["modelUsage"][model]["contextWindow"])
                    .filter(|window| *window > 0)
            });
        let model = call.model.as_deref().or(state.model.as_deref());
        let window = match (found, &state.context_window, model) {
            (Some(window), ..) => Some(window),
            (None, Some((reported, window)), Some(model)) if reported == model => Some(*window),
            _ => None,
        };
        let used = call.used();
        if let (Some(window), Some(model)) = (found, model) {
            state.context_window = Some((model.to_owned(), window));
        }
        let Some(used) = used else {
            return;
        };
        self.output.push_back(ChannelEvent::ContextUsage {
            turn_key: Some(key.to_owned()),
            used_tokens: Some(used),
            window_tokens: window,
        });
    }

    fn claude_event(&mut self, event: ClaudeEvent) {
        match event {
            ClaudeEvent::ControlSucceeded {
                operation: ControlOperation::Initialize,
                response,
                ..
            } => {
                let commands = parse_claude_command_rows(
                    &response.as_value()["response"]["response"]["commands"],
                    &BTreeSet::new(),
                );
                if !commands.is_empty() {
                    self.driver.claude().native_commands = commands.clone();
                    self.output
                        .push_back(ChannelEvent::NativeCommandsUpdated { commands });
                }
                self.driver.claude().control_ready = true;
                self.ready = true;
                self.output.push_back(ChannelEvent::InputReady);
                self.claude_ready();
            }
            ClaudeEvent::ControlSucceeded { request_id, .. } => {
                if let Some(kind) = self.driver.claude().live_controls.remove(&request_id) {
                    let state = self.driver.claude();
                    match kind {
                        LiveControlKind::Model(model) => {
                            state.model = model;
                            state.live_model_applied = true;
                            if let Some(report) = state.native_model() {
                                self.output
                                    .push_back(ChannelEvent::RuntimeModelUpdated(report));
                            }
                        }
                        LiveControlKind::Effort(effort) => {
                            state.reasoning_effort = Some(effort);
                            if let Some(report) = state.native_model() {
                                self.output
                                    .push_back(ChannelEvent::RuntimeModelUpdated(report));
                            }
                        }
                        LiveControlKind::Flag(_) | LiveControlKind::PermissionMode => {}
                    }
                }
            }
            ClaudeEvent::PermissionResponseEchoed { .. } => {}
            ClaudeEvent::ControlFailed { request_id, .. } => {
                if let Some(kind) = self.driver.claude().live_controls.remove(&request_id) {
                    match kind {
                        LiveControlKind::PermissionMode => {
                            // Keep the older permission mode from admitting a
                            // new turn; the scheduler will close and resume it.
                            self.fault("native_permission_mode_rejected");
                        }
                        LiveControlKind::Model(_) => {
                            self.diagnostic("native_live_setting_rejected");
                            self.output.push_back(ChannelEvent::LiveSettingRejected {
                                categories: vec!["model".to_owned()],
                                reason: None,
                            });
                        }
                        LiveControlKind::Effort(_) => {
                            self.diagnostic("native_live_setting_rejected");
                            self.output.push_back(ChannelEvent::LiveSettingRejected {
                                categories: vec!["reasoning_effort".to_owned()],
                                reason: None,
                            });
                        }
                        LiveControlKind::Flag("fastMode") => {
                            self.diagnostic("native_live_setting_rejected");
                            self.output.push_back(ChannelEvent::LiveSettingRejected {
                                categories: vec!["fast_mode".to_owned()],
                                reason: None,
                            });
                        }
                        LiveControlKind::Flag(_) => {
                            self.diagnostic("native_live_setting_rejected");
                            self.output.push_back(ChannelEvent::LiveSettingRejected {
                                categories: vec!["ultracode".to_owned()],
                                reason: None,
                            });
                        }
                    }
                } else {
                    self.fault("native_control_rejected");
                }
            }
            ClaudeEvent::SessionInitialized {
                session_id,
                payload,
            } => {
                self.native = Some(session_id);
                let frame = payload.as_value();
                let mut skills = BTreeSet::new();
                if let Some(list) = frame["skills"].as_array() {
                    for entry in list {
                        if let Some(name) = entry
                            .as_str()
                            .or_else(|| entry["name"].as_str())
                            .map(|s| s.trim().trim_start_matches('/'))
                            .filter(|s| !s.is_empty())
                        {
                            skills.insert(name.to_ascii_lowercase());
                        }
                    }
                }
                let mut merged = self.driver.claude().native_commands.clone();
                for cmd in &mut merged {
                    if skills.contains(&cmd.name.to_ascii_lowercase()) {
                        cmd.kind = "skill".to_owned();
                    }
                }
                merged.extend(parse_claude_command_rows(&frame["slash_commands"], &skills));
                merged.extend(parse_claude_command_rows(&frame["skills"], &skills));
                let commands = crate::sanitize_native_commands(merged);
                let state = self.driver.claude();
                if !state.live_model_applied {
                    state.model = super::native_identifier(&frame["model"]);
                }
                state.init_seen = true;
                if !commands.is_empty() && state.native_commands != commands {
                    state.native_commands = commands.clone();
                    self.output
                        .push_back(ChannelEvent::NativeCommandsUpdated { commands });
                }
                self.claude_ready();
            }
            ClaudeEvent::InputAcknowledged { .. } => {
                if self.driver.claude().is_maintenance_compacting() {
                    return;
                }
                if let Some(turn) = &mut self.active {
                    if !turn.accepted {
                        turn.accepted = true;
                        self.output.push_back(ChannelEvent::InputAccepted {
                            turn_key: turn.key.clone(),
                            native_turn: None,
                        });
                    }
                } else {
                    self.fault("native_input_unowned");
                }
            }
            ClaudeEvent::Assistant { payload, .. } => {
                let Some(key) = self.active_turn_key().map(str::to_owned) else {
                    return;
                };
                self.mark_started(&key);
                let message = &payload.as_value()["message"];
                let id = message["id"]
                    .as_str()
                    .or_else(|| payload.as_value()["uuid"].as_str())
                    .unwrap_or(&key);
                if payload.as_value()["parent_tool_use_id"].is_null() {
                    let text = text_blocks(&message["content"]);
                    // An API error reported as an assistant message: its text
                    // and classification are evidence, the result decides.
                    if let Some(kind) = payload.as_value()["error"].as_str() {
                        self.note_failure(
                            &key,
                            Draft::new("claude_api_error", Rank::Notified)
                                .message(Some(text.clone()))
                                .hint(claude_category(kind, &text)),
                        );
                    }
                    if !text.is_empty() {
                        self.assistant_text(&key, id, &text, false);
                    }
                    self.claude_thinking_snapshot(
                        &key,
                        id,
                        payload.as_value()["uuid"].as_str(),
                        &message["content"],
                    );
                }
                if let Some(blocks) = message["content"].as_array() {
                    for block in blocks {
                        if block["type"] == "tool_use"
                            && let (Some(id), Some(name)) =
                                (block["id"].as_str(), block["name"].as_str())
                        {
                            if let Some((old_key, old_name)) = self.driver.claude().tools.get(id)
                                && (old_key != &key || old_name != name)
                            {
                                self.fault("native_tool_identity_conflict");
                                continue;
                            }
                            self.driver
                                .claude()
                                .tools
                                .insert(id.into(), (key.clone(), name.into()));
                            self.output.push_back(ChannelEvent::ToolObserved {
                                turn_key: key.clone(),
                                item_id: id.into(),
                                name: name.into(),
                                completed: false,
                                payload: tool_activity_payload(
                                    block,
                                    &payload.as_value()["parent_tool_use_id"],
                                ),
                                duration_ms: None,
                            });
                        }
                    }
                }
            }
            ClaudeEvent::Stream { payload, .. } => {
                // Child streams must not replace the root stream's message
                // identity and thereby attach its thinking to this turn.
                if !payload.as_value()["parent_tool_use_id"].is_null() {
                    return;
                }
                let Some(key) = self.active_turn_key().map(str::to_owned) else {
                    return;
                };
                let event = &payload.as_value()["event"];
                match event["type"].as_str() {
                    Some("message_start") => {
                        self.mark_started(&key);
                        if let Some(turn) = &mut self.active {
                            turn.stream_message =
                                event["message"]["id"].as_str().map(str::to_owned);
                        }
                        let mut call = ContextCall {
                            model: super::native_identifier(&event["message"]["model"]),
                            ..ContextCall::default()
                        };
                        call.merge(&event["message"]["usage"]);
                        self.driver.claude().context_call = Some(call);
                    }
                    Some("message_delta") => self.claude_context_delta(&key, &event["usage"]),
                    Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                        let id = self
                            .active
                            .as_ref()
                            .and_then(|turn| turn.stream_message.clone());
                        if let (Some(id), Some(text)) = (id, event["delta"]["text"].as_str()) {
                            self.assistant_text(&key, &id, text, true);
                        }
                    }
                    Some("content_block_start") if event["content_block"]["type"] == "thinking" => {
                        self.claude_thinking_event(
                            &key,
                            event,
                            event["content_block"]["thinking"].as_str(),
                            false,
                        );
                    }
                    Some("content_block_delta") if event["delta"]["type"] == "thinking_delta" => {
                        self.claude_thinking_event(
                            &key,
                            event,
                            event["delta"]["thinking"].as_str(),
                            true,
                        );
                    }
                    Some("content_block_stop") => self.claude_thinking_stop(&key, event),
                    _ => {}
                }
            }
            ClaudeEvent::NativeResult {
                outcome, payload, ..
            } => {
                if self.driver.claude().is_maintenance_compacting() {
                    match self
                        .driver
                        .claude()
                        .finish_maintenance_compact(outcome, payload.as_value())
                    {
                        Ok(()) => self.complete_compaction(),
                        Err(reason) => self.fail_compaction(reason),
                    }
                    return;
                }
                let Some(turn) = self.active.as_ref() else {
                    self.fault("native_result_unowned");
                    return;
                };
                let key = turn.key.clone();
                let compacted_this_turn = self
                    .driver
                    .claude()
                    .compaction
                    .as_ref()
                    .is_some_and(|c| !c.maintenance && (c.succeeded || c.emitted));
                if !turn.assistant_seen {
                    if let Some(text) = payload.as_value()["result"]
                        .as_str()
                        .filter(|text| !text.trim().is_empty())
                    {
                        self.assistant_text(&key, &format!("result-{key}"), text, false);
                    } else if compacted_this_turn {
                        self.assistant_text(
                            &key,
                            &format!("compact-{key}"),
                            "上下文已压缩。",
                            false,
                        );
                    }
                }
                // The native outcome is reported as is: a success that races
                // with a stop request stays a success. `end_turn` records an
                // error result after a Lab stop request as interrupted.
                // A refusal can arrive as a clean success frame (exit code 0,
                // `is_error: false`); its stop reason still makes it a failure.
                let frame = payload.as_value();
                let refused = ["stop_reason", "stopReason"]
                    .iter()
                    .any(|field| frame[*field] == "refusal");
                let outcome = match outcome {
                    NativeOutcome::Success if !refused => ChannelTurnOutcome::Completed,
                    _ => ChannelTurnOutcome::Failed,
                };
                if outcome == ChannelTurnOutcome::Failed {
                    let code = if refused {
                        "claude_refusal"
                    } else {
                        match frame["subtype"].as_str() {
                            Some("error_during_execution") => "claude_error_during_execution",
                            Some("error_max_turns") => "claude_error_max_turns",
                            Some("error_max_budget_usd") => "claude_error_max_budget",
                            _ => "claude_result_error",
                        }
                    };
                    self.note_failure(
                        &key,
                        Draft::new(code, Rank::Terminal).message(claude_result_text(frame)),
                    );
                }
                self.output.push_back(ChannelEvent::FinalResult {
                    turn_key: key.clone(),
                    outcome,
                    result: payload
                        .as_value()
                        .get("result")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                });
                let tokens = payload.as_value().get("usage");
                let cost = payload
                    .as_value()
                    .get("total_cost_usd")
                    .filter(|value| value.is_number());
                // `usage` covers this turn's main loop; `total_cost_usd` is the
                // process's running total plus any spend a resume restored.
                // The actor derives the turn cost from stored snapshots.
                let usage = (tokens.is_some() || cost.is_some()).then(|| {
                    json!({"source":"upstream", "tokens":tokens, "cost_usd":null,
                        "session_cost_usd":cost, "scope":"turn_total", "token_coverage":"main_loop",
                        "input_includes_cache":false})
                });
                self.claude_context_result(&key, frame);
                self.end_turn(key, outcome, usage);
            }
            ClaudeEvent::PermissionRequested {
                request_id,
                tool_name,
                tool_use_id,
                input,
                ..
            } => {
                if self.driver.claude().is_maintenance_compacting() {
                    match self.driver.claude().codec.respond_permission(
                        &request_id,
                        PermissionDecision::Deny {
                            message: "Maintenance compaction cannot use tools.".into(),
                            interrupt: false,
                        },
                    ) {
                        Ok(frame) => self.write_control(frame.into_value()),
                        Err(_) => self.fault("native_compaction_permission_unresolved"),
                    }
                    return;
                }
                let Some(key) = self.active_turn_key().map(str::to_owned) else {
                    self.fault("native_permission_unowned");
                    return;
                };
                self.mark_started(&key);
                let Some(id) = self.permission_id() else {
                    self.fault("native_request_id_exhausted");
                    return;
                };
                self.permissions.insert(
                    id.clone(),
                    PendingPermission::Claude {
                        id: request_id,
                        turn: key.clone(),
                        answered: false,
                    },
                );
                self.output.push_back(ChannelEvent::PermissionRequested {
                    turn_key: key,
                    request_id: id,
                    tool_item_id: Some(tool_use_id),
                    kind: tool_name,
                    payload: input.into_value(),
                });
            }
            ClaudeEvent::PermissionCancelled { request_id, .. } => {
                let found =
                    self.permissions
                        .iter()
                        .find_map(|(key, permission)| match permission {
                            PendingPermission::Claude { id, turn, .. } if *id == request_id => {
                                Some((key.clone(), turn.clone()))
                            }
                            _ => None,
                        });
                if let Some((id, key)) = found {
                    self.permissions.remove(&id);
                    self.output.push_back(ChannelEvent::PermissionResolved {
                        turn_key: key,
                        request_id: id,
                    });
                }
            }
            ClaudeEvent::UnsupportedControlRequest { rejection, .. } => {
                self.output.push_back(ChannelEvent::Diagnostic {
                    code: "native_unsupported_request",
                });
                self.write_control(rejection.into_value());
            }
            ClaudeEvent::Unknown { .. } => {
                self.output.push_back(ChannelEvent::Diagnostic {
                    code: "native_unknown_notification",
                });
            }
            ClaudeEvent::Unassociated { payload, .. } => {
                if self.driver.claude().is_maintenance_compacting() {
                    return;
                }
                self.output.push_back(ChannelEvent::Unassociated {
                    payload: payload.into_value(),
                })
            }
            ClaudeEvent::User { payload, .. } => {
                if self.driver.claude().is_maintenance_compacting() {
                    return;
                }
                if let Some(key) = self.active_turn_key().map(str::to_owned)
                    && let Some(stdout) =
                        extract_local_command_stdout(&payload.as_value()["message"]["content"])
                {
                    self.mark_started(&key);
                    self.assistant_text(&key, &format!("local-cmd-{key}"), &stdout, false);
                }
                if let Some(blocks) = payload.as_value()["message"]["content"].as_array() {
                    for block in blocks.iter().filter(|block| block["type"] == "tool_result") {
                        let identity = block["tool_use_id"].as_str().and_then(|id| {
                            self.driver
                                .claude()
                                .tools
                                .get(id)
                                .map(|tool| (id, tool.clone()))
                        });
                        if let Some((id, (turn_key, name))) = identity {
                            self.output.push_back(ChannelEvent::ToolObserved {
                                turn_key,
                                item_id: id.into(),
                                name,
                                completed: true,
                                payload: tool_activity_payload(
                                    block,
                                    &payload.as_value()["parent_tool_use_id"],
                                ),
                                duration_ms: None,
                            });
                        } else {
                            self.output.push_back(ChannelEvent::Unassociated {
                                payload: block.clone(),
                            });
                        }
                    }
                }
            }
            ClaudeEvent::System { payload, .. } => {
                // `api_retry`: the model request failed and Claude Code is
                // waiting to send it again. Evidence only; the result decides.
                let frame = payload.as_value();
                if frame["subtype"] == "api_retry"
                    && let Some(key) = self.active_turn_key().map(str::to_owned)
                {
                    self.note_failure(
                        &key,
                        Draft::new("claude_api_retry", Rank::Retrying)
                            .message(frame["error"].as_str().map(str::to_owned)),
                    );
                }
            }
        }
    }

    fn claude_thinking_event(&mut self, key: &str, event: &Value, text: Option<&str>, delta: bool) {
        let message = self
            .active
            .as_ref()
            .and_then(|turn| turn.stream_message.clone());
        if let (Some(message), Some(index), Some(text)) = (message, event["index"].as_u64(), text) {
            let state = self
                .driver
                .claude()
                .thinking
                .entry(message.clone())
                .or_default();
            let id = state.stream_item(index);
            let item = &mut state.items[id];
            if item.completed || text.is_empty() || (!delta && item.emitted) {
                return;
            }
            item.emitted = true;
            self.output.push_back(ChannelEvent::Reasoning {
                turn_key: key.into(),
                item_id: format!("thinking:{message}:{id}"),
                text: text.into(),
                delta,
                completed: false,
            });
        } else {
            self.output.push_back(ChannelEvent::Diagnostic {
                code: "native_reasoning_unassociated",
            });
        }
    }

    fn claude_thinking_stop(&mut self, key: &str, event: &Value) {
        let Some(message) = self
            .active
            .as_ref()
            .and_then(|turn| turn.stream_message.clone())
        else {
            return;
        };
        let Some(index) = event["index"].as_u64() else {
            return;
        };
        let Some(state) = self.driver.claude().thinking.get_mut(&message) else {
            return;
        };
        let Some(&id) = state.streams.get(&index) else {
            return;
        };
        let item = &mut state.items[id];
        if item.completed {
            return;
        }
        item.completed = true;
        if item.emitted {
            self.output.push_back(ChannelEvent::Reasoning {
                turn_key: key.into(),
                item_id: format!("thinking:{message}:{id}"),
                text: String::new(),
                delta: true,
                completed: true,
            });
        }
    }

    fn claude_thinking_snapshot(
        &mut self,
        key: &str,
        message: &str,
        packet: Option<&str>,
        content: &Value,
    ) {
        let Some(blocks) = content.as_array() else {
            return;
        };
        let state = self
            .driver
            .claude()
            .thinking
            .entry(message.into())
            .or_default();
        let whole = blocks.len() > 1;
        if let Some(packet) = packet
            && !state.packets.insert(packet.into())
        {
            return;
        }
        if whole && packet.is_none() {
            if state.anonymous_complete {
                return;
            }
            state.anonymous_complete = true;
        }
        let mut events = Vec::new();
        for (ordinal, block) in blocks
            .iter()
            .filter(|block| block["type"] == "thinking")
            .enumerate()
        {
            let Some(text) = block["thinking"].as_str() else {
                continue;
            };
            let anonymous_replay = !whole
                && packet.is_none()
                && state.items.iter().all(|item| item.snapshot_seen)
                && state.anonymous_snapshots.contains_key(&ordinal);
            if anonymous_replay {
                continue;
            }
            let id = state.snapshot_item(ordinal, packet.is_some(), whole);
            let item = &mut state.items[id];
            item.completed = true;
            if !text.is_empty() || item.emitted {
                item.emitted = true;
                events.push(ChannelEvent::Reasoning {
                    turn_key: key.into(),
                    item_id: format!("thinking:{message}:{id}"),
                    text: text.into(),
                    delta: text.is_empty(),
                    completed: true,
                });
            }
        }
        self.output.extend(events);
    }

    fn claude_ready(&mut self) {
        let state = self.driver.claude();
        if state.init_seen && state.control_ready && !self.native_announced {
            self.native_announced = true;
            self.output.push_back(ChannelEvent::Ready {
                native_session: self.native.clone().expect("native init observed"),
                resumed: self.plan.resume_native.is_some(),
            });
        }
    }
}

fn input_uuid() -> Result<String, ChannelError> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| ChannelError::EntropyUnavailable)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

/// Preserve only the native envelope's public parent-tool identity. Child
/// assistant prose, thinking and stream content keep their existing filters.
fn tool_activity_payload(block: &Value, parent: &Value) -> Value {
    let mut payload = block.clone();
    if let Some(fields) = payload.as_object_mut() {
        fields.remove("parent_tool_use_id");
        if let Some(parent) = super::native_identifier(parent) {
            fields.insert("parent_tool_use_id".into(), Value::String(parent));
        }
    }
    payload
}

/// The result text of a failed frame, else its `errors` lines.
fn claude_result_text(frame: &Value) -> Option<String> {
    let result = frame["result"].as_str().map(str::trim).unwrap_or_default();
    if !result.is_empty() {
        return Some(result.to_owned());
    }
    let errors = frame["errors"]
        .as_array()
        .map(|errors| {
            errors
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    (!errors.is_empty()).then_some(errors)
}

fn text_blocks(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return text.to_owned();
    }
    value
        .as_array()
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| block["type"] == "text")
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

fn parse_claude_command_rows(
    value: &Value,
    skill_names: &BTreeSet<String>,
) -> Vec<crate::NativeSlashCommand> {
    let mut raw = Vec::new();
    let Some(items) = value.as_array() else {
        return raw;
    };
    for item in items {
        if let Some(name) = item.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            let clean = name.trim_start_matches('/');
            let kind = if skill_names.contains(&clean.to_ascii_lowercase()) {
                "skill"
            } else {
                "command"
            };
            raw.push(crate::NativeSlashCommand {
                name: clean.to_owned(),
                description: String::new(),
                argument_hint: None,
                kind: kind.to_owned(),
            });
        } else if let Some(name) = item["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let clean = name.trim_start_matches('/');
            let kind = if item["kind"].as_str() == Some("skill")
                || skill_names.contains(&clean.to_ascii_lowercase())
            {
                "skill"
            } else {
                "command"
            };
            let description = item["description"].as_str().unwrap_or("").to_owned();
            let argument_hint = item["argumentHint"]
                .as_str()
                .or_else(|| item["argument_hint"].as_str())
                .map(str::to_owned);
            raw.push(crate::NativeSlashCommand {
                name: clean.to_owned(),
                description,
                argument_hint,
                kind: kind.to_owned(),
            });
        }
    }
    crate::sanitize_native_commands(raw)
}

fn strip_ansi_escapes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\x1b' {
            if chars.peek() == Some(&'[') {
                let _ = chars.next();
                for seq in chars.by_ref() {
                    if ('@'..='~').contains(&seq) {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

fn extract_local_command_stdout(content: &Value) -> Option<String> {
    let raw = text_blocks(content);
    let mut parts = Vec::new();
    let mut rest = raw.as_str();
    while let Some(start) = rest.find("<local-command-stdout>") {
        let after = &rest[start + "<local-command-stdout>".len()..];
        let Some(end) = after.find("</local-command-stdout>") else {
            break;
        };
        let cleaned = strip_ansi_escapes(&after[..end]).trim().to_owned();
        if !cleaned.is_empty() {
            parts.push(cleaned);
        }
        rest = &after[end + "</local-command-stdout>".len()..];
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n"))
    }
}

#[cfg(test)]
mod compaction_tests {
    use super::*;
    use std::ffi::OsString;

    const SESSION: &str = "10000000-0000-4000-8000-000000000001";
    const INPUT_1: &str = "20000000-0000-4000-8000-000000000001";
    const INPUT_2: &str = "20000000-0000-4000-8000-000000000002";

    fn ready_claude_state() -> ClaudeState {
        let session = NativeSessionId::new(SESSION).unwrap();
        let (mut state, _) = ClaudeState::start(&session, None).unwrap();
        state
            .codec
            .receive(json!({
                "type": "control_response",
                "response": {"subtype": "success", "request_id": "lab-initialize", "response": {}}
            }))
            .unwrap();
        state.control_ready = true;
        state.init_seen = true;
        state.model = Some("claude-sonnet-4-6".into());
        state.context_window = Some(("claude-sonnet-4-6".into(), 200_000));
        state
    }

    #[test]
    fn claude_is_automatic_launch_blocks_fine_and_summary_only_flags() {
        let automatic: Vec<OsString> = [
            "--print",
            "--permission-mode",
            "bypassPermissions",
            "--session-id",
            SESSION,
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        assert!(is_automatic_launch(&automatic));

        for flag in [
            "--disable-slash-commands",
            "--bare",
            "--permission-prompt-tool",
            "--disallowedTools",
            "--permission-prompt-tool=stdio",
        ] {
            let restricted = vec![OsString::from("--print"), OsString::from(flag)];
            assert!(
                !is_automatic_launch(&restricted),
                "{flag} must disable /compact"
            );
        }
    }

    #[test]
    fn claude_decodes_passive_and_maintenance_compaction_frames() {
        // Passive auto-compaction during a normal turn: deduplicates boundary + compact_result.
        let mut state = ready_claude_state();
        let start_frame = json!({
            "type": "system",
            "subtype": "status",
            "status": "compacting",
            "session_id": SESSION
        });
        assert!(is_claude_compaction_frame(&start_frame));
        let start_events = state.handle_compaction_frame(&start_frame, Some("turn-1"));
        assert!(matches!(
            start_events.as_slice(),
            [ChannelEvent::Diagnostic {
                code: "claude_context_compacting"
            }]
        ));

        let boundary = json!({
            "type": "system",
            "subtype": "compact_boundary",
            "session_id": SESSION,
            "compact_metadata": {"trigger": "auto", "pre_tokens": 180000, "post_tokens": 12000}
        });
        assert!(is_claude_compaction_frame(&boundary));
        let boundary_events = state.handle_compaction_frame(&boundary, Some("turn-1"));
        assert_eq!(boundary_events.len(), 2);
        assert!(matches!(
            &boundary_events[0],
            ChannelEvent::ContextCompacted {
                turn_key: Some(key)
            } if key == "turn-1"
        ));
        assert!(matches!(
            &boundary_events[1],
            ChannelEvent::ContextUsage {
                turn_key: Some(key),
                used_tokens: Some(12000),
                window_tokens: Some(200000)
            } if key == "turn-1"
        ));

        let result_ok = json!({
            "type": "system",
            "subtype": "status",
            "compact_result": "success",
            "session_id": SESSION
        });
        assert!(is_claude_compaction_frame(&result_ok));
        assert!(
            state
                .handle_compaction_frame(&result_ok, Some("turn-1"))
                .is_empty(),
            "compact_result: success must not emit a duplicate ContextCompacted"
        );

        let parsed = parse_claude_command_rows(
            &json!([
                {"name": "compact", "description": "Compact context", "argumentHint": "[focus]"},
                {"name": "__hidden", "description": "plumbing"},
                {"name": "my-skill", "description": "Skill description"}
            ]),
            &BTreeSet::from(["my-skill".to_owned()]),
        );
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name, "compact");
        assert_eq!(parsed[0].argument_hint.as_deref(), Some("[focus]"));
        assert_eq!(parsed[1].name, "my-skill");
        assert_eq!(parsed[1].kind, "skill");

        let stdout = extract_local_command_stdout(&json!(
            "<local-command-stdout>\u{1b}[32mTotal cost: $0.04\u{1b}[0m</local-command-stdout>"
        ));
        assert_eq!(stdout.as_deref(), Some("Total cost: $0.04"));

        // Slash commands via regular user_input allow settling without prompt UUID echo.
        let mut slash_state = ready_claude_state();
        let _ = slash_state.codec.user_input(INPUT_1, "/cost").unwrap();
        let res = slash_state
            .codec
            .receive(json!({
                "type": "result",
                "subtype": "success",
                "is_error": false,
                "session_id": SESSION,
                "result": "Total cost: $0.04"
            }))
            .unwrap();
        assert!(matches!(
            res,
            ClaudeEvent::NativeResult {
                outcome: NativeOutcome::Success,
                ..
            }
        ));

        let result_err = json!({
            "type": "system",
            "subtype": "status",
            "compact_result": "failed",
            "compact_error": "context already minimal",
            "session_id": SESSION
        });
        assert!(is_claude_compaction_frame(&result_err));
        let err_events = state.handle_compaction_frame(&result_err, Some("turn-1"));
        assert!(matches!(
            err_events.as_slice(),
            [ChannelEvent::CompactionFailed { reason }] if reason == "context already minimal"
        ));

        // Maintenance `/compact` turn: holds completion until NativeResult so next_user_input works.
        let mut state = ready_claude_state();
        let (next, frame) = state.prepare_compact(INPUT_1).unwrap();
        assert_eq!(frame["message"]["content"], "/compact");
        state.commit_compact(next);
        assert!(state.is_maintenance_compacting());

        let _ = state.handle_compaction_frame(&start_frame, None);
        let boundary_events = state.handle_compaction_frame(&boundary, None);
        assert!(
            !boundary_events
                .iter()
                .any(|event| matches!(event, ChannelEvent::ContextCompacted { .. })),
            "maintenance compaction waits for NativeResult before declaring channel idle"
        );
        assert!(boundary_events.iter().any(|event| matches!(
            event,
            ChannelEvent::ContextUsage {
                turn_key: None,
                used_tokens: Some(12000),
                window_tokens: Some(200000)
            }
        )));
        let _ = state.handle_compaction_frame(&result_ok, None);
        let result_frame = json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "session_id": SESSION,
            "result": ""
        });
        state.codec.receive(result_frame.clone()).unwrap();
        assert_eq!(
            state.finish_maintenance_compact(NativeOutcome::Success, &result_frame),
            Ok(())
        );
        assert!(!state.is_maintenance_compacting());
        assert!(state.codec.next_user_input(INPUT_2, "next turn").is_ok());

        // Maintenance `/compact` that settles with success but NO compaction frame fails honestly.
        let mut state = ready_claude_state();
        let (next, _) = state.prepare_compact(INPUT_1).unwrap();
        state.commit_compact(next);
        state.codec.receive(result_frame.clone()).unwrap();
        let missing = state
            .finish_maintenance_compact(NativeOutcome::Success, &result_frame)
            .unwrap_err();
        assert!(missing.contains("未返回压缩完成信号"));
    }
}
