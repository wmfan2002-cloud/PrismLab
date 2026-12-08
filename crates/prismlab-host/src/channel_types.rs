//! Transport contracts for a Lab-owned, multi-turn native conversation.
//! A channel has no task database or workspace lease; its owning project actor
//! commits attempts and deliveries before invoking it.

use std::{error::Error, ffi::OsString, fmt, path::PathBuf, time::Duration};

use crate::agent_config::AntigravityAuthMode;
use prismlab_domain::{InstanceId, NativeSessionId, SessionId};
use prismlab_runtime::process::{ProcessExit, ProcessLimits, TransportError, WriteOutcome};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

fn default_native_command_kind() -> String {
    "command".to_owned()
}

/// A slash command advertised by a native agent runtime (or exposed by its
/// native protocol), presented in the chat `/` menu and executed natively.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeSlashCommand {
    /// Command slug without leading `/`, e.g. `"compact"`, `"review"`, `"init"`.
    pub name: String,
    /// Bounded human-readable description.
    pub description: String,
    /// Optional argument hint, e.g. `"[focus]"`, `"[branch]"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument_hint: Option<String>,
    /// `"command"` or `"skill"`.
    #[serde(default = "default_native_command_kind")]
    pub kind: String,
}

/// Parses a direct native slash command invocation (`^/[A-Za-z][A-Za-z0-9_.:-]*(?:\s|$)`).
/// File paths such as `/usr/bin/env` or `/src/app.ts` contain a second `/` in the
/// first token and return `None`.
pub fn parse_native_slash_command(text: &str) -> Option<(&str, &str)> {
    let trimmed = text.trim();
    let tail = trimmed.strip_prefix('/')?;
    let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
    let name = &tail[..end];
    if name.is_empty() || name.len() > 80 {
        return None;
    }
    let mut chars = name.chars();
    if !chars.next().is_some_and(|ch| ch.is_ascii_alphabetic()) {
        return None;
    }
    if !chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | ':' | '.')) {
        return None;
    }
    let rest = tail[end..].trim();
    Some((name, rest))
}

pub fn is_native_slash_command(text: &str) -> bool {
    parse_native_slash_command(text).is_some()
}

/// Crisp fallback Chinese description for common native CLI commands when a
/// runtime advertises only a command name (e.g. Claude `system/init` `slash_commands`).
pub fn known_native_command_description(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "compact" | "compress" => Some("压缩当前会话上下文，保留核心工作记忆"),
        "review" => Some("审查当前代码改动或指定分支"),
        "security-review" => Some("执行安全审计与风险排查"),
        "init" => Some("初始化项目说明与 Agent 上下文配置"),
        "context" => Some("查看当前上下文窗口使用情况"),
        "cost" => Some("查看当前会话 Token 与费用统计"),
        "doctor" => Some("诊断 Agent 运行环境与配置状态"),
        "status" => Some("查看当前 Agent 会话状态"),
        "memory" => Some("查看或管理项目记忆文件"),
        "pr-comments" => Some("查看当前 PR 评审意见"),
        "insights" => Some("查看会话与使用洞察"),
        "mcp" => Some("查看当前会话已连接的 MCP 工具状态"),
        "agents" => Some("查看可用的原生子代理配置"),
        "hooks" => Some("查看当前生效的钩子配置"),
        "help" => Some("查看该 Agent 原生命令帮助"),
        _ => None,
    }
}

/// Cleans, filters and deduplicates native slash commands advertised by an agent.
/// Excludes internal `__*` plumbing and interactive-TUI / lifecycle-conflicting commands.
pub fn sanitize_native_commands(raw: Vec<NativeSlashCommand>) -> Vec<NativeSlashCommand> {
    const EXCLUDED: &[&str] = &[
        "clear",
        "reset",
        "new",
        "exit",
        "quit",
        "logout",
        "login",
        "resume",
        "vim",
        "theme",
        "terminal-setup",
        "ide",
        "model",
    ];
    const MAX_COMMANDS: usize = 128;
    const MAX_DESC_CHARS: usize = 160;
    const MAX_HINT_CHARS: usize = 64;

    let mut out: Vec<NativeSlashCommand> = Vec::new();
    let mut index_by_lower: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();

    for item in raw {
        let name = item.name.trim().trim_start_matches('/').trim();
        if name.is_empty()
            || name.len() > 80
            || name.starts_with("__")
            || name
                .chars()
                .any(|ch| ch.is_whitespace() || ch == '/' || ch.is_control())
        {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if EXCLUDED.contains(&lower.as_str()) {
            continue;
        }
        let clean_text = |text: &str, max_chars: usize| -> String {
            let line = text
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("");
            let cleaned: String = line
                .chars()
                .filter(|ch| !ch.is_control())
                .take(max_chars)
                .collect();
            cleaned.trim().to_owned()
        };
        let mut description = clean_text(&item.description, MAX_DESC_CHARS);
        if description.is_empty()
            && let Some(known) = known_native_command_description(&lower)
        {
            description = known.to_owned();
        }
        let argument_hint = item
            .argument_hint
            .as_deref()
            .map(|hint| clean_text(hint, MAX_HINT_CHARS))
            .filter(|hint| !hint.is_empty());
        let kind = if item.kind.eq_ignore_ascii_case("skill") {
            "skill".to_owned()
        } else {
            "command".to_owned()
        };
        if let Some(&existing_idx) = index_by_lower.get(&lower) {
            let existing = &mut out[existing_idx];
            if existing.description.is_empty() && !description.is_empty() {
                existing.description = description;
            }
            if existing.argument_hint.is_none() && argument_hint.is_some() {
                existing.argument_hint = argument_hint;
            }
            if existing.kind == "command" && kind == "skill" {
                existing.kind = kind;
            }
            continue;
        }
        if out.len() >= MAX_COMMANDS {
            break;
        }
        index_by_lower.insert(lower, out.len());
        out.push(NativeSlashCommand {
            name: name.to_owned(),
            description,
            argument_hint,
            kind,
        });
    }
    out
}

/// Facts produced while constructing an actual native launch. They describe
/// the configuration projection, not successful loading or tool invocation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchToolProjection {
    pub lab_bridge: Option<LabBridgeProjection>,
    pub external_mcp: Option<NativeToolProjection>,
    pub skills: Option<NativeToolProjection>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabBridgeProjection {
    Configured,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeToolProjection {
    Inherited,
    Disabled,
    InheritedPlusPinned,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinnedResourceReport {
    pub capture_id: String,
    pub skill_catalog: String,
    pub discovered_skills: Vec<String>,
    /// Lab turn ids whose typed inputs were actually written; not a loaded/used claim.
    pub input_written_turns: Vec<String>,
    #[serde(default)]
    pub input_written_turns_truncated: bool,
    pub mcp_servers: Vec<String>,
    pub full_skill_content_loaded: Option<bool>,
}

#[derive(Clone, PartialEq, Eq)]
pub enum ChannelRuntime {
    Codex,
    Claude {
        native_session: NativeSessionId,
    },
    /// A generic Agent Client Protocol (v1) peer on stdio. Its session is
    /// created by `session/new`, or loaded only for the exact, already
    /// validated `ChannelLaunch::resume_native`.
    Acp(AcpLaunch),
    /// Pi-compatible JSONL RPC. The caller supplies an exact, Lab-owned UUID
    /// in argv; the driver verifies it with `get_state` before accepting input.
    PiRpc(PiRpcLaunch),
}

impl ChannelRuntime {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude { .. } => "claude",
            Self::Acp(_) => "acp",
            Self::PiRpc(_) => "pi-rpc",
        }
    }

    pub fn control_driver(&self) -> crate::agent_config::ControlDriver {
        match self {
            Self::Codex => crate::agent_config::ControlDriver::CodexAppServer,
            Self::Claude { .. } => crate::agent_config::ControlDriver::ClaudeStreamJson,
            Self::Acp(_) => crate::agent_config::ControlDriver::Acp,
            Self::PiRpc(_) => crate::agent_config::ControlDriver::PiRpc,
        }
    }
}

/// Active context-compaction capability for a protocol driver and control mode.
/// Protocol-evidenced support without an isolated real-agent run stays marked
/// `experimental: true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionSupport {
    pub supported: bool,
    pub experimental: bool,
    pub reason: Option<String>,
}

