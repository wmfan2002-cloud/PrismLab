//! Trusted launch resolution for catalog Agents: a built-in or agents.d
//! custom entry becomes a `ChannelLaunch` for the generic ACP driver or the
//! pi-rpc driver (Pi).
//!
//! The inputs are catalog `control` data, an executable that discovery found
//! and the user authorized, and Lab-owned identities. Resolution starts no
//! process, uses no shell, reads no native configuration and never selects a
//! "latest" session. `CatalogLaunchPolicy` independently re-checks a resolved
//! launch against the recorded authorization before `SessionChannel::spawn`.

use std::{
    ffi::OsString,
    fmt, fs,
    path::{Path, PathBuf},
};

use prismlab_domain::{InstanceId, NativeSessionId, SessionId};
use serde::{Deserialize, Serialize, Serializer, ser::SerializeStruct};
use serde_json::Map;

use crate::{
    AcpLaunch, AcpMcpServer, AcpModelBinding, AcpResumeMethod, ChannelLaunch, ChannelLaunchDenied,
    ChannelLaunchPolicy, ChannelRuntime, NativeBridgeConfig, NativeCapabilities, NativeRuntime,
    agent_config::{
        AgentControl, AgentEntry, AntigravityAuthMode, AutoBypassAdapter, CapabilityStatus,
        CatalogEnvVar, ControlDriver, DiscoveredExecutable, DiscoveryDiagnostic,
        DiscoveryEnvironment, ExecutableSearchError, LabToolsStrategy, LocalDiscoveryFileSystem,
        ResumeModelPolicy, ResumeStrategy, discover_agent,
        discovery::{executable_candidates, node_program},
        probe_discovered_version, resolve_catalog_path,
    },
    native_profile::native_cli_path,
};

mod dsh;
pub(crate) mod model_binding;
pub use model_binding::check as check_catalog_resume_model;
mod pi;
pub use pi::{
    PiCatalogSession, load_pi_session_record, mark_pi_session_prompt, prepare_catalog_launch,
    rebind_empty_pi_session_record, save_empty_pi_session_record, save_pi_session_record,
};

/// The MCP server name of the Lab bridge in every runtime.
pub const LAB_BRIDGE_SERVER: &str = "prismlab";
const BRIDGE_URL: &str = "PRISMLAB_BRIDGE_URL";
const BRIDGE_TOKEN: &str = "PRISMLAB_BRIDGE_TOKEN";
/// `lab_tools: shell_cli` only: the absolute path of the bundled bridge
/// executable, which the Agent runs as a shell command.
const BRIDGE_CLI: &str = "PRISMLAB_CLI";
const MAX_MODEL: usize = 256;
const MAX_AGENT_ID: usize = 64;

/// Stable, non-sensitive refusal. `code` is for programs and logs, `reason`
/// for people; neither contains a path, argument, model or token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogLaunchError {
    ControlMissing,
    DriverDedicated,
    /// A pi-rpc entry without source evidence of the Pi extension interface
    /// and of the MCP files that could override the Lab bridge (Step Code).
    PiExtensionUnverified,
    ControlInvalid,
    AgentIdInvalid,
    AuthorizationStale,
    ExecutableMissing,
    ExecutableUnverified,
    PowerShellShimOnly,
    NodeMissing,
    ExecutableUnavailable,
    ExecutableUnsupported,
    ModelUnsupported,
    ModelInvalid,
    ReasoningUnsupported,
    ResumeUnsupported,
    ResumeRecordUnavailable,
    ResumeRecordMissing,
    ResumeModelChanged,
    ResumeModelUnregistered,
    LabToolsUnavailable,
    BridgeConfigUnavailable,
    BridgeNameConflict,
    PrivateStateUnavailable,
    InvalidLaunch,
    StartupClosureUnconfirmed(crate::StartupClosureId),
}

impl CatalogLaunchError {
    pub fn code(self) -> &'static str {
        match self {
            Self::ControlMissing => "catalog_control_missing",
            Self::DriverDedicated => "catalog_driver_dedicated",
            Self::PiExtensionUnverified => "catalog_pi_extension_unverified",
            Self::ControlInvalid => "catalog_control_invalid",
            Self::AgentIdInvalid => "catalog_agent_id_invalid",
            Self::AuthorizationStale => "catalog_authorization_stale",
            Self::ExecutableMissing => "catalog_executable_missing",
            Self::ExecutableUnverified => "catalog_executable_unverified",
            Self::PowerShellShimOnly => "catalog_powershell_shim_only",
            Self::NodeMissing => "catalog_node_missing",
            Self::ExecutableUnavailable => "catalog_executable_unavailable",
            Self::ExecutableUnsupported => "catalog_executable_unsupported",
            Self::ModelUnsupported => "catalog_model_unsupported",
            Self::ModelInvalid => "catalog_model_invalid",
            Self::ReasoningUnsupported => "catalog_reasoning_unsupported",
            Self::ResumeUnsupported => "catalog_resume_unsupported",
            Self::ResumeRecordUnavailable => "catalog_resume_record_unavailable",
            Self::ResumeRecordMissing => "catalog_resume_record_missing",
            Self::ResumeModelChanged => "catalog_resume_model_changed",
            Self::ResumeModelUnregistered => "catalog_resume_model_unregistered",
            Self::LabToolsUnavailable => "catalog_lab_tools_unavailable",
            Self::BridgeConfigUnavailable => "catalog_bridge_config_unavailable",
            Self::BridgeNameConflict => "catalog_bridge_name_conflict",
            Self::PrivateStateUnavailable => "catalog_private_state_unavailable",
            Self::InvalidLaunch => "catalog_launch_invalid",
            Self::StartupClosureUnconfirmed(_) => "catalog_startup_closure_unconfirmed",
        }
    }

    pub fn reason(self) -> &'static str {
        match self {
            Self::ControlMissing => "此 Agent 尚无控制协议，只能发现与配置；控制驱动待探测后确定。",
            Self::DriverDedicated => {
                "Claude/Codex 专用驱动只用于内置的 Claude Code 与 Codex 条目；自定义条目请使用 acp 驱动。"
            }
            Self::PiExtensionUnverified => {
                "此 Agent 走 pi-rpc 驱动，但目录没有它的扩展接口与 MCP 配置位置的源码证据（Step Code 目前只有 CLI 帮助）：Lab 无法确认私有扩展会被加载并注册 prismlab 桥，也无法检测同名服务冲突，暂不可启动。"
            }
            Self::ControlInvalid => {
                "目录中的控制模板不符合启动规则：命令只能含 {exe} 与固定参数，{model} 只能出现在 model_args；ACP 不使用 {session_id}，pi-rpc 须为 --mode rpc 与 --session-id {session_id}，且不能自带会话、扩展、模型或禁工具参数。"
            }
            Self::AgentIdInvalid => "目录标识超过驱动允许的 64 个字符或含不支持的字符。",
            Self::AuthorizationStale => {
                "已确认的可执行文件或启动参数与当前目录不一致，需要重新确认后才能启动。"
            }
            Self::ExecutableMissing => "未在 PATH 与目录声明的位置找到此 Agent 的可执行文件。",
            Self::ExecutableUnverified => {
                "找到了同名程序，但无法核实其入口（例如不是 npm 生成的 .cmd 垫片，或身份信号不足）；Lab 不经 shell 运行垫片。"
            }
            Self::PowerShellShimOnly => {
                "只找到 PowerShell 垫片（.ps1）。Lab 不以 -ExecutionPolicy Bypass 运行脚本，也不经 shell 启动；请改用提供 .exe 或 npm .cmd 入口的安装方式后重新检测。"
            }
            Self::NodeMissing => "此 npm 入口需要 Node.js，但未找到 node 可执行文件。",
            Self::ExecutableUnavailable => "发现路径暂时无法访问，请稍后重新检测。",
            Self::ExecutableUnsupported => {
                "已确认的入口不是可直接启动的程序（Lab 不运行 .cmd/.ps1/.bat 垫片）或已不存在。"
            }
            Self::ModelUnsupported => {
                "此 Agent 的目录没有模型参数；请清空模型以沿用原生默认，Lab 不会忽略所选模型。"
            }
            Self::ModelInvalid => {
                "模型名称不能为空、不能以 - 开头，且不能含空白、控制字符或花括号。"
            }
            Self::ReasoningUnsupported => {
                "此 Agent 的思考设置入口尚未接入；请沿用会话设置，或选择已接入的档位。"
            }
            Self::ResumeUnsupported => {
                "此 Agent 不支持精确恢复已登记的会话；Lab 不会以新会话代替恢复。"
            }
            Self::ResumeModelChanged => {
                "此 Agent 恢复会话时保留原模型，无法应用修改后的模型选择。请恢复该会话原来的模型选择，或在恢复入口确认为同一助手新建会话并附交接材料。"
            }
            Self::ResumeModelUnregistered => {
                "无法核对该原生会话最初的模型选择，尚未恢复。请核对 Lab 私有登记，或在恢复入口确认新建会话并附交接材料。"
            }
            Self::ResumeRecordUnavailable => "无法确定此会话的原生记录位置；未核对前不恢复。",
            Self::ResumeRecordMissing => {
                "已登记的原生会话记录文件不存在（可能已被删除或移动）；Lab 不会以同一 ID 新建会话冒充恢复。"
            }
            Self::LabToolsUnavailable => "Lab 工具桥的程序或连接信息无效，未启动。",
            Self::BridgeConfigUnavailable => {
                "无法确定此 Agent 会读取的 MCP 配置文件（例如 PI_CODING_AGENT_DIR 不是绝对路径，或没有用户目录），也就无法检测同名 prismlab 服务，未启动。"
            }
            Self::BridgeNameConflict => {
                "Agent 的 MCP 配置里已有名为 prismlab 的服务（即使已停用），会与 Lab 工具桥冲突；请在 Agent 配置中改名或移除后重试。"
            }
            Self::PrivateStateUnavailable => {
                "无法在 Lab 私有目录创建或读取本次启动所需的文件（扩展或会话登记），未启动。"
            }
            Self::InvalidLaunch => "启动所需的 Lab 会话、工作区或私有目录无效。",
            Self::StartupClosureUnconfirmed(_) => {
                "启动辅助进程的关闭尚待核对，原启动名额保持占用。"
            }
        }
    }
}

impl fmt::Display for CatalogLaunchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.reason())
    }
}

impl std::error::Error for CatalogLaunchError {}

/// Launch support computed from an entry's control recipe. It describes the
/// adapter, not whether an executable is installed or authorized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogLaunchSupport {
    /// Claude Code or Codex: started by their dedicated adapters.
    Dedicated,
    /// The ACP or pi-rpc driver can start it. `verified` stays false until a
    /// real Agent of this entry has passed both collaboration roles (R4).
    Launchable {
        verified: bool,
    },
    Blocked(CatalogLaunchError),
}

impl CatalogLaunchSupport {
    pub fn launchable(self) -> bool {
        matches!(self, Self::Launchable { .. })
    }
}

impl Serialize for CatalogLaunchSupport {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut view = serializer.serialize_struct("CatalogLaunchSupport", 4)?;
        match self {
            Self::Dedicated => {
                view.serialize_field("state", "dedicated")?;
                view.serialize_field("verified", &true)?;
                view.serialize_field("code", &None::<&str>)?;
                view.serialize_field("reason", "由 Claude Code / Codex 专用适配器启动。")?;
            }
            Self::Launchable { verified } => {
                view.serialize_field("state", "launchable")?;
                view.serialize_field("verified", verified)?;
                view.serialize_field("code", &None::<&str>)?;
                view.serialize_field(
                    "reason",
                    if *verified {
                        "可由 Lab 驱动启动；已有真实 Agent 验证记录。"
                    } else {
                        "可由 Lab 驱动启动（实验性）；尚未通过真实 Agent 协作验证。"
                    },
                )?;
            }
            Self::Blocked(error) => {
                view.serialize_field("state", "blocked")?;
                view.serialize_field("verified", &false)?;
                view.serialize_field("code", error.code())?;
                view.serialize_field("reason", error.reason())?;
            }
        }
        view.end()
    }
}

pub fn catalog_launch_support(entry: &AgentEntry) -> CatalogLaunchSupport {
    let Some(control) = &entry.control else {
        return CatalogLaunchSupport::Blocked(CatalogLaunchError::ControlMissing);
    };
    match control.driver {
        ControlDriver::ClaudeStreamJson if entry.id == "claude" => CatalogLaunchSupport::Dedicated,
        ControlDriver::CodexAppServer if entry.id == "codex" => CatalogLaunchSupport::Dedicated,
        ControlDriver::ClaudeStreamJson | ControlDriver::CodexAppServer => {
            CatalogLaunchSupport::Blocked(CatalogLaunchError::DriverDedicated)
        }
        ControlDriver::Acp | ControlDriver::PiRpc if !agent_id(&entry.id) => {
            CatalogLaunchSupport::Blocked(CatalogLaunchError::AgentIdInvalid)
        }
        ControlDriver::Acp | ControlDriver::PiRpc => {
            let recipe = if control.handshake_timeout().is_err() {
                Err(CatalogLaunchError::ControlInvalid)
            } else if control.driver == ControlDriver::Acp {
                acp_recipe(control)
            } else {
                pi::recipe(control)
            };
            match recipe {
                Ok(()) => CatalogLaunchSupport::Launchable {
                    verified: real_agent_verified(entry),
                },
                Err(error) => CatalogLaunchSupport::Blocked(error),
            }
        }
    }
}