/// Pure host capability query for active context compaction.
///
/// - Codex (`CodexAppServer`) Automatic: experimental (`thread/compact/start`)
/// - Pi / StepCode (`PiRpc`) Automatic: experimental (RPC `compact`, idle only)
/// - Claude Code (`ClaudeStreamJson`) Automatic: experimental (`/compact` turn)
/// - Claude Code Fine / SummaryOnly: unsupported (`--disable-slash-commands`)
/// - ACP (`Acp`): unsupported (no standard ACP compaction RPC method)
pub fn compaction_support(
    driver: crate::agent_config::ControlDriver,
    mode: crate::NativeControlMode,
) -> CompactionSupport {
    use crate::{NativeControlMode, agent_config::ControlDriver};
    match (driver, mode) {
        (ControlDriver::CodexAppServer, NativeControlMode::Automatic) => CompactionSupport {
            supported: true,
            experimental: true,
            reason: Some(
                "实验性：通过 Codex app-server `thread/compact/start` 主动压缩当前线程上下文。"
                    .into(),
            ),
        },
        (
            ControlDriver::CodexAppServer,
            NativeControlMode::Fine | NativeControlMode::SummaryOnly,
        ) => CompactionSupport {
            supported: false,
            experimental: false,
            reason: Some("Codex 当前仅在自动模式下支持运行与主动压缩上下文。".into()),
        },
        (ControlDriver::PiRpc, NativeControlMode::Automatic) => CompactionSupport {
            supported: true,
            experimental: true,
            reason: Some(
                "实验性：在会话空闲时通过 Pi RPC `compact` 主动压缩当前上下文。".into(),
            ),
        },
        (ControlDriver::PiRpc, NativeControlMode::Fine | NativeControlMode::SummaryOnly) => {
            CompactionSupport {
                supported: false,
                experimental: false,
                reason: Some("Pi RPC 当前仅在自动模式下支持运行与主动压缩上下文。".into()),
            }
        }
        (ControlDriver::ClaudeStreamJson, NativeControlMode::Automatic) => CompactionSupport {
            supported: true,
            experimental: true,
            reason: Some(
                "实验性：在自动模式下通过 `/compact` 维护轮次主动压缩 Claude Code 上下文。"
                    .into(),
            ),
        },
        (ControlDriver::ClaudeStreamJson, NativeControlMode::Fine) => CompactionSupport {
            supported: false,
            experimental: false,
            reason: Some(
                "Claude Code 精细模式启用 `--disable-slash-commands`，暂不支持通过 `/compact` 主动压缩上下文；将保留当前上下文。"
                    .into(),
            ),
        },
        (ControlDriver::ClaudeStreamJson, NativeControlMode::SummaryOnly) => CompactionSupport {
            supported: false,
            experimental: false,
            reason: Some(
                "纯总结受限启动启用 `--disable-slash-commands`，不支持主动压缩上下文。".into(),
            ),
        },
        (ControlDriver::Acp, _) => CompactionSupport {
            supported: false,
            experimental: false,
            reason: Some(
                "ACP 协议当前无标准主动压缩上下文接口，暂不支持主动压缩；将保留当前上下文。"
                    .into(),
            ),
        },
    }
}

impl fmt::Debug for ChannelRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Trusted Pi/Step launch intent, never deserialized from HTTP. The caller
/// resolves argv (`--mode rpc --session-id UUID -e FILE [--model MODEL]`),
/// writes the private Lab extension and injects bridge credentials through the
/// child environment. No shell, global configuration or recent-session lookup.
#[derive(Clone, PartialEq, Eq)]
pub struct PiRpcLaunch {
    /// Canonical UUID generated and registered by Lab, for both new and resume.
    pub native_session: NativeSessionId,
    /// Optional argv model override; `None` preserves the native default.
    pub model: Option<String>,
    /// Applied through set_thinking_level and read back before accepting input.
    pub requested_effort: Option<String>,
    /// An existing extension file beneath `ChannelLaunch.private_state`.
    pub extension_file: PathBuf,
    /// Requires `--no-tools --no-mcp`. Actual tool isolation is unverified and
    /// does not itself authorize SummaryOnly or Fine in the collaboration layer.
    pub summary_only: bool,
    /// Deadline for the initial `get_state` response; defaults to 30 seconds.
    pub handshake_timeout: Duration,
    /// Explicit user/Project MCP configuration files to check for an existing
    /// `prismlab` name. The driver never discovers a user's configuration path.
    pub mcp_config_paths: Vec<PathBuf>,
    /// Exact registered native record, required with `resume_native`. Pi can
    /// create a new session for a missing UUID, so identity alone is not proof
    /// of recovery. Only this file's metadata is checked, never other sessions.
    pub resume_record: Option<PathBuf>,
}

impl PiRpcLaunch {
    pub fn new(native_session: NativeSessionId, extension_file: PathBuf) -> Self {
        Self {
            native_session,
            model: None,
            requested_effort: None,
            extension_file,
            summary_only: false,
            handshake_timeout: Duration::from_secs(30),
            mcp_config_paths: Vec::new(),
            resume_record: None,
        }
    }
}

impl fmt::Debug for PiRpcLaunch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PiRpcLaunch")
            .field("summary_only", &self.summary_only)
            .field("handshake_timeout", &self.handshake_timeout)
            .field("resuming", &self.resume_record.is_some())
            .finish_non_exhaustive()
    }
}