/// Mode support for the instance page and the factory. Fine keeps the Agent's
/// normal permission behavior and omits the catalog's Automatic bypass recipe.
pub fn catalog_capabilities(entry: &AgentEntry) -> NativeCapabilities {
    match catalog_launch_support(entry) {
        CatalogLaunchSupport::Dedicated => {
            NativeCapabilities::for_runtime(if entry.id == "claude" {
                NativeRuntime::Claude
            } else {
                NativeRuntime::Codex
            })
        }
        CatalogLaunchSupport::Blocked(error) => NativeCapabilities {
            automatic: false,
            fine: false,
            summary_only: false,
            reason: error.reason().into(),
        },
        CatalogLaunchSupport::Launchable { .. }
            if entry
                .control
                .as_ref()
                .is_some_and(|control| control.driver == ControlDriver::PiRpc) =>
        {
            pi::capabilities(entry)
        }
        CatalogLaunchSupport::Launchable { .. } => {
            let fine = match entry.capabilities.pre_execution_approval.status {
                CapabilityStatus::Supported => {
                    "精细模式保留 Agent 原生权限规则；ACP 权限请求由 Lab 转交，未请求权限的工具调用不会逐项确认。"
                }
                CapabilityStatus::Unsupported => {
                    "精细模式保留 Agent 原生权限规则；该 Agent 的工具调用不会逐项确认。"
                }
                CapabilityStatus::Unknown => {
                    "精细模式保留 Agent 原生权限规则；逐项确认取决于 Agent 是否发出 ACP 权限请求。"
                }
            };
            let summary = "该 ACP Agent 尚无可用的无工具分叉，/btw 不可用。";
            let automatic = if catalog_native_bypass(entry) {
                "自动模式应用目录中的原生免审批配置；仍到达的原生请求由 Lab 自动批准并记录。"
            } else {
                "自动模式沿用 Agent 原生权限规则；仍到达的原生请求由 Lab 自动批准并记录。"
            };
            NativeCapabilities {
                automatic: true,
                fine: true,
                summary_only: false,
                reason: format!("{fine}{summary}{automatic}"),
            }
        }
    }
}

/// How an Agent avoids per-call approval prompts in Automatic mode
/// (2026-10-25 user decision), for display. Fine mode is unaffected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AutomaticApproval {
    /// Started with a native bypass: the dedicated Claude/Codex adapter, or
    /// catalog `auto_bypass` arguments or environment.
    NativeBypass,
    /// No native bypass is recorded: each native request the Agent still
    /// sends is approved once by the Lab and recorded.
    LabApprovesRequests,
    /// The protocol has no approval requests (Pi RPC).
    NoApprovalRequests,
    /// The entry cannot be launched.
    Unavailable,
}

impl AutomaticApproval {
    /// A short fixed label for capability lists.
    pub fn label(self) -> &'static str {
        match self {
            Self::NativeBypass => "自动模式 · 原生免审批",
            Self::LabApprovesRequests => "自动模式 · 无原生免审批参数，Lab 自动批准原生请求",
            Self::NoApprovalRequests => "自动模式 · 协议无审批请求",
            Self::Unavailable => "不可启动",
        }
    }
}

pub fn catalog_automatic_approval(entry: &AgentEntry) -> AutomaticApproval {
    match catalog_launch_support(entry) {
        CatalogLaunchSupport::Dedicated => AutomaticApproval::NativeBypass,
        CatalogLaunchSupport::Blocked(_) => AutomaticApproval::Unavailable,
        CatalogLaunchSupport::Launchable { .. } => match &entry.control {
            Some(control) if control.driver == ControlDriver::PiRpc => {
                AutomaticApproval::NoApprovalRequests
            }
            Some(control)
                if control.auto_bypass.as_ref().is_some_and(|bypass| {
                    !bypass.args.is_empty() || !bypass.env.is_empty() || bypass.adapter.is_some()
                }) =>
            {
                AutomaticApproval::NativeBypass
            }
            _ => AutomaticApproval::LabApprovesRequests,
        },
    }
}

fn catalog_native_bypass(entry: &AgentEntry) -> bool {
    catalog_automatic_approval(entry) == AutomaticApproval::NativeBypass
}

/// Coordinators need the Lab tools; `lab_tools: none` can only execute. The
/// shell client reaches the same role-scoped tools as the MCP bridges.
/// This is the adapter's per-launch channel capability, also used when
/// freezing executor resource choices. Actual provision is recorded from the
/// constructed launch, never inferred from this capability alone.
pub fn catalog_can_coordinate(entry: &AgentEntry) -> bool {
    match catalog_launch_support(entry) {
        CatalogLaunchSupport::Dedicated => true,
        CatalogLaunchSupport::Launchable { .. } => entry.control.as_ref().is_some_and(|control| {
            matches!(
                control.lab_tools,
                LabToolsStrategy::AcpSessionMcp
                    | LabToolsStrategy::PiExtension
                    | LabToolsStrategy::ShellCli
            )
        }),
        CatalogLaunchSupport::Blocked(_) => false,
    }
}

/// Whether a registered session can be restored exactly (and a process
/// therefore restarted without losing the conversation).
pub fn catalog_exact_resume(entry: &AgentEntry) -> bool {
    match catalog_launch_support(entry) {
        CatalogLaunchSupport::Dedicated => true,
        CatalogLaunchSupport::Launchable { .. } => entry.control.as_ref().is_some_and(|control| {
            matches!(
                control.resume,
                ResumeStrategy::AcpLoad | ResumeStrategy::AcpResume | ResumeStrategy::SessionIdArg
            )
        }),
        CatalogLaunchSupport::Blocked(_) => false,
    }
}

/// Explicit models use the recipe's argv or ACP session configuration, and
/// must be plain names. Checked when an instance is saved and again at launch.
pub fn check_catalog_model(
    entry: &AgentEntry,
    model: Option<&str>,
) -> Result<(), CatalogLaunchError> {
    let Some(model) = model else {
        return Ok(());
    };
    if entry
        .control
        .as_ref()
        .is_none_or(|control| control.model_args.is_empty() && control.driver != ControlDriver::Acp)
    {
        return Err(CatalogLaunchError::ModelUnsupported);
    }
    if !valid_model(model) {
        return Err(CatalogLaunchError::ModelInvalid);
    }
    Ok(())
}

/// Discovered, non-shim entries in discovery order (PATH order, then the
/// directories the entry declares; `.exe` before `.cmd` before `.ps1` within
/// a directory). An empty result is classified instead of guessed around.
pub fn find_catalog_executables(
    entry: &AgentEntry,
    environment: &DiscoveryEnvironment,
) -> Result<Vec<DiscoveredExecutable>, CatalogLaunchError> {
    let discovery = discover_agent(entry, environment);
    if !discovery.executables.is_empty() {
        return Ok(discovery.executables);
    }
    let directories = environment.path.iter().cloned().chain(
        entry
            .extra_search_dirs
            .iter()
            .filter_map(|rule| resolve_catalog_path(rule, environment)),
    );
    let (mut powershell, mut other) = (false, false);
    for candidate in
        executable_candidates(&entry.executable_names, directories, environment.platform)
    {
        if candidate.is_file() {
            if has_extension(&candidate, &["ps1"]) {
                powershell = true;
            } else {
                other = true;
            }
        }
    }
    let has = |code| discovery.diagnostics.contains(&code);
    Err(if has(DiscoveryDiagnostic::NodeMissing) {
        CatalogLaunchError::NodeMissing
    } else if powershell && !other {
        CatalogLaunchError::PowerShellShimOnly
    } else if has(DiscoveryDiagnostic::UnsupportedEntry)
        || has(DiscoveryDiagnostic::IdentityUnverified)
        || has(DiscoveryDiagnostic::InvalidMetadata)
    {
        CatalogLaunchError::ExecutableUnverified
    } else if has(DiscoveryDiagnostic::FilesystemUnavailable) {
        CatalogLaunchError::ExecutableUnavailable
    } else {
        CatalogLaunchError::ExecutableMissing
    })
}