/// Trusted ACP options produced by the launch resolver from catalog data;
/// never deserialized from an HTTP request. Permissions belong to the
/// resolved argv/configuration. Debug omits commands, arguments, environment values
/// and paths, which may carry the Lab bridge capability token.
#[derive(Clone, PartialEq, Eq)]
pub struct AcpLaunch {
    /// Catalog identity such as `opencode`. Diagnostic data, not authority.
    pub agent: String,
    /// Explicit model for peers configured through session config options.
    /// None preserves the peer's original/default model and the argv contract.
    pub requested_model: Option<String>,
    /// A catalog-evidenced session/set_model fallback. Direct callers keep
    /// configOptions-only selection unless they deliberately opt in.
    pub legacy_model_selection: bool,
    /// Native advertised mode used by a reviewed bypass recipe (e.g. Devin
    /// `bypass`). This is not a Lab control mode or a Fine-mode capability.
    pub requested_mode: Option<String>,
    /// Kiro V3's fixed process-local allow-all preset on new/load; never an
    /// arbitrary vendor payload supplied by a page.
    pub kiro_policy_preset: bool,
    /// CodeBuddy per-session `mode=bypassPermissions` handshake; enabled only
    /// in Automatic mode so Fine mode never bypasses native approvals.
    pub codebuddy_bypass: bool,
    /// Grok Build per-session `_meta.yoloMode` override on `session/new`,
    /// `session/load`, and `session/resume`. `Some(true)` reinforces
    /// `--always-approve` in Automatic mode; `Some(false)` ensures Fine mode
    /// asks even when `~/.grok/config.toml` enables `[ui] yolo = true`.
    pub grok_yolo_mode: Option<bool>,
    /// Grok Build process-only opt-out of foreign Claude/Cursor/Codex MCP
    /// auto-import when Lab on-demand MCP loading is enabled.
    pub grok_disable_foreign_mcp: bool,
    /// Exact native thought-level selector value. No shared guessed enum.
    pub requested_effort: Option<String>,
    /// True when model selection came from launch CLI arguments rather than
    /// ACP session selectors, so live model switches require restarting.
    pub cli_model_args: bool,
    /// A model choice bound to the native session because this peer restores
    /// its saved model instead of applying CLI overrides on load.
    pub model_binding: Option<AcpModelBinding>,
    /// Antigravity's resolved auth path for this launch; `None` keeps the
    /// direct ACP caller's existing automatic behavior.
    pub antigravity_auth: Option<AntigravityAuthMode>,
    /// Exact restoration method; direct callers retain session/load by default.
    pub resume_method: AcpResumeMethod,
    /// A generated per-launch DSH permission patch. The catalog policy checks
    /// both this JSON patch and its adjacent .mjs plugin before spawning.
    pub permission_patch: Option<PathBuf>,
    /// Reviewed Amp bridge setup: local CLI transport, no latest-thread
    /// inheritance, and acknowledged local/bypass session options before input.
    pub amp_session_options: bool,
    /// Opt in to merging the catalog's OpenCode permission patch into the
    /// inherited `OPENCODE_CONFIG_CONTENT` at process launch. False preserves
    /// the literal environment override contract of direct ACP callers.
    pub opencode_permission_overlay: bool,
    /// MCP servers of OpenCode's own configuration that this process starts
    /// with turned off, through the same overlay (`mcp.<name>.enabled`).
    /// Empty leaves the configuration as it is. Ignored without the overlay.
    pub disabled_mcp: Vec<String>,
    /// stdio MCP servers passed in `session/new`, `session/load` or `session/resume` (the Lab
    /// `prismlab` bridge in practice). They apply only to that native session
    /// and never change the agent's own configuration.
    pub mcp_servers: Vec<AcpMcpServer>,
    /// The Lab tools are reached through the bundled bridge executable as a
    /// shell command (`PRISMLAB_CLI`) rather than an MCP server: each prompt
    /// then starts with the fixed Lab-written usage guidance. The bridge
    /// environment itself is part of the launch environment, never of argv.
    pub lab_shell_cli: bool,
    /// Bound for each handshake request (`initialize`, `session/new`, `session/resume`),
    /// measured from when it was queued. `session/load` uses `replay.timeout`.
    pub handshake_timeout: Duration,
    pub replay: AcpReplayLimits,
    /// The exact native record that must exist as a regular file before
    /// `session/load` is sent, for agents whose load reports success for an
    /// unknown session. Only this path is checked; no other session is read.
    pub resume_record: Option<PathBuf>,
}

impl AcpLaunch {
    /// Reference defaults: 30 s handshake and the replay bounds below.
    pub fn new(agent: impl Into<String>) -> Self {
        Self {
            agent: agent.into(),
            requested_model: None,
            legacy_model_selection: false,
            requested_mode: None,
            kiro_policy_preset: false,
            codebuddy_bypass: false,
            grok_yolo_mode: None,
            grok_disable_foreign_mcp: false,
            requested_effort: None,
            cli_model_args: false,
            model_binding: None,
            antigravity_auth: None,
            resume_method: AcpResumeMethod::Load,
            permission_patch: None,
            amp_session_options: false,
            opencode_permission_overlay: false,
            disabled_mcp: Vec::new(),
            mcp_servers: Vec::new(),
            lab_shell_cli: false,
            handshake_timeout: Duration::from_secs(30),
            replay: AcpReplayLimits::default(),
            resume_record: None,
        }
    }
}

impl fmt::Debug for AcpLaunch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AcpLaunch")
            .field("agent", &self.agent)
            .field("model_requested", &self.requested_model.is_some())
            .field("legacy_model_selection", &self.legacy_model_selection)
            .field("mode_requested", &self.requested_mode.is_some())
            .field("kiro_policy_preset", &self.kiro_policy_preset)
            .field("codebuddy_bypass", &self.codebuddy_bypass)
            .field("grok_yolo_mode", &self.grok_yolo_mode)
            .field("grok_disable_foreign_mcp", &self.grok_disable_foreign_mcp)
            .field("model_binding", &self.model_binding.is_some())
            .field("resume_method", &self.resume_method)
            .field("permission_patch", &self.permission_patch.is_some())
            .field("amp_session_options", &self.amp_session_options)
            .field(
                "opencode_permission_overlay",
                &self.opencode_permission_overlay,
            )
            .field("disabled_mcp", &self.disabled_mcp.len())
            .field("mcp_servers", &self.mcp_servers)
            .field("lab_shell_cli", &self.lab_shell_cli)
            .field("handshake_timeout", &self.handshake_timeout)
            .field("replay", &self.replay)
            .field("resume_record", &self.resume_record.is_some())
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpResumeMethod {
    Load,
    Resume,
}

#[derive(Clone, PartialEq, Eq)]
pub struct AcpModelBinding {
    /// None records native inheritance, not a guessed effective model.
    pub model: Option<String>,
}

impl fmt::Debug for AcpModelBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AcpModelBinding")
            .field("explicit_model", &self.model.is_some())
            .finish()
    }
}

/// One stdio MCP server for an ACP session (`McpServerStdio`).
#[derive(Clone, PartialEq, Eq)]
pub struct AcpMcpServer {
    pub name: String,
    pub command: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl fmt::Debug for AcpMcpServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AcpMcpServer")
            .field("name", &self.name)
            .field("argument_count", &self.args.len())
            .field("environment_count", &self.env.len())
            .finish_non_exhaustive()
    }
}

/// History replayed during `session/load` is never surfaced as turn events.
/// Exceeding any bound, or replay for another session, fails the resume
/// instead of truncating it. Ready is reported only after the load response
/// and a quiet period without further updates, within `timeout`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcpReplayLimits {
    pub max_events: usize,
    pub max_bytes: usize,
    pub timeout: Duration,
    pub quiet_period: Duration,
}

impl Default for AcpReplayLimits {
    fn default() -> Self {
        Self {
            max_events: 4096,
            max_bytes: 8 * 1024 * 1024,
            timeout: Duration::from_secs(30),
            quiet_period: Duration::from_millis(100),
        }
    }
}

/// Facts from the agent's `initialize` response. Bounded identifiers only;
/// vendor `_meta` data is never read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpAgentInfo {
    pub protocol_version: u16,
    pub load_session: bool,
    pub resume_session: bool,
    pub prompt_image: bool,
    pub prompt_audio: bool,
    pub prompt_embedded_context: bool,
    pub mcp_http: bool,
    pub mcp_sse: bool,
    /// Advertised `authMethods` ids. PrismLab never calls `authenticate`.
    pub auth_methods: Vec<String>,
    #[serde(default)]
    pub auth_method_details: Vec<AcpAuthMethod>,
    #[serde(default)]
    pub supports_logout: bool,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcpAuthKind {
    Agent,
    Terminal,
    EnvVar,
    Unknown,
}

/// Only display metadata. No native command, environment value or vendor
/// `_meta` field is retained, and no authentication operation is performed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpAuthMethod {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub kind: AcpAuthKind,
    pub terminal_args: Vec<String>,
    pub env_vars: Vec<AcpAuthEnvironment>,
    pub credential_link: Option<String>,
}

impl fmt::Debug for AcpAuthMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AcpAuthMethod")
            .field("kind", &self.kind)
            .field("terminal_args", &self.terminal_args.len())
            .field("env_vars", &self.env_vars.len())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AcpAuthEnvironment {
    pub name: String,
    pub label: Option<String>,
    pub secret: bool,
    pub optional: bool,
}

/// A trusted launch resolver supplies arguments/configuration; HTTP requests
/// must not be deserialized directly into this internal process capability.
#[derive(Clone)]
pub struct ChannelLaunch {
    pub lab_session: SessionId,
    pub attempt: String,
    pub instance: InstanceId,
    pub runtime: ChannelRuntime,
    pub runtime_version: String,
    pub executable: PathBuf,
    pub arguments: Vec<OsString>,
    pub environment: Vec<(OsString, OsString)>,
    pub cwd: PathBuf,
    pub private_state: PathBuf,
    /// Exact native identity already validated against a Lab registration.
    pub resume_native: Option<NativeSessionId>,
    /// Native thread configuration, not arbitrary protocol fields. Identity,
    /// cwd, input, history and resume selectors cannot be overridden here.
    pub codex_thread_options: Map<String, Value>,
    pub limits: ProcessLimits,
}

impl fmt::Debug for ChannelLaunch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChannelLaunch")
            .field("runtime", &self.runtime)
            .field("resuming", &self.resume_native.is_some())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelLaunchDenied;

/// A separate executable/configuration authorization gate. Selecting an agent
/// or accepting a chat message does not by itself grant this authority.
pub trait ChannelLaunchPolicy {
    fn authorize_channel(&self, launch: &ChannelLaunch) -> Result<(), ChannelLaunchDenied>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelTurnOutcome {
    Completed,
    Failed,
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelPermissionDecision {
    AllowOnce,
    Deny,
}

/// Native plan progress is display data, never a Lab task or authorization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelPlanStepStatus {
    Pending,
    InProgress,
    Completed,
}

#[derive(Clone, PartialEq, Eq)]
pub struct ChannelPlanStep {
    pub text: String,
    pub status: ChannelPlanStepStatus,
}

impl fmt::Debug for ChannelPlanStep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChannelPlanStep")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// Display/policy grouping of a native turn failure. It never changes the
/// failure itself: every category is still a failed turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnErrorCategory {
    AuthRequired,
    ModelUnavailable,
    QuotaExceeded,
    RateLimited,
    UpstreamTransient,
    Other,
}

impl TurnErrorCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AuthRequired => "auth_required",
            Self::ModelUnavailable => "model_unavailable",
            Self::QuotaExceeded => "quota_exceeded",
            Self::RateLimited => "rate_limited",
            Self::UpstreamTransient => "upstream_transient",
            Self::Other => "other",
        }
    }
}

/// A native model-request retry observed in this turn. Unknown counters remain
/// absent; these are the Agent's retries, separate from Lab's task retries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct NativeRetryProgress {
    pub attempt: Option<u32>,
    pub max_attempts: Option<u32>,
    pub phase: NativeRetryPhase,
    pub reason: TurnErrorCategory,
    pub wait_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeRetryPhase {
    Waiting,
    Retrying,
}

impl NativeRetryPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Retrying => "retrying",
        }
    }
}

/// Origin of the error explanation. Turn failures prefer native terminal text,
/// then stderr, then code only; startup transport/codec diagnoses use Local.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnErrorSource {
    Native,
    Stderr,
    /// A fixed Lab transport/codec diagnosis, not native error text.
    Local,
    None,
}

impl TurnErrorSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Stderr => "stderr",
            Self::Local => "local",
            Self::None => "none",
        }
    }
}

/// A native channel's failure reason, scoped by TurnError or StartupFailed.
/// `message` already has the launch environment
/// values (literal, JSON-escaped and URL-encoded) replaced, control characters
/// removed and a safety bound applied, but it is *not* line-redacted: the
/// owning actor must apply its redaction exit before storing or showing it.
/// No raw native frame is retained.
#[derive(Clone, PartialEq, Eq)]
pub struct NativeTurnError {
    /// Stable identifier of the failure path, e.g. `codex_turn_failed`.
    pub code: &'static str,
    pub category: TurnErrorCategory,
    pub source: TurnErrorSource,
    pub message: Option<String>,
    /// The safety bound dropped part of the error text.
    pub truncated: bool,
}

impl fmt::Debug for NativeTurnError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeTurnError")
            .field("code", &self.code)
            .field("category", &self.category)
            .field("source", &self.source)
            .field("message", &self.message.as_ref().map(|_| "<redacted>"))
            .field("truncated", &self.truncated)
            .finish()
    }
}

/// The model a native handshake itself reported for this session: Codex
/// `thread/start`/`thread/resume` results carry `model` and `modelProvider`,
/// Claude `system/init` carries `model`, an ACP `session/new`/`session/load`
/// result its session model (`models.currentModelId` or the model config
/// option, no provider), the Pi `get_state` handshake its `model.id` and
/// `model.provider`. A resumed session reports the model it continues with,
/// which may differ from the Agent's current default. Plain bounded
/// identifiers only;
/// `None` where the protocol reported nothing. It names what the Agent says it
/// selected, not that a request has reached that model or endpoint.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NativeModelReport {
    pub model: Option<String>,
    pub provider: Option<String>,
    pub reasoning_effort: Option<String>,
}