/// The explicitly requested `--version` of an authorized entry (bounded and
/// hidden, see `probe_discovered_version`). A Node package entry is passed in
/// its ordinary spelling, which Node can load, when it names the same file.
pub fn probe_catalog_version(
    executable: &DiscoveredExecutable,
) -> Result<String, ExecutableSearchError> {
    let mut probed = executable.clone();
    if executable.node_executable.is_some() {
        let ordinary = native_cli_path(&executable.executable);
        if fs::canonicalize(&ordinary).ok().as_ref() == Some(&executable.executable) {
            probed.executable = ordinary;
        }
    }
    probe_discovered_version(&probed)
}

/// The user's confirmation of one discovered executable and the recipe shown
/// with it. A changed executable or catalog/custom recipe needs a new one.
/// The Automatic-mode bypass is part of the recipe: a confirmation recorded
/// before it existed (no fields) no longer matches an entry that has one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogLaunchAuthorization {
    pub agent: String,
    pub executable: PathBuf,
    pub node_executable: Option<PathBuf>,
    pub command: Vec<String>,
    pub model_args: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub legacy_model_selection: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_resume: Option<ResumeModelPolicy>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auto_bypass_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_bypass_args_at: Option<usize>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auto_bypass_env: Vec<CatalogEnvVar>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_bypass_adapter: Option<AutoBypassAdapter>,
    /// `lab_tools: shell_cli`: the Agent process (and so every command it
    /// runs) inherits the run-scoped bridge URL and token. A confirmation
    /// recorded without it no longer matches an entry that uses the client.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shell_bridge: bool,
}

impl CatalogLaunchAuthorization {
    /// Only a launchable entry and one of its discovered entries qualify.
    pub fn new(
        entry: &AgentEntry,
        executable: &DiscoveredExecutable,
    ) -> Result<Self, CatalogLaunchError> {
        if let CatalogLaunchSupport::Blocked(error) = catalog_launch_support(entry) {
            return Err(error);
        }
        let control = launch_control(entry)?;
        let (auto_bypass_args, auto_bypass_args_at, auto_bypass_env) = bypass_recipe(control);
        Ok(Self {
            agent: entry.id.clone(),
            executable: executable.executable.clone(),
            node_executable: executable.node_executable.clone(),
            command: control.command.clone(),
            model_args: control.model_args.clone(),
            legacy_model_selection: control.legacy_model_selection,
            model_resume: control.model_resume,
            auto_bypass_args,
            auto_bypass_args_at,
            auto_bypass_env,
            auto_bypass_adapter: control
                .auto_bypass
                .as_ref()
                .and_then(|bypass| bypass.adapter),
            shell_bridge: control.lab_tools == LabToolsStrategy::ShellCli,
        })
    }

    /// Still the entry's current recipe.
    pub fn matches(&self, entry: &AgentEntry) -> bool {
        entry.control.as_ref().is_some_and(|control| {
            let (args, at, env) = bypass_recipe(control);
            self.agent == entry.id
                && self.command == control.command
                && self.model_args == control.model_args
                // An additive legacy selector does not invalidate earlier
                // launches: their authorization keeps configOptions-only use.
                && (!self.legacy_model_selection || control.legacy_model_selection)
                && self.model_resume == control.model_resume
                && self.auto_bypass_args == args
                && self.auto_bypass_args_at == at
                && self.auto_bypass_env == env
                && self.auto_bypass_adapter
                    == control
                        .auto_bypass
                        .as_ref()
                        .and_then(|bypass| bypass.adapter)
                && self.shell_bridge == (control.lab_tools == LabToolsStrategy::ShellCli)
        })
    }

    /// The same canonical entry among those discovered now.
    pub fn current<'a>(
        &self,
        discovered: &'a [DiscoveredExecutable],
    ) -> Option<&'a DiscoveredExecutable> {
        discovered.iter().find(|candidate| {
            candidate.executable == self.executable
                && candidate.node_executable == self.node_executable
        })
    }
}

/// Lab-owned inputs of one catalog launch. The bridge is used only when the
/// entry injects Lab tools (ACP session or Pi extension).
pub struct CatalogLaunchRequest<'a> {
    pub entry: &'a AgentEntry,
    pub authorization: &'a CatalogLaunchAuthorization,
    /// Resolves the `resume_check` root, e.g. `{env:CODEBUDDY_CONFIG_DIR}`.
    pub environment: &'a DiscoveryEnvironment,
    pub lab_session: SessionId,
    pub attempt: String,
    pub instance: InstanceId,
    pub runtime_version: String,
    pub cwd: PathBuf,
    pub private_state: PathBuf,
    pub model: Option<&'a str>,
    /// Resolved Antigravity auth preference; `None` preserves direct callers.
    pub antigravity_auth: Option<AntigravityAuthMode>,
    /// Exact native identity already validated against a Lab registration.
    pub resume_native: Option<NativeSessionId>,
    pub bridge: &'a NativeBridgeConfig,
    /// pi-rpc only, and required there: the Lab-owned session UUID, the new
    /// extension file and (when resuming) the registered record. `None` for ACP.
    pub pi: Option<PiCatalogSession>,
}

impl fmt::Debug for CatalogLaunchRequest<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogLaunchRequest")
            .field("agent", &self.entry.id)
            .field("resuming", &self.resume_native.is_some())
            .finish_non_exhaustive()
    }
}

/// Builds the launch: `{exe}` becomes the authorized program (Node plus the
/// package entry for npm installs), the recipe's literal arguments follow,
/// model arguments only for a chosen model. ACP: the bridge goes into
/// `session/new` `mcpServers` with its URL and token in that server's
/// environment. pi-rpc: `{session_id}` is the Lab UUID, `-e FILE` names the
/// private extension, and URL and token are in the Agent's environment.
///
/// The default entry point retains its Automatic launch behavior. Fine mode
/// uses `resolve_catalog_launch_for_mode`, which does not apply `auto_bypass`.
pub fn resolve_catalog_launch(
    request: &CatalogLaunchRequest<'_>,
) -> Result<ChannelLaunch, CatalogLaunchError> {
    resolve_catalog_launch_for_mode(request, true)
}

/// Resolves a catalog launch with the selected control mode. `automatic` is
/// true only for the user's Automatic selection; Fine never receives a bypass
/// argument, environment override or adapter mode.
pub fn resolve_catalog_launch_for_mode(
    request: &CatalogLaunchRequest<'_>,
    automatic: bool,
) -> Result<ChannelLaunch, CatalogLaunchError> {
    resolve_catalog_launch_with_mode(request, automatic)
}

fn resolve_catalog_launch_with_mode(
    request: &CatalogLaunchRequest<'_>,
    automatic: bool,
) -> Result<ChannelLaunch, CatalogLaunchError> {
    let entry = request.entry;
    if let CatalogLaunchSupport::Blocked(error) = catalog_launch_support(entry) {
        return Err(error);
    }
    let control = launch_control(entry)?;
    if !request.authorization.matches(entry) {
        return Err(CatalogLaunchError::AuthorizationStale);
    }
    if !request.cwd.is_absolute()
        || !request.private_state.is_absolute()
        || request.attempt.trim().is_empty()
        || request.runtime_version.trim().is_empty()
    {
        return Err(CatalogLaunchError::InvalidLaunch);
    }
    let cwd = ordinary_directory(&request.cwd);
    let cwd_text = cwd.to_str().ok_or(CatalogLaunchError::InvalidLaunch)?;
    check_catalog_model(entry, request.model)?;
    if control.model_resume == Some(ResumeModelPolicy::Preserve)
        && let Some(native) = &request.resume_native
    {
        model_binding::check(
            &request.private_state,
            &request.lab_session,
            native,
            &entry.id,
            &cwd,
            request.model,
        )?;
    }
    let (executable, mut arguments) = program(request.authorization)?;
    if entry.id != "antigravity" && request.antigravity_auth.is_some() {
        return Err(CatalogLaunchError::InvalidLaunch);
    }
    let model_arguments: Vec<OsString> = request
        .model
        .map(|model| {
            control
                .model_args
                .iter()
                .map(|arg| OsString::from(arg.replace("{model}", model)))
                .collect()
        })
        .unwrap_or_default();
    let (runtime, environment) = if control.driver == ControlDriver::PiRpc {
        pi::runtime(request, control, &cwd, &mut arguments, model_arguments)?
    } else {
        if request.pi.is_some() {
            return Err(CatalogLaunchError::InvalidLaunch);
        }
        let (bypass_args, bypass_at, bypass_env) = if automatic {
            bypass_recipe(control)
        } else {
            (Vec::new(), None, Vec::new())
        };
        arguments.extend(
            recipe_arguments(&control.command, &bypass_args, bypass_at)
                .into_iter()
                .map(OsString::from),
        );
        arguments.extend(model_arguments);
        let resume_record = match &request.resume_native {
            None => None,
            Some(_)
                if !matches!(
                    control.resume,
                    ResumeStrategy::AcpLoad | ResumeStrategy::AcpResume
                ) =>
            {
                return Err(CatalogLaunchError::ResumeUnsupported);
            }
            Some(native) => record_path(control, request.environment, native, cwd_text)?,
        };
        let mut acp = AcpLaunch::new(entry.id.clone());
        acp.antigravity_auth = request.antigravity_auth;
        acp.model_binding =
            (control.model_resume == Some(ResumeModelPolicy::Preserve)).then(|| AcpModelBinding {
                model: request.model.map(str::to_owned),
            });
        acp.resume_method = if control.resume == ResumeStrategy::AcpResume {
            AcpResumeMethod::Resume
        } else {
            AcpResumeMethod::Load
        };
        let automatic_adapter = automatic
            .then_some(
                control
                    .auto_bypass
                    .as_ref()
                    .and_then(|bypass| bypass.adapter),
            )
            .flatten();
        if automatic_adapter == Some(AutoBypassAdapter::DshPermission) {
            let patch = dsh::paths(&request.private_state)?;
            arguments.extend([OsString::from("--patch"), patch.as_os_str().to_owned()]);
            acp.permission_patch = Some(patch);
        }
        acp.requested_model = request
            .model
            .filter(|_| control.model_args.is_empty())
            .map(str::to_owned);
        acp.cli_model_args = !control.model_args.is_empty();
        acp.legacy_model_selection =
            control.legacy_model_selection && request.authorization.legacy_model_selection;
        acp.requested_mode = (automatic_adapter == Some(AutoBypassAdapter::DevinSession))
            .then(|| "bypass".to_owned());
        acp.kiro_policy_preset = automatic_adapter == Some(AutoBypassAdapter::KiroPolicy);
        acp.codebuddy_bypass = automatic && entry.id == "codebuddy";
        acp.grok_yolo_mode = (entry.id == "grok-build").then_some(automatic);
        acp.amp_session_options = automatic_adapter == Some(AutoBypassAdapter::AmpSession);
        acp.opencode_permission_overlay = automatic && opencode_permission_overlay(&bypass_env);
        acp.handshake_timeout = control
            .handshake_timeout()
            .map_err(|_| CatalogLaunchError::ControlInvalid)?;
        acp.mcp_servers = match control.lab_tools {
            LabToolsStrategy::AcpSessionMcp => vec![bridge_server(request.bridge)?],
            _ => Vec::new(),
        };
        acp.lab_shell_cli = control.lab_tools == LabToolsStrategy::ShellCli;
        acp.resume_record = resume_record;
        let mut environment: Vec<_> = bypass_env
            .into_iter()
            .map(|var| (OsString::from(var.name), OsString::from(var.value)))
            .collect();
        if acp.lab_shell_cli {
            // As for Pi and Amp, the run-scoped capability lives only in the
            // Agent's process environment: never argv, a file, a prompt or a
            // log. The Lab accepts it only while this channel is open.
            environment.extend(shell_bridge_environment(request.bridge)?);
        }
        if acp.agent == "amp" || acp.amp_session_options {
            // This bridge serializes MCP configuration into the Amp CLI's
            // argv. Keep the Lab capability in the inherited process env,
            // as for Pi, so it is absent from that serialized configuration.
            let server = acp
                .mcp_servers
                .first_mut()
                .ok_or(CatalogLaunchError::LabToolsUnavailable)?;
            environment.extend(
                server
                    .env
                    .drain(..)
                    .map(|(name, value)| (name.into(), value.into())),
            );
        }
        (ChannelRuntime::Acp(acp), environment)
    };
    // A registered Pi session with no attempted prompt has no native history
    // yet. The Pi resolver alone may prove its missing record is an empty
    // session: use the same UUID without requesting a nonexistent record.
    let resume_native = if matches!(&runtime, ChannelRuntime::PiRpc(pi) if pi.resume_record.is_none())
    {
        None
    } else {
        request.resume_native.clone()
    };
    Ok(ChannelLaunch {
        lab_session: request.lab_session.clone(),
        attempt: request.attempt.clone(),
        instance: request.instance.clone(),
        runtime,
        runtime_version: request.runtime_version.clone(),
        executable,
        arguments,
        environment,
        cwd,
        private_state: request.private_state.clone(),
        resume_native,
        codex_thread_options: Map::new(),
        limits: Default::default(),
    })
}

/// Preserve the original resolver contract; only this explicit selection
/// asks a catalog driver to configure thinking before accepting a prompt.
pub fn resolve_catalog_launch_with_reasoning(
    request: &CatalogLaunchRequest<'_>,
    effort: Option<&str>,
) -> Result<ChannelLaunch, CatalogLaunchError> {
    resolve_catalog_launch_with_reasoning_mode(request, effort, true)
}