/// Bounded native selector metadata from an already opened Lab session.
/// No endpoint, credentials, arbitrary config or model request is retained.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NativeReasoningOptions {
    pub model: Option<String>,
    pub current: Option<String>,
    pub options: Vec<NativeReasoningChoice>,
    /// False means the current native model/session exposed no selector.
    pub selectable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NativeReasoningChoice {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeModelMenuSource {
    ConfigOptions,
    SessionModels,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeModelOptions {
    pub current: Option<String>,
    pub options: Vec<NativeModelMenuChoice>,
    pub source: NativeModelMenuSource,
    pub selectable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeModelMenuChoice {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeModeMenuSource {
    ConfigOptions,
    SessionModes,
}

/// Native Agent mode metadata, independent of Automatic/Fine/SummaryOnly.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeModeOptions {
    pub current: Option<String>,
    pub options: Vec<NativeModelMenuChoice>,
    pub source: NativeModeMenuSource,
}

/// One native request: Pi select/input primitives, or the complete Codex
/// question set. A form is answered atomically, never one native write per field.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChannelQuestionInput {
    Select {
        options: Vec<String>,
    },
    Input {
        placeholder: Option<String>,
    },
    Form {
        questions: Vec<ChannelQuestionField>,
    },
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChannelQuestionField {
    pub id: String,
    pub header: String,
    pub question: String,
    pub options: Option<Vec<ChannelQuestionOption>>,
    pub allow_other: bool,
}

#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ChannelQuestionOption {
    pub label: String,
    pub description: String,
}

impl fmt::Debug for ChannelQuestionField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ChannelQuestionField(<redacted>)")
    }
}

impl fmt::Debug for ChannelQuestionOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ChannelQuestionOption(<redacted>)")
    }
}

impl fmt::Debug for ChannelQuestionInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ChannelQuestionInput(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum ChannelQuestionAnswer {
    /// Index into the actual request's options; display redaction never
    /// changes the native value associated with that index.
    Select(usize),
    Text(String),
    Form(std::collections::BTreeMap<String, Vec<String>>),
    Cancel,
}

impl fmt::Debug for ChannelQuestionAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ChannelQuestionAnswer(<redacted>)")
    }
}

/// Status of an explicitly reported native background work item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeBackgroundStatus {
    Running,
    Completed,
    Failed,
    Stopped,
    Unknown,
}

impl NativeBackgroundStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Stopped)
    }
}

/// Public lifecycle identifiers only: no child prompt, summary, output file,
/// command, PID or transcript is read to supplement this observation.
#[derive(Clone, PartialEq, Eq)]
pub struct NativeBackgroundTaskUpdate {
    pub native_task_id: String,
    pub status: NativeBackgroundStatus,
    pub task_type: Option<String>,
    pub tool_use_id: Option<String>,
    pub started: bool,
}

impl fmt::Debug for NativeBackgroundTaskUpdate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NativeBackgroundTaskUpdate(<redacted>)")
    }
}

#[derive(Clone)]
pub struct NativeBackgroundUpdate {
    pub task: Option<NativeBackgroundTaskUpdate>,
    pub incomplete: bool,
}

impl fmt::Debug for NativeBackgroundUpdate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NativeBackgroundUpdate(<redacted>)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeQuotaSource {
    CodexRateLimits,
    ClaudeRateLimitEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeQuotaStatus {
    Allowed,
    AllowedWarning,
    Rejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeQuotaScale {
    Percent,
    Fraction,
}

/// The native numeric spelling and unit; percentages are never budget tokens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeQuotaUtilization {
    pub value: String,
    pub scale: NativeQuotaScale,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeQuotaWindowUpdate {
    pub utilization: Option<NativeQuotaUtilization>,
    pub duration_minutes: Option<u64>,
    pub reset_at_ms: Option<u64>,
    pub status: Option<NativeQuotaStatus>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeQuotaCredits {
    pub has_credits: Option<bool>,
    pub unlimited: Option<bool>,
    /// Native balance has no currency field and cannot be counted as USD.
    pub balance: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeQuotaOverageUpdate {
    pub window: NativeQuotaWindowUpdate,
    pub in_use: Option<bool>,
    pub disabled_reason: Option<String>,
}

/// A sparse, passive report on one native connection. `bucket_id` is a quota
/// bucket, not an account or thread identity. Missing fields do not clear facts.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeQuotaUpdate {
    pub source: NativeQuotaSource,
    pub bucket_id: Option<String>,
    pub limit_name: Option<String>,
    pub model_alias: Option<String>,
    pub plan_type: Option<String>,
    pub primary: Option<NativeQuotaWindowUpdate>,
    pub secondary: Option<NativeQuotaWindowUpdate>,
    pub credits: Option<NativeQuotaCredits>,
    pub spend_control_reached: Option<bool>,
    pub reached_type: Option<String>,
    pub overage: Option<NativeQuotaOverageUpdate>,
    pub surpassed_threshold: Option<String>,
    pub native_event_id: Option<String>,
    pub incomplete: bool,
}

impl fmt::Debug for NativeQuotaUpdate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NativeQuotaUpdate(<redacted>)")
    }
}

/// Exact capability of the existing native owner; never a new-turn request.
#[derive(Clone, PartialEq, Eq)]
pub struct ChannelSteeringTarget {
    pub turn_key: String,
    pub native_session: NativeSessionId,
    pub native_turn: String,
}
impl fmt::Debug for ChannelSteeringTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ChannelSteeringTarget(<redacted>)")
    }
}

/// Content-bearing variants deliberately redact their Debug representation.
/// Assistant content is display data, never a dispatch/submission instruction.
#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
pub enum ChannelEvent {
    /// Control handshake permits input; Claude may announce its actual session
    /// only after the first input. This is not a native-session confirmation.
    InputReady,
    Ready {
        native_session: NativeSessionId,
        resumed: bool,
    },
    /// Passive startup status for this channel's exact, confirmed thread.
    McpStartupStatus {
        native_session: NativeSessionId,
        name: String,
        status: prismlab_runtime::codex::McpStartupStatus,
    },
    /// A non-blocking command catalogue query for this confirmed Pi session.
    /// Listed Skill commands are not evidence of invocation or execution.
    PiSkillsReported {
        native_session: NativeSessionId,
        report: crate::NativeSkillsReport,
    },
    /// A native background lifecycle can arrive after a model turn ended.
    /// It belongs to this exact native session, never to the current turn.
    NativeBackgroundUpdated {
        native_session: NativeSessionId,
        update: NativeBackgroundUpdate,
    },
    /// Passive connection/session-only quota facts, independent of model turns.
    NativeQuotaUpdated {
        native_session: NativeSessionId,
        update: NativeQuotaUpdate,
    },
    WriteCompleted {
        write_id: u64,
        turn_key: Option<String>,
        outcome: WriteOutcome,
    },
    SteeringWriteCompleted {
        write_id: u64,
        input_id: String,
        target: ChannelSteeringTarget,
        outcome: WriteOutcome,
    },
    SteeringAccepted {
        input_id: String,
        target: ChannelSteeringTarget,
    },
    SteeringRejected {
        input_id: String,
        target: ChannelSteeringTarget,
        code: i64,
    },
    InputAccepted {
        turn_key: String,
        native_turn: Option<String>,
    },
    TurnStarted {
        turn_key: String,
        native_turn: Option<String>,
    },
    AssistantText {
        turn_key: String,
        message_id: String,
        text: String,
        /// Deltas append; final snapshots replace the text of the same message.
        delta: bool,
    },
    /// Native thinking or a Codex reasoning summary. Codex raw reasoning
    /// content never enters this event. Snapshots replace the same item.
    Reasoning {
        turn_key: String,
        item_id: String,
        text: String,
        delta: bool,
        /// The native block/item ended. This flushes an unfinished final
        /// line without making a task outcome or a success claim. An empty
        /// completion uses `delta: true` to preserve prior text.
        completed: bool,
    },
    /// Latest native plan for this turn, replacing its previous steps.
    PlanUpdated {
        turn_key: String,
        steps: Vec<ChannelPlanStep>,
    },
    /// Allowlisted native usage for this turn, with `source: "upstream"`.
    /// `token_coverage` separately identifies an additive accounting window.
    /// Codex uses `native_turn` only with a trusted pre-turn baseline and no
    /// counter regression; a baseline inferred from its first `total-last`
    /// or a regressed counter is `unknown`. Its established display numbers
    /// retain those fallbacks under `scope: "turn_total"`, but they cannot be
    /// counted as a complete turn by a budget guard. Without a cumulative
    /// total, both scope and coverage are `last_request`. Missing values stay
    /// unknown, and replayed history supplies only a baseline.
    UsageUpdated {
        turn_key: String,
        usage: Value,
    },
    /// Latest native context-window reading of this session: tokens now in
    /// the context and the window, both exactly as reported. Display only,
    /// never budget usage. `turn_key: None` = a session report outside any
    /// turn (ACP late gauge, Codex resume replay). `used_tokens: None` = the
    /// runtime said the count is unknown (Pi after compaction).
    /// `window_tokens: None` = no window reported; never a Lab default.
    ContextUsage {
        turn_key: Option<String>,
        used_tokens: Option<u64>,
        window_tokens: Option<u64>,
    },
    /// The runtime completed a context compaction in this owned session.
    /// A key is present only when native protocol ownership identified the
    /// exact Lab turn; a session-only report never borrows the active key.
    /// This fact is independent of the latest context-window reading.
    ContextCompacted {
        turn_key: Option<String>,
    },
    /// An explicitly requested (or natively reported) context compaction
    /// failed. The session remains open with its previous context intact
    /// unless a separate transport fault occurred.
    CompactionFailed {
        reason: String,
    },
    ToolObserved {
        turn_key: String,
        item_id: String,
        name: String,
        completed: bool,
        payload: Value,
        /// Duration the runtime itself reported for a completed item (Codex/Pi
        /// `durationMs`). `None` when not reported; never a Lab measurement.
        duration_ms: Option<u64>,
    },
    /// A native output fragment for the same item as ToolObserved. Output is
    /// not a completion or success fact; final item snapshots are authoritative.
    ToolOutput {
        turn_key: String,
        item_id: String,
        name: String,
        text: String,
        delta: bool,
    },
    PermissionRequested {
        turn_key: String,
        request_id: String,
        /// Verified native tool identity within this turn, when provided.
        tool_item_id: Option<String>,
        kind: String,
        payload: Value,
    },
    PermissionResolved {
        turn_key: String,
        request_id: String,
    },
    QuestionRequested {
        turn_key: String,
        request_id: String,
        question: String,
        input: ChannelQuestionInput,
    },
    /// Native tool completion, turn termination or an explicit stop ended
    /// this request. A pipe-write receipt alone never produces this event.
    QuestionClosed {
        turn_key: String,
        request_id: String,
    },
    /// The question cannot be faithfully represented. No invented answer or
    /// cancellation is sent; the owner must close/reconcile the blocked turn.
    QuestionUnsupported {
        turn_key: String,
    },
    /// An explicit stop reached the abort path, but releasing the blocked
    /// native dialog failed or its write is uncertain. Close the owned
    /// process within the normal close budget and retain reconciliation.
    QuestionStopFailed {
        turn_key: String,
    },
    /// The complete result string from an input-associated Claude final frame.
    /// ACP/Pi have no such frame: at a completed turn the driver synthesizes
    /// it from the assistant text after the turn's last tool call event (all
    /// assistant text when there was none). This is native output, not a Lab
    /// submission or an acceptance decision.
    FinalResult {
        turn_key: String,
        outcome: ChannelTurnOutcome,
        result: Option<String>,
    },
    /// Emitted exactly once, immediately before every `TurnEnded` whose
    /// outcome is `Failed`, with the reason the driver observed for that turn
    /// (terminal error text, else stderr error lines, else only the code).
    /// Classification is display data only; the turn is failed either way.
    TurnError {
        turn_key: String,
        error: NativeTurnError,
    },
    TurnEnded {
        turn_key: String,
        outcome: ChannelTurnOutcome,
        /// Upstream usage only. Missing values are unknown, not zero cost.
        /// Claude reports per-turn `tokens` and its session-cumulative
        /// `total_cost_usd` as `session_cost_usd` (`cost_usd: null`); the
        /// owning actor derives the turn cost from its stored snapshots. Pi
        /// sums the turn's assistant messages (`turn_total`); ACP reports the
        /// `session/prompt` result usage as `last_message`.
        usage: Option<Value>,
    },
    ProcessExited(ProcessExit),
    /// The handshake or exact restoration failed before input became ready.
    /// The owner must reconcile/close this attempt; it must not keep showing
    /// a pending startup or silently create a replacement session.
    StartupFailed {
        code: &'static str,
        /// An explicit native error reply or fixed local transport/codec
        /// diagnosis, with its source preserved and the same bounded redaction
        /// as turn failures. This is session/attempt evidence, not a ChatTurn.
        /// The actor applies its final redaction before storing or showing it.
        error: Option<NativeTurnError>,
    },
    /// Stable diagnostic category; never an argv, prompt or raw stderr string.
    Diagnostic {
        code: &'static str,
    },
    /// Retained for the owning actor's explicit reconciliation policy. Do not
    /// send raw frames to UI/logs without deciding their data boundary.
    Unassociated {
        payload: Value,
    },
    /// A live settings change requested on an already running channel was
    /// rejected asynchronously by the native runtime without terminating it.
    LiveSettingRejected {
        categories: Vec<String>,
        reason: Option<String>,
    },
    /// A running channel updated its native model / reasoning effort live.
    RuntimeModelUpdated(NativeModelReport),
    /// A running channel reported or updated its native slash commands.
    NativeCommandsUpdated {
        commands: Vec<NativeSlashCommand>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveSettingStatus {
    /// Applied immediately via the native control channel.
    AppliedNow,
    /// Queued cleanly for the next turn without restarting the session.
    NextTurn,
    /// Requires a process restart to take effect.
    RequiresRestart,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RuntimeSettingsUpdate {
    pub model: Option<String>,
    pub model_changed: bool,
    /// Default read from this instance's configuration, not its current live selection.
    pub fallback_default_model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub reasoning_effort_changed: bool,
    pub service_tier: Option<String>,
    pub service_tier_changed: bool,
    pub fallback_default_service_tier: Option<String>,
    pub fast_mode: Option<bool>,
    pub fast_mode_changed: bool,
    pub fallback_default_fast_mode: Option<bool>,
    pub ultracode: Option<bool>,
    pub ultracode_changed: bool,
    pub fallback_default_ultracode: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveSettingsOutcome {
    pub model: Option<LiveSettingStatus>,
    pub reasoning_effort: Option<LiveSettingStatus>,
    pub service_tier: Option<LiveSettingStatus>,
    pub fast_mode: Option<LiveSettingStatus>,
    pub ultracode: Option<LiveSettingStatus>,
    pub reason: Option<String>,
}

impl LiveSettingsOutcome {
    pub fn restart_categories(&self) -> Vec<String> {
        let mut categories = Vec::new();
        if self.model == Some(LiveSettingStatus::RequiresRestart) {
            categories.push("model".to_owned());
        }
        if self.reasoning_effort == Some(LiveSettingStatus::RequiresRestart) {
            categories.push("reasoning_effort".to_owned());
        }
        for (name, status) in [
            ("service_tier", self.service_tier),
            ("fast_mode", self.fast_mode),
            ("ultracode", self.ultracode),
        ] {
            if status == Some(LiveSettingStatus::RequiresRestart) {
                categories.push(name.into());
            }
        }
        categories
    }

    pub fn requires_restart(&self) -> bool {
        self.model == Some(LiveSettingStatus::RequiresRestart)
            || self.reasoning_effort == Some(LiveSettingStatus::RequiresRestart)
            || [self.service_tier, self.fast_mode, self.ultracode]
                .contains(&Some(LiveSettingStatus::RequiresRestart))
    }

    pub fn applied_any_live(&self) -> bool {
        matches!(
            self.model,
            Some(LiveSettingStatus::AppliedNow | LiveSettingStatus::NextTurn)
        ) || matches!(
            self.reasoning_effort,
            Some(LiveSettingStatus::AppliedNow | LiveSettingStatus::NextTurn)
        ) || [self.service_tier, self.fast_mode, self.ultracode]
            .iter()
            .any(|status| {
                matches!(
                    status,
                    Some(LiveSettingStatus::AppliedNow | LiveSettingStatus::NextTurn)
                )
            })
    }
}

impl fmt::Debug for ChannelEvent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InputReady => "ChannelEvent::InputReady",
            Self::Ready { .. } => "ChannelEvent::Ready",
            Self::McpStartupStatus { .. } => "ChannelEvent::McpStartupStatus(<redacted>)",
            Self::PiSkillsReported { .. } => "ChannelEvent::PiSkillsReported(<redacted>)",
            Self::NativeBackgroundUpdated { .. } => {
                "ChannelEvent::NativeBackgroundUpdated(<redacted>)"
            }
            Self::NativeQuotaUpdated { .. } => "ChannelEvent::NativeQuotaUpdated(<redacted>)",
            Self::WriteCompleted { .. } => "ChannelEvent::WriteCompleted",
            Self::SteeringWriteCompleted { .. } => "ChannelEvent::SteeringWriteCompleted",
            Self::SteeringAccepted { .. } => "ChannelEvent::SteeringAccepted",
            Self::SteeringRejected { .. } => "ChannelEvent::SteeringRejected",
            Self::InputAccepted { .. } => "ChannelEvent::InputAccepted",
            Self::TurnStarted { .. } => "ChannelEvent::TurnStarted",
            Self::AssistantText { .. } => "ChannelEvent::AssistantText(<redacted>)",
            Self::Reasoning { .. } => "ChannelEvent::Reasoning(<redacted>)",
            Self::PlanUpdated { .. } => "ChannelEvent::PlanUpdated(<redacted>)",
            Self::UsageUpdated { .. } => "ChannelEvent::UsageUpdated(<redacted>)",
            Self::ContextUsage { .. } => "ChannelEvent::ContextUsage",
            Self::ContextCompacted { .. } => "ChannelEvent::ContextCompacted",
            Self::CompactionFailed { .. } => "ChannelEvent::CompactionFailed(<redacted>)",
            Self::ToolObserved { .. } => "ChannelEvent::ToolObserved(<redacted>)",
            Self::ToolOutput { .. } => "ChannelEvent::ToolOutput(<redacted>)",
            Self::PermissionRequested { .. } => "ChannelEvent::PermissionRequested(<redacted>)",
            Self::PermissionResolved { .. } => "ChannelEvent::PermissionResolved",
            Self::QuestionRequested { .. } => "ChannelEvent::QuestionRequested(<redacted>)",
            Self::QuestionClosed { .. } => "ChannelEvent::QuestionClosed",
            Self::QuestionUnsupported { .. } => "ChannelEvent::QuestionUnsupported",
            Self::QuestionStopFailed { .. } => "ChannelEvent::QuestionStopFailed",
            Self::FinalResult { .. } => "ChannelEvent::FinalResult(<redacted>)",
            Self::TurnError { .. } => "ChannelEvent::TurnError(<redacted>)",
            Self::TurnEnded { .. } => "ChannelEvent::TurnEnded",
            Self::ProcessExited(_) => "ChannelEvent::ProcessExited",
            Self::StartupFailed { code, .. } => code,
            Self::Diagnostic { code } => code,
            Self::Unassociated { .. } => "ChannelEvent::Unassociated(<redacted>)",
            Self::LiveSettingRejected { .. } => "ChannelEvent::LiveSettingRejected(<redacted>)",
            Self::RuntimeModelUpdated(_) => "ChannelEvent::RuntimeModelUpdated",
            Self::NativeCommandsUpdated { .. } => "ChannelEvent::NativeCommandsUpdated",
        })
    }
}