pub fn resolve_catalog_launch_with_reasoning_mode(
    request: &CatalogLaunchRequest<'_>,
    effort: Option<&str>,
    automatic: bool,
) -> Result<ChannelLaunch, CatalogLaunchError> {
    check_catalog_reasoning(request.entry, effort)?;
    let mut launch = resolve_catalog_launch_for_mode(request, automatic)?;
    match &mut launch.runtime {
        ChannelRuntime::Acp(acp) => acp.requested_effort = effort.map(str::to_owned),
        ChannelRuntime::PiRpc(pi) => pi.requested_effort = effort.map(str::to_owned),
        _ if effort.is_some() => return Err(CatalogLaunchError::ReasoningUnsupported),
        _ => {}
    }
    Ok(launch)
}

pub fn check_catalog_reasoning(
    entry: &AgentEntry,
    effort: Option<&str>,
) -> Result<(), CatalogLaunchError> {
    let Some(effort) = effort else {
        return Ok(());
    };
    let supported = entry
        .control
        .as_ref()
        .is_some_and(|control| match control.driver {
            ControlDriver::Acp => prismlab_runtime::reasoning::valid_dynamic_effort(effort),
            ControlDriver::PiRpc if entry.id == "pi" => {
                prismlab_runtime::reasoning::valid_reasoning_effort("pi", Some(effort))
            }
            ControlDriver::ClaudeStreamJson if entry.id == "claude" => {
                prismlab_runtime::reasoning::valid_reasoning_effort("claude", Some(effort))
            }
            ControlDriver::CodexAppServer if entry.id == "codex" => {
                prismlab_runtime::reasoning::valid_reasoning_effort("codex", Some(effort))
            }
            _ => false,
        });
    if supported {
        Ok(())
    } else {
        Err(CatalogLaunchError::ReasoningUnsupported)
    }
}

/// Authorizes only a launch of the recorded program and recipe, in the given
/// workspace, private directory and Lab session, with no Lab tools other than
/// the given bridge. It is checked again by `SessionChannel::spawn`.
pub struct CatalogLaunchPolicy {
    authorization: CatalogLaunchAuthorization,
    automatic: bool,
    workspace: PathBuf,
    private_state: PathBuf,
    session: String,
    bridge: PathBuf,
}

impl CatalogLaunchPolicy {
    pub fn new(
        authorization: CatalogLaunchAuthorization,
        workspace: PathBuf,
        private_state: PathBuf,
        session: String,
        bridge: PathBuf,
    ) -> Self {
        Self::new_for_mode(
            authorization,
            workspace,
            private_state,
            session,
            bridge,
            true,
        )
    }

    pub fn new_for_mode(
        authorization: CatalogLaunchAuthorization,
        workspace: PathBuf,
        private_state: PathBuf,
        session: String,
        bridge: PathBuf,
        automatic: bool,
    ) -> Self {
        Self {
            authorization,
            automatic,
            workspace,
            private_state,
            session,
            bridge,
        }
    }

    fn arguments_match(&self, arguments: &[OsString]) -> bool {
        let authorization = &self.authorization;
        let Some(rest) = self.after_script(arguments) else {
            return false;
        };
        let (bypass_args, bypass_at) = if self.automatic {
            (
                authorization.auto_bypass_args.as_slice(),
                authorization.auto_bypass_args_at,
            )
        } else {
            (&[][..], None)
        };
        let literals = recipe_arguments(&authorization.command, bypass_args, bypass_at);
        if rest.len() < literals.len()
            || rest
                .iter()
                .zip(&literals)
                .any(|(actual, literal)| actual.to_str() != Some(*literal))
        {
            return false;
        }
        let rest = &rest[literals.len()..];
        rest.is_empty() || model_arguments_match(rest, &authorization.model_args)
    }

    /// The model recorded for preservation must match this launch's argv.
    fn bound_model_arguments(&self, arguments: &[OsString], model: Option<&str>) -> bool {
        if !model.is_none_or(valid_model) {
            return false;
        }
        let Some(args) = self.after_script(arguments) else {
            return false;
        };
        let (bypass_args, bypass_at) = if self.automatic {
            (
                self.authorization.auto_bypass_args.as_slice(),
                self.authorization.auto_bypass_args_at,
            )
        } else {
            (&[][..], None)
        };
        let fixed = recipe_arguments(&self.authorization.command, bypass_args, bypass_at).len();
        let expected: Vec<OsString> = model
            .map(|model| {
                self.authorization
                    .model_args
                    .iter()
                    .map(|arg| OsString::from(arg.replace("{model}", model)))
                    .collect()
            })
            .unwrap_or_default();
        args.get(fixed..) == Some(expected.as_slice())
    }

    /// Exactly the confirmed Automatic-mode variables, in recipe order.
    fn environment_matches(&self, environment: &[(OsString, OsString)]) -> bool {
        let adapter = self
            .automatic
            .then_some(self.authorization.auto_bypass_adapter)
            .flatten();
        if self.authorization.agent == "amp" || adapter == Some(AutoBypassAdapter::AmpSession) {
            return environment.len() == 2
                && environment[0].0 == BRIDGE_URL
                && environment[1].0 == BRIDGE_TOKEN
                && environment.iter().all(|(_, value)| !value.is_empty());
        }
        let expected = if self.automatic {
            self.authorization.auto_bypass_env.as_slice()
        } else {
            &[]
        };
        let (recipe, bridge) = if self.authorization.shell_bridge {
            match environment.len().checked_sub(3) {
                Some(split) => environment.split_at(split),
                None => return false,
            }
        } else {
            (environment, &[][..])
        };
        let shell = !self.authorization.shell_bridge
            || (bridge[0].0 == BRIDGE_URL
                && bridge[1].0 == BRIDGE_TOKEN
                && bridge[2].0 == BRIDGE_CLI
                && bridge.iter().all(|(_, value)| !value.is_empty())
                && Path::new(&bridge[2].1) == self.bridge.as_path());
        shell
            && recipe.len() == expected.len()
            && recipe.iter().zip(expected).all(|((name, value), var)| {
                name.to_str() == Some(var.name.as_str())
                    && value.to_str() == Some(var.value.as_str())
            })
    }
}

impl fmt::Debug for CatalogLaunchPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogLaunchPolicy")
            .field("agent", &self.authorization.agent)
            .finish_non_exhaustive()
    }
}

impl CatalogLaunchPolicy {
    /// The authorized program, workspace, private root and Lab session.
    fn owns(&self, launch: &ChannelLaunch) -> bool {
        let program = self
            .authorization
            .node_executable
            .as_ref()
            .unwrap_or(&self.authorization.executable);
        &launch.executable == program
            && launch.codex_thread_options.is_empty()
            && launch.cwd == ordinary_directory(&self.workspace)
            && launch.private_state == self.private_state
            && launch.lab_session.as_str() == self.session
    }

    /// The Node package entry, when authorized, then the remaining argv.
    fn after_script<'a>(&self, arguments: &'a [OsString]) -> Option<&'a [OsString]> {
        if self.authorization.node_executable.is_none() {
            return Some(arguments);
        }
        let (script, tail) = arguments.split_first()?;
        (fs::canonicalize(Path::new(script)).ok().as_ref() == Some(&self.authorization.executable))
            .then_some(tail)
    }
}