#[derive(Debug)]
pub struct ChannelShutdown {
    pub events: Vec<ChannelEvent>,
    pub leader_exit: Option<ProcessExit>,
    pub termination_error: Option<std::io::ErrorKind>,
    pub wait_error: Option<std::io::ErrorKind>,
    /// Leader exit and all transport streams drained, with neither termination
    /// nor wait errors. This does not prove every possible descendant exited.
    pub complete: bool,
    pub timed_out: bool,
    pub batch_limit_reached: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelError {
    LaunchDenied,
    InvalidLaunch,
    BridgeNameConflict,
    OpenCodeConfigurationInvalid,
    InvalidInput,
    NotReady,
    TurnActive,
    TurnNotActive,
    DuplicateTurn,
    UnknownPermission,
    UnknownQuestion,
    NeedsReconciliation,
    EntropyUnavailable,
    Unsupported,
    Protocol,
    Transport(TransportError),
    /// Retain this launch attempt and its admission slot until the runtime's
    /// registered owner reports closure through reconcile_startup_closure.
    StartupClosureUnconfirmed(prismlab_runtime::process::StartupClosureId),
}

impl fmt::Display for ChannelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::LaunchDenied => "native channel launch was not authorized",
            Self::InvalidLaunch => "invalid owned native channel launch plan",
            Self::BridgeNameConflict => "native MCP configuration already owns the prismlab name",
            Self::OpenCodeConfigurationInvalid => {
                "OpenCode OPENCODE_CONFIG_CONTENT is not a valid configuration object; native process was not started"
            }
            Self::InvalidInput => "invalid conversation input or turn identity",
            Self::NotReady => "native conversation is not ready",
            Self::TurnActive => "the previous native turn has not ended",
            Self::TurnNotActive => "the requested native turn is not active",
            Self::DuplicateTurn => "the conversation turn was already submitted",
            Self::UnknownPermission => "native permission request is no longer pending",
            Self::UnknownQuestion => "native user question is no longer pending",
            Self::NeedsReconciliation => "native channel requires reconciliation before more input",
            Self::EntropyUnavailable => "could not create a native input identity",
            Self::Unsupported => "operation is not supported for this native channel or launch mode",
            Self::Protocol => "native conversation protocol could not be reconciled",
            Self::Transport(_) => "native conversation transport failed",
            Self::StartupClosureUnconfirmed(_) => "failed native startup requires owned closure reconciliation",
        })
    }
}

impl Error for ChannelError {}

impl From<TransportError> for ChannelError {
    fn from(value: TransportError) -> Self {
        match value {
            TransportError::StartupClosureUnconfirmed(id) => Self::StartupClosureUnconfirmed(id),
            TransportError::StartupIdentityUnavailable => Self::EntropyUnavailable,
            error => Self::Transport(error),
        }
    }
}

#[cfg(test)]
mod compaction_support_tests {
    use super::*;
    use crate::{NativeControlMode, agent_config::ControlDriver};

    #[test]
    fn compaction_support_matrix_covers_all_drivers_and_modes() {
        for driver in [
            ControlDriver::CodexAppServer,
            ControlDriver::PiRpc,
            ControlDriver::ClaudeStreamJson,
        ] {
            let support = compaction_support(driver, NativeControlMode::Automatic);
            assert!(
                support.supported,
                "{driver:?} Automatic should be supported"
            );
            assert!(
                support.experimental,
                "{driver:?} Automatic should be labelled experimental"
            );
            assert!(
                support
                    .reason
                    .as_deref()
                    .is_some_and(|reason| reason.contains("实验性")),
                "{driver:?} Automatic should carry Chinese experimental notice"
            );
        }

        let claude_fine =
            compaction_support(ControlDriver::ClaudeStreamJson, NativeControlMode::Fine);
        assert!(!claude_fine.supported);
        assert!(!claude_fine.experimental);
        assert!(
            claude_fine
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("--disable-slash-commands"))
        );

        let claude_summary = compaction_support(
            ControlDriver::ClaudeStreamJson,
            NativeControlMode::SummaryOnly,
        );
        assert!(!claude_summary.supported);
        assert!(
            claude_summary
                .reason
                .as_deref()
                .is_some_and(|r| !r.is_empty())
        );

        for mode in [
            NativeControlMode::Automatic,
            NativeControlMode::Fine,
            NativeControlMode::SummaryOnly,
        ] {
            let acp = compaction_support(ControlDriver::Acp, mode);
            assert!(!acp.supported);
            assert!(!acp.experimental);
            assert!(
                acp.reason
                    .as_deref()
                    .is_some_and(|reason| reason.contains("ACP"))
            );
        }

        for driver in [ControlDriver::CodexAppServer, ControlDriver::PiRpc] {
            for mode in [NativeControlMode::Fine, NativeControlMode::SummaryOnly] {
                let unsupported = compaction_support(driver, mode);
                assert!(!unsupported.supported);
                assert!(unsupported.reason.as_deref().is_some_and(|r| !r.is_empty()));
            }
        }

        let failed = ChannelEvent::CompactionFailed {
            reason: "secret-token-should-redact".into(),
        };
        assert!(!format!("{failed:?}").contains("secret-token"));
    }

    #[test]
    fn native_slash_command_parser_and_sanitizer_work_accurately() {
        assert_eq!(
            parse_native_slash_command("/compact"),
            Some(("compact", ""))
        );
        assert_eq!(
            parse_native_slash_command("  /compact 只保留架构决策  "),
            Some(("compact", "只保留架构决策"))
        );
        assert_eq!(
            parse_native_slash_command("/review main"),
            Some(("review", "main"))
        );
        assert_eq!(
            parse_native_slash_command("/skill:code-audit arg"),
            Some(("skill:code-audit", "arg"))
        );
        // Paths and non-commands must never be treated as slash commands.
        assert_eq!(parse_native_slash_command("/usr/bin/env"), None);
        assert_eq!(parse_native_slash_command("/src/app.ts"), None);
        assert_eq!(parse_native_slash_command("/"), None);
        assert_eq!(parse_native_slash_command("/123"), None);
        assert_eq!(parse_native_slash_command("hello /compact"), None);

        let cleaned = sanitize_native_commands(vec![
            NativeSlashCommand {
                name: "/compact".into(),
                description: "".into(),
                argument_hint: Some("[focus]".into()),
                kind: "command".into(),
            },
            NativeSlashCommand {
                name: "__internal_probe".into(),
                description: "hidden".into(),
                argument_hint: None,
                kind: "command".into(),
            },
            NativeSlashCommand {
                name: "clear".into(),
                description: "destructive".into(),
                argument_hint: None,
                kind: "command".into(),
            },
            NativeSlashCommand {
                name: "model".into(),
                description: "handled by workbench".into(),
                argument_hint: None,
                kind: "command".into(),
            },
            NativeSlashCommand {
                name: "review".into(),
                description: "Review git changes".into(),
                argument_hint: Some("[branch]".into()),
                kind: "command".into(),
            },
            NativeSlashCommand {
                name: "REVIEW".into(),
                description: "duplicate".into(),
                argument_hint: None,
                kind: "skill".into(),
            },
        ]);
        assert_eq!(cleaned.len(), 2);
        assert_eq!(cleaned[0].name, "compact");
        assert!(!cleaned[0].description.is_empty());
        assert_eq!(cleaned[0].argument_hint.as_deref(), Some("[focus]"));
        assert_eq!(cleaned[1].name, "review");
        assert_eq!(cleaned[1].description, "Review git changes");
        assert_eq!(cleaned[1].kind, "skill");
    }
}