impl ChannelLaunchPolicy for CatalogLaunchPolicy {
    fn authorize_channel(&self, launch: &ChannelLaunch) -> Result<(), ChannelLaunchDenied> {
        let acp = match &launch.runtime {
            ChannelRuntime::Acp(acp) => acp,
            ChannelRuntime::PiRpc(session)
                if self.owns(launch) && pi::authorized(self, launch, session) =>
            {
                return Ok(());
            }
            _ => return Err(ChannelLaunchDenied),
        };
        let bridges = acp.mcp_servers.iter().all(|server| {
            server.name == LAB_BRIDGE_SERVER
                && server.command == self.bridge
                && server.args.is_empty()
                && if acp.agent == "amp" || acp.amp_session_options {
                    server.env.is_empty()
                } else {
                    server.env.len() == 2
                        && server.env[0].0 == BRIDGE_URL
                        && server.env[1].0 == BRIDGE_TOKEN
                }
        });
        let adapter = self
            .automatic
            .then_some(self.authorization.auto_bypass_adapter)
            .flatten();
        let arguments_match = match (adapter, &acp.permission_patch) {
            (
                None
                | Some(
                    AutoBypassAdapter::AmpSession
                    | AutoBypassAdapter::DevinSession
                    | AutoBypassAdapter::KiroPolicy,
                ),
                None,
            ) => self.arguments_match(&launch.arguments),
            (Some(AutoBypassAdapter::DshPermission), Some(patch)) => {
                let split = launch.arguments.len().checked_sub(2);
                split.is_some_and(|split| {
                    self.arguments_match(&launch.arguments[..split])
                        && launch.arguments[split] == "--patch"
                        && launch.arguments[split + 1] == patch.as_os_str()
                        && acp.resume_method == AcpResumeMethod::Resume
                        && dsh::prepared(&launch.private_state, patch)
                })
            }
            _ => false,
        };
        if acp.agent == self.authorization.agent
            && acp.legacy_model_selection == self.authorization.legacy_model_selection
            && acp.requested_mode.as_deref() == (adapter == Some(AutoBypassAdapter::DevinSession)).then_some("bypass")
            && acp.kiro_policy_preset == (adapter == Some(AutoBypassAdapter::KiroPolicy))
            && acp.grok_yolo_mode == (acp.agent == "grok-build").then_some(self.automatic)
            && (!acp.grok_disable_foreign_mcp || acp.agent == "grok-build")
            && acp.lab_shell_cli == self.authorization.shell_bridge
            && (!acp.lab_shell_cli || acp.mcp_servers.is_empty())
            && acp.amp_session_options
                == (adapter == Some(AutoBypassAdapter::AmpSession))
            && (!acp.amp_session_options || launch.resume_native.is_none())
            && (acp.model_binding.is_some()
                == (self.authorization.model_resume == Some(ResumeModelPolicy::Preserve)))
            && acp.model_binding.as_ref().is_none_or(|binding| {
                self.bound_model_arguments(&launch.arguments, binding.model.as_deref())
            })
            && acp
                .requested_model
                .as_deref()
                .is_none_or(|model| self.authorization.model_args.is_empty() && valid_model(model))
            && acp.mcp_servers.len() <= 1
            && (!acp.amp_session_options || acp.mcp_servers.len() == 1)
            && bridges
            && self.owns(launch)
            && arguments_match
            && self.environment_matches(&launch.environment)
            && acp.opencode_permission_overlay
                == (self.automatic
                    && opencode_permission_overlay(&self.authorization.auto_bypass_env))
            // Turning the Agent's own MCP servers off only narrows what the
            // process loads; it rides on the overlay and nowhere else.
            && (acp.disabled_mcp.is_empty() || acp.opencode_permission_overlay)
            && acp.disabled_mcp.len() <= 256
            && acp
                .disabled_mcp
                .iter()
                .all(|name| crate::agent_config::native_mcp::valid_name(name))
        {
            Ok(())
        } else {
            Err(ChannelLaunchDenied)
        }
    }
}

fn opencode_permission_overlay(environment: &[CatalogEnvVar]) -> bool {
    environment
        .iter()
        .any(|variable| variable.name == "OPENCODE_CONFIG_CONTENT")
}

/// The Automatic-mode bypass of a recipe: its literal arguments, their
/// position and its literal variables; empty when none is recorded.
fn bypass_recipe(control: &AgentControl) -> (Vec<String>, Option<usize>, Vec<CatalogEnvVar>) {
    control
        .auto_bypass
        .as_ref()
        .map_or_else(Default::default, |bypass| {
            (bypass.args.clone(), bypass.args_at, bypass.env.clone())
        })
}

/// The literal argv after the program: the command's arguments with the
/// bypass arguments inserted after `at` command elements (counting `{exe}`),
/// by default after the whole command.
fn recipe_arguments<'a>(
    command: &'a [String],
    bypass: &'a [String],
    at: Option<usize>,
) -> Vec<&'a str> {
    let at = at.unwrap_or(command.len()).clamp(1, command.len().max(1));
    let (head, tail) = command.split_at(at.min(command.len()));
    head.iter()
        .skip(1)
        .chain(bypass)
        .chain(tail)
        .map(String::as_str)
        .collect()
}

/// The recipe of an entry one of the catalog drivers starts.
fn launch_control(entry: &AgentEntry) -> Result<&AgentControl, CatalogLaunchError> {
    entry
        .control
        .as_ref()
        .filter(|control| matches!(control.driver, ControlDriver::Acp | ControlDriver::PiRpc))
        .ok_or(CatalogLaunchError::ControlInvalid)
}

/// The ACP subset of the catalog's argv rules: literal command arguments,
/// `{model}` only in model arguments, no `{session_id}` (ACP sessions are
/// created and loaded through the protocol), ACP-family strategies only.
fn acp_recipe(control: &AgentControl) -> Result<(), CatalogLaunchError> {
    let literal_command = control.command.first().map(String::as_str) == Some("{exe}")
        && control.command.iter().skip(1).all(|arg| literal(arg));
    let model = control.model_args.is_empty()
        || (control.model_args.iter().any(|arg| arg.contains("{model}"))
            && control.model_args.iter().all(|arg| model_template(arg)));
    let strategies = matches!(
        control.resume,
        ResumeStrategy::AcpLoad | ResumeStrategy::AcpResume | ResumeStrategy::None
    ) && matches!(
        control.lab_tools,
        LabToolsStrategy::AcpSessionMcp | LabToolsStrategy::ShellCli | LabToolsStrategy::None
    ) && (control.resume_check.is_none()
        || control.resume == ResumeStrategy::AcpLoad);
    let adapter = control.auto_bypass.as_ref().is_none_or(|bypass| {
        bypass.adapter.is_none()
            || (bypass
                .adapter
                .is_some_and(|adapter| adapter.matches_control(control))
                && bypass.args.is_empty()
                && bypass.env.is_empty())
    });
    let preserved_model = control.model_resume.is_none()
        || (control.resume == ResumeStrategy::AcpLoad && !control.model_args.is_empty());
    if literal_command
        && model
        && strategies
        && adapter
        && preserved_model
        && (!control.legacy_model_selection || control.model_args.is_empty())
    {
        Ok(())
    } else {
        Err(CatalogLaunchError::ControlInvalid)
    }
}

/// A literal argument with at most one `{model}` (possibly the whole argument).
fn model_template(arg: &str) -> bool {
    let rest = arg.replace("{model}", "");
    arg.matches("{model}").count() <= 1 && (literal(&rest) || (rest.is_empty() && !arg.is_empty()))
}

/// No placeholder, whitespace, control or shell metacharacter.
fn literal(arg: &str) -> bool {
    !arg.is_empty()
        && arg
            .chars()
            .all(|ch| !ch.is_control() && !ch.is_whitespace() && !"{};&|><`$\\\"'".contains(ch))
}

fn agent_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_AGENT_ID
        && id
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"._-".contains(&ch))
}

/// Both roles must be supported and have real-Agent evidence; testing one
/// direction never attests the other, and a handshake attests neither.
fn real_agent_verified(entry: &AgentEntry) -> bool {
    [&entry.capabilities.coordinator, &entry.capabilities.worker]
        .iter()
        .all(|capability| capability.status == CapabilityStatus::Supported && capability.verified())
}

pub(crate) fn valid_model(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= MAX_MODEL
        && !model.starts_with('-')
        && model
            .chars()
            .all(|ch| !ch.is_control() && !ch.is_whitespace() && !"{}".contains(ch))
}

/// One model value fills every `{model}` of the recorded model arguments.
fn model_arguments_match(actual: &[OsString], templates: &[String]) -> bool {
    if actual.len() != templates.len() {
        return false;
    }
    let Some((index, template)) = templates
        .iter()
        .enumerate()
        .find(|(_, template)| template.contains("{model}"))
    else {
        return false;
    };
    let Some(text) = actual[index].to_str() else {
        return false;
    };
    let (prefix, suffix) = template.split_once("{model}").unwrap_or_default();
    let Some(model) = text
        .strip_prefix(prefix)
        .and_then(|rest| rest.strip_suffix(suffix))
    else {
        return false;
    };
    valid_model(model)
        && actual
            .iter()
            .zip(templates)
            .all(|(actual, template)| actual.to_str() == Some(&template.replace("{model}", model)))
}

fn has_extension(path: &Path, values: &[&str]) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|ext| values.iter().any(|value| ext.eq_ignore_ascii_case(value)))
}

/// A directly startable program: never a shell shim or script; on Windows an
/// `.exe`. A Node package entry is started through the authorized Node.
fn program(
    authorization: &CatalogLaunchAuthorization,
) -> Result<(PathBuf, Vec<OsString>), CatalogLaunchError> {
    let native = |path: &Path| {
        path.is_absolute()
            && path.is_file()
            && (!cfg!(windows) || has_extension(path, &["exe"]))
            && !has_extension(path, &["cmd", "ps1", "bat", "js", "mjs", "cjs", "sh"])
    };
    let executable = &authorization.executable;
    match &authorization.node_executable {
        Some(node) => {
            if !native(node)
                || !executable.is_absolute()
                || !executable.is_file()
                || !node_program(
                    executable,
                    DiscoveryEnvironment::default().platform,
                    &LocalDiscoveryFileSystem,
                )
                .unwrap_or(false)
            {
                return Err(CatalogLaunchError::ExecutableUnsupported);
            }
            // Node cannot load a verbatim `\\?\` entry path; use the ordinary
            // spelling only when it names the same file.
            let script = native_cli_path(executable);
            if &script != executable && fs::canonicalize(&script).ok().as_ref() != Some(executable)
            {
                return Err(CatalogLaunchError::ExecutableUnsupported);
            }
            Ok((node.clone(), vec![script.into_os_string()]))
        }
        None if native(executable) => Ok((executable.clone(), Vec::new())),
        None => Err(CatalogLaunchError::ExecutableUnsupported),
    }
}

/// The session cwd an Agent sees: the ordinary spelling of a canonical
/// workspace when that names the same directory.
fn ordinary_directory(path: &Path) -> PathBuf {
    let ordinary = native_cli_path(path);
    match (fs::canonicalize(&ordinary), fs::canonicalize(path)) {
        (Ok(left), Ok(right)) if ordinary != path && left == right => ordinary,
        _ => path.to_path_buf(),
    }
}

fn workspace_key(cwd: &str) -> String {
    cwd.split(['/', '\\', ':', '-'])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

fn record_path(
    control: &AgentControl,
    environment: &DiscoveryEnvironment,
    native: &NativeSessionId,
    cwd: &str,
) -> Result<Option<PathBuf>, CatalogLaunchError> {
    let Some(check) = &control.resume_check else {
        return Ok(None);
    };
    let mut path = resolve_catalog_path(&check.root, environment)
        .ok_or(CatalogLaunchError::ResumeRecordUnavailable)?;
    let key = workspace_key(cwd);
    for part in &check.path {
        let component = part
            .replace("{session_id}", native.as_str())
            .replace("{workspace_key}", &key);
        if component.is_empty()
            || matches!(component.as_str(), "." | "..")
            || component
                .chars()
                .any(|ch| ch.is_control() || "/\\:".contains(ch))
        {
            return Err(CatalogLaunchError::ResumeRecordUnavailable);
        }
        path.push(component);
    }
    Ok(Some(path))
}

/// An absolute bridge program with a usable URL and capability token.
fn check_bridge(bridge: &NativeBridgeConfig) -> Result<(), CatalogLaunchError> {
    let usable = |value: &str| !value.is_empty() && !value.contains('\0');
    if !bridge.executable.is_absolute()
        || bridge.executable.to_str().is_none()
        || !usable(&bridge.url)
        || !usable(&bridge.token)
    {
        return Err(CatalogLaunchError::LabToolsUnavailable);
    }
    Ok(())
}

/// The shell client's process environment, in the order the policy checks:
/// URL, token, then the absolute path of the bridge executable.
fn shell_bridge_environment(
    bridge: &NativeBridgeConfig,
) -> Result<[(OsString, OsString); 3], CatalogLaunchError> {
    check_bridge(bridge)?;
    Ok([
        (BRIDGE_URL.into(), bridge.url.clone().into()),
        (BRIDGE_TOKEN.into(), bridge.token.clone().into()),
        (
            BRIDGE_CLI.into(),
            bridge.executable.clone().into_os_string(),
        ),
    ])
}

fn bridge_server(bridge: &NativeBridgeConfig) -> Result<AcpMcpServer, CatalogLaunchError> {
    check_bridge(bridge)?;
    Ok(AcpMcpServer {
        name: LAB_BRIDGE_SERVER.into(),
        command: bridge.executable.clone(),
        args: Vec::new(),
        env: vec![
            (BRIDGE_URL.into(), bridge.url.clone()),
            (BRIDGE_TOKEN.into(), bridge.token.clone()),
        ],
    })
}

#[cfg(test)]
#[path = "tests/catalog_launch.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/catalog_launch_pi.rs"]
mod pi_tests;
