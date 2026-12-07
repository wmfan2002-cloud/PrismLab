//! Validated, data-driven CLI metadata; loading never grants launch authority.
//!
//! Control arguments are argv templates for a later trusted launch resolver,
//! not shell commands. Capability evidence describes its cited version only.

use std::{collections::BTreeSet, error::Error, fmt, time::Duration};

use serde::{Deserialize, Serialize};

pub const CATALOG_SCHEMA_VERSION: u32 = 1;
const MAX_AGENTS: usize = 256;
const MAX_ITEMS: usize = 64;
const MAX_TEXT: usize = 2048;

/// Non-sensitive validation failure. No input text, paths or parser output leak.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogError {
    InvalidJson,
    UnsupportedSchema,
    InvalidEntry,
    DuplicateId,
    InvalidControl,
    InvalidPathTemplate,
    InvalidEvidence,
    InvalidInstallGuide,
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidJson => "Agent 目录不是受支持的 JSON 文档。",
            Self::UnsupportedSchema => "Agent 目录版本不受支持。",
            Self::InvalidEntry => "Agent 目录条目不合法。",
            Self::DuplicateId => "Agent 目录标识重复。",
            Self::InvalidControl => "Agent 控制模板不合法。",
            Self::InvalidPathTemplate => "Agent 路径模板不合法。",
            Self::InvalidEvidence => "Agent 能力证据不完整。",
            Self::InvalidInstallGuide => "Agent 安装指引不合法。",
        })
    }
}

impl Error for CatalogError {}

/// Both the embedded catalog and each agents.d file use this schema.
/// A custom file must contain exactly one entry in `agents`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentCatalog {
    pub schema_version: u32,
    pub agents: Vec<AgentEntry>,
}

impl AgentCatalog {
    pub fn from_json(document: &str) -> Result<Self, CatalogError> {
        let catalog: Self =
            serde_json::from_str(document).map_err(|_| CatalogError::InvalidJson)?;
        catalog.validate()?;
        Ok(catalog)
    }

    pub fn validate(&self) -> Result<(), CatalogError> {
        if self.schema_version != CATALOG_SCHEMA_VERSION {
            return Err(CatalogError::UnsupportedSchema);
        }
        if self.agents.len() > MAX_AGENTS {
            return Err(CatalogError::InvalidEntry);
        }
        let mut ids = BTreeSet::new();
        for agent in &self.agents {
            agent.validate()?;
            if !ids.insert(&agent.id) {
                return Err(CatalogError::DuplicateId);
            }
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&AgentEntry> {
        self.agents.iter().find(|agent| agent.id == id)
    }

    /// Resolves the conservative hot-reload classification across matching rules for a set of
    /// configuration fields (`model`, `channel`, `config_source`, `reasoning_effort`, ...).
    pub fn hot_reload_state(&self, agent_id: &str, categories: &[String]) -> HotReloadState {
        let Some(entry) = self.get(agent_id) else {
            return HotReloadState::Unknown;
        };
        let requested_fields: Vec<ConfigFieldKind> = categories
            .iter()
            .filter_map(|category| match category.as_str() {
                "model" | "model_provider" | "default_model" => Some(ConfigFieldKind::Model),
                "reasoning_effort" => Some(ConfigFieldKind::ReasoningEffort),
                "auth_mode" => Some(ConfigFieldKind::AuthMode),
                "channel" | "provider" | "base_url" | "api_key" | "auth" => {
                    Some(ConfigFieldKind::Channel)
                }
                "config_source" | "profile" => Some(ConfigFieldKind::ConfigSource),
                _ => None,
            })
            .collect();
        if requested_fields.is_empty() {
            return HotReloadState::Unknown;
        }
        let mut saw_live = false;
        let mut saw_unknown = false;
        for field in requested_fields {
            // Older catalogs grouped effort with Model. Preserve those rules
            // unless the runtime now has a specific effort-reload assessment.
            let field = if field == ConfigFieldKind::ReasoningEffort
                && !entry
                    .hot_reload_rules
                    .iter()
                    .any(|rule| rule.fields.contains(&field))
            {
                ConfigFieldKind::Model
            } else {
                field
            };
            let matched = entry
                .hot_reload_rules
                .iter()
                .filter(|rule| rule.fields.contains(&field))
                .map(|rule| rule.state)
                .collect::<Vec<_>>();
            if matched.is_empty() {
                saw_unknown = true;
                continue;
            }
            if matched.contains(&HotReloadState::RequiresRestart) {
                return HotReloadState::RequiresRestart;
            }
            if matched.contains(&HotReloadState::Unknown) {
                saw_unknown = true;
            } else if matched.contains(&HotReloadState::Live) {
                saw_live = true;
            }
        }
        if saw_unknown {
            HotReloadState::Unknown
        } else if saw_live {
            HotReloadState::Live
        } else {
            HotReloadState::Unknown
        }
    }
}

pub fn builtin_catalog() -> Result<AgentCatalog, CatalogError> {
    let mut catalog = AgentCatalog::from_json(include_str!("catalog.json"))?;
    let expanded = AgentCatalog::from_json(include_str!("catalog-expanded.json"))?;
    catalog.agents.extend(expanded.agents);
    catalog.validate()?;
    Ok(catalog)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentEntry {
    pub id: String,
    pub display_name: String,
    pub executable_names: Vec<String>,
    pub identity_signals: IdentitySignals,
    pub config_paths: Vec<PathRule>,
    pub session_paths: Vec<PathRule>,
    pub extra_search_dirs: Vec<PathRule>,
    pub install_guides: Vec<InstallGuide>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub login_guides: Vec<LoginGuide>,
    /// Informational metadata only. Notices never change capability status,
    /// integration state, discovery results or launch authorization.
    #[serde(default)]
    pub notices: Vec<AgentNotice>,
    pub control: Option<AgentControl>,
    pub protocol_grade: ProtocolGrade,
    pub capabilities: AgentCapabilities,
    pub config_writer: ConfigWriter,
    pub integration_status: IntegrationStatus,
    /// Custom entries are always normalized to true; capability claims never
    /// enable restricted modes or bypass the independent launch policy.
    pub automatic_only: bool,
    pub hot_reload_rules: Vec<HotReloadRule>,
    pub evidence: Vec<CatalogEvidence>,
}

impl AgentEntry {
    pub fn validate(&self) -> Result<(), CatalogError> {
        if !identifier(&self.id)
            || !text(&self.display_name)
            || self.executable_names.is_empty()
            || self.executable_names.len() > MAX_ITEMS
            || self
                .executable_names
                .iter()
                .any(|name| !executable_name(name))
            || !unique(&self.executable_names)
        {
            return Err(CatalogError::InvalidEntry);
        }
        self.identity_signals.validate()?;
        for paths in [
            &self.config_paths,
            &self.session_paths,
            &self.extra_search_dirs,
        ] {
            validate_paths(paths)?;
        }
        if self.install_guides.len() > MAX_ITEMS {
            return Err(CatalogError::InvalidInstallGuide);
        }
        for guide in &self.install_guides {
            guide.validate()?;
        }
        if self.login_guides.len() > MAX_ITEMS {
            return Err(CatalogError::InvalidEntry);
        }
        for guide in &self.login_guides {
            guide.validate()?;
        }
        if self.notices.len() > MAX_ITEMS {
            return Err(CatalogError::InvalidEntry);
        }
        for notice in &self.notices {
            notice.validate()?;
        }
        if let Some(control) = &self.control {
            control.validate()?;
        }
        self.capabilities.validate()?;
        if self.hot_reload_rules.is_empty() || self.hot_reload_rules.len() > MAX_ITEMS {
            return Err(CatalogError::InvalidEvidence);
        }
        for rule in &self.hot_reload_rules {
            if rule.fields.is_empty() || rule.fields.len() > MAX_ITEMS {
                return Err(CatalogError::InvalidEvidence);
            }
            validate_evidence(&rule.evidence, true)?;
        }
        validate_evidence(&self.evidence, true)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentitySignals {
    /// Exact package.json `name` values. Discovery may inspect only bounded
    /// package metadata and safe relative bin entries; it never runs a shim.
    pub npm_packages: Vec<String>,
    /// A common executable name (e.g. grok) needs a package or trusted directory
    /// identity signal in addition to its filename.
    pub require_identity: bool,
    pub trusted_executable_dirs: Vec<PathRule>,
}

impl IdentitySignals {
    fn validate(&self) -> Result<(), CatalogError> {
        if self.npm_packages.len() > MAX_ITEMS
            || !unique(&self.npm_packages)
            || self.npm_packages.iter().any(|name| !npm_package(name))
            || (self.require_identity
                && self.npm_packages.is_empty()
                && self.trusted_executable_dirs.is_empty())
        {
            return Err(CatalogError::InvalidEntry);
        }
        validate_paths(&self.trusted_executable_dirs)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogPlatform {
    Any,
    Windows,
    Macos,
    Linux,
}

/// The first resolvable absolute alternative wins, not the first existing path.
/// Each template begins with exactly one supported root and has literal safe
/// suffix components. No shell expansion, traversal, globs or concatenated roots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathRule {
    pub platform: CatalogPlatform,
    pub alternatives: Vec<String>,
}

impl PathRule {
    pub fn validate(&self) -> Result<(), CatalogError> {
        if self.alternatives.is_empty()
            || self.alternatives.len() > MAX_ITEMS
            || self.alternatives.iter().any(|path| !path_template(path))
        {
            return Err(CatalogError::InvalidPathTemplate);
        }
        Ok(())
    }
}

/// The four reviewed protocol families, not a list of Agent identities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlDriver {
    ClaudeStreamJson,
    CodexAppServer,
    Acp,
    PiRpc,
}

/// Exact-session restoration strategy. `none` never authorizes "latest"
/// restoration: such an Agent cannot be resumed or restarted losslessly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResumeStrategy {
    /// The dedicated Claude/Codex adapter restores the exact native session
    /// itself (`--resume` with the registered UUID; `thread/resume`).
    DriverNative,
    /// ACP `session/load` of the registered session id.
    AcpLoad,
    /// ACP session/resume restores context without replaying history.
    AcpResume,
    /// The same Lab-generated session id on the command line (pi-rpc).
    SessionIdArg,
    None,
}

/// Per-launch Lab bridge injection mechanism; these are not global MCP edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LabToolsStrategy {
    ClaudeMcpConfig,
    CodexConfigOverride,
    AcpSessionMcp,
    PiExtension,
    /// ACP only: the Agent reaches the Lab tools by running the bundled bridge
    /// executable as a shell command (`PRISMLAB_CLI`). The launch puts the
    /// run-scoped bridge URL and token in the Agent's process environment, as
    /// for Pi and Amp, and every prompt carries Lab-written usage guidance.
    ShellCli,
    None,
}

/// An argv-only recipe consumed by a later trusted launch resolver. The first
/// command element must be `{exe}`. Only `{exe}`, `{model}` and `{session_id}`
/// placeholders are accepted; this metadata is never executed by discovery.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentControl {
    pub driver: ControlDriver,
    /// Initial ACP or pi-rpc handshake budget. Omitted means 30 seconds;
    /// an explicit catalog value must be between 5 and 300 seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handshake_timeout_secs: Option<u64>,
    pub command: Vec<String>,
    pub model_args: Vec<String>,
    /// ACP's unstable legacy model setter, enabled only by this recipe's
    /// source evidence. Omitted keeps configOptions-only selection.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub legacy_model_selection: bool,
    /// Some ACP peers restore the saved model and cannot apply a new argv
    /// override during load. Omitted preserves every existing recipe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_resume: Option<ResumeModelPolicy>,
    pub resume: ResumeStrategy,
    /// Only with `acp_load`: the native record that must exist before a load.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_check: Option<ResumeCheck>,
    pub lab_tools: LabToolsStrategy,
    /// Only with `pi_extension`: the MCP configuration files the Agent reads
    /// whose `prismlab` server would take precedence over the Lab extension.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bridge_conflicts: Option<BridgeConflictCheck>,
    /// Automatic mode's native approval bypass (2026-10-25 user decision).
    /// Omitted means the entry records nothing; empty lists with evidence
    /// record that no native bypass is known for this protocol entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_bypass: Option<AutoBypass>,
    pub evidence: Vec<CatalogEvidence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResumeModelPolicy {
    Preserve,
}

/// The arguments and process environment that make an Agent run without
/// native approval prompts in Automatic mode. Literal values or one reviewed
/// fixed adapter are used, never page or project code. Fine and summary-only
/// launches never receive them. The dedicated Claude/Codex adapters apply
/// their own reviewed equivalents; for them this records the evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutoBypass {
    /// Literal arguments, without placeholders or shell syntax.
    pub args: Vec<String>,
    /// How many `command` elements (counting `{exe}`) precede `args`, for a
    /// flag that belongs to a parent command (`grok agent … stdio`). Omitted
    /// means after the whole command, before any model arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args_at: Option<usize>,
    /// Literal variables added to the Agent's own process environment.
    pub env: Vec<CatalogEnvVar>,
    /// A reviewed process-local configuration adapter, never arbitrary code
    /// or a path supplied by a page or agents.d entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adapter: Option<AutoBypassAdapter>,
    /// Why these values bypass approval, or why none are recorded.
    pub evidence: Vec<CatalogEvidence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoBypassAdapter {
    DshPermission,
    AmpSession,
    DevinSession,
    KiroPolicy,
}

impl AutoBypassAdapter {
    /// Fixed adapters accept only the protocol shape they were reviewed for.
    pub(crate) fn matches_control(self, control: &AgentControl) -> bool {
        control.driver == ControlDriver::Acp
            && control.model_args.is_empty()
            && match self {
                Self::DshPermission => {
                    control.lab_tools == LabToolsStrategy::AcpSessionMcp
                        && control.command == ["{exe}", "--profile", "acp"]
                        && control.resume == ResumeStrategy::AcpResume
                }
                Self::AmpSession => {
                    control.lab_tools == LabToolsStrategy::AcpSessionMcp
                        && control.command == ["{exe}"]
                        && control.resume == ResumeStrategy::None
                }
                Self::DevinSession => {
                    matches!(
                        control.lab_tools,
                        LabToolsStrategy::ShellCli | LabToolsStrategy::None
                    ) && control.command == ["{exe}", "acp"]
                        && control.resume == ResumeStrategy::None
                }
                Self::KiroPolicy => {
                    control.lab_tools == LabToolsStrategy::AcpSessionMcp
                        && control.command == ["{exe}", "acp", "--agent-engine=v3"]
                        && control.resume == ResumeStrategy::AcpLoad
                }
            }
    }
}

/// One literal environment variable of a catalog recipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogEnvVar {
    pub name: String,
    pub value: String,
}

const MAX_ENV_VALUE: usize = 4096;

impl AutoBypass {
    /// Where `args` go among the command elements (counting `{exe}`).
    pub fn insertion(&self, command_len: usize) -> usize {
        self.args_at.unwrap_or(command_len)
    }

    fn validate(&self, command_len: usize) -> Result<(), CatalogError> {
        let names: Vec<_> = self.env.iter().map(|var| var.name.clone()).collect();
        if self.args.len() > MAX_ITEMS
            || self
                .args
                .iter()
                .any(|arg| !argv(arg) || arg.contains('{') || arg.contains('}'))
            || self
                .args_at
                .is_some_and(|at| self.args.is_empty() || at == 0 || at > command_len)
            || self.env.len() > MAX_ITEMS
            || !unique(&names)
            || self.env.iter().any(|var| {
                !env_name(&var.name)
                    || var.value.is_empty()
                    || var.value.len() > MAX_ENV_VALUE
                    || var.value.chars().any(char::is_control)
            })
        {
            return Err(CatalogError::InvalidControl);
        }
        validate_evidence(&self.evidence, true)
    }
}

/// An ordinary upper-case variable name. `PRISMLAB_` names belong to the Lab
/// bridge and cannot be set by a recipe.
fn env_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with("PRISMLAB_")
        && name.bytes().enumerate().all(|(index, ch)| {
            ch == b'_' || ch.is_ascii_uppercase() || (index > 0 && ch.is_ascii_digit())
        })
}

/// Where an Agent that registers the Lab bridge from an extension reads MCP
/// servers of its own (Pi: `mcp.json` in its agent directory and in the
/// project's `.pi`). Every launch checks exactly these files and no others.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BridgeConflictCheck {
    /// The user-level file. The first alternative whose root is set wins; a
    /// set but non-absolute root makes the location unknown (no fallback).
    pub user: PathRule,
    /// Components below the session working directory.
    pub project: Vec<String>,
    pub evidence: Vec<CatalogEvidence>,
}

impl BridgeConflictCheck {
    fn validate(&self) -> Result<(), CatalogError> {
        self.user
            .validate()
            .map_err(|_| CatalogError::InvalidControl)?;
        if self.project.is_empty()
            || self.project.len() > 16
            || self
                .project
                .iter()
                .any(|part| !record_component(part) || part.contains('{'))
        {
            return Err(CatalogError::InvalidControl);
        }
        validate_evidence(&self.evidence, true)
    }
}

/// The one native record that must exist as a regular file before
/// `session/load`, for an Agent whose load reports success for an unknown
/// session (CodeBuddy). Only this path is checked; no other session file is
/// listed or read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResumeCheck {
    pub root: PathRule,
    /// Components below `root`. `{session_id}` is the registered native
    /// session; `{workspace_key}` is the session cwd split on `/`, `\`, `:`
    /// and `-`, empty parts dropped, joined with `-`. No other placeholder.
    pub path: Vec<String>,
    pub evidence: Vec<CatalogEvidence>,
}

impl ResumeCheck {
    fn validate(&self) -> Result<(), CatalogError> {
        self.root
            .validate()
            .map_err(|_| CatalogError::InvalidControl)?;
        if self.path.is_empty()
            || self.path.len() > 16
            || self.path.iter().any(|part| !record_component(part))
        {
            return Err(CatalogError::InvalidControl);
        }
        validate_evidence(&self.evidence, true)
    }
}

/// A literal path component, optionally with the two reviewed placeholders.
fn record_component(part: &str) -> bool {
    let literal = part
        .replace("{session_id}", "")
        .replace("{workspace_key}", "");
    !part.is_empty()
        && part.len() <= 255
        && !matches!(part, "." | "..")
        && literal
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || "._-".contains(ch))
}

impl AgentControl {
    /// The validated per-entry handshake budget, including the legacy default.
    /// It does not change the separate ACP session replay timeout.
    pub fn handshake_timeout(&self) -> Result<Duration, CatalogError> {
        let seconds = self.handshake_timeout_secs.unwrap_or(30);
        if !(5..=300).contains(&seconds) {
            return Err(CatalogError::InvalidControl);
        }
        Ok(Duration::from_secs(seconds))
    }

    pub fn validate(&self) -> Result<(), CatalogError> {
        self.handshake_timeout()?;
        if self.legacy_model_selection
            && (self.driver != ControlDriver::Acp || !self.model_args.is_empty())
        {
            return Err(CatalogError::InvalidControl);
        }
        if self.command.first().map(String::as_str) != Some("{exe}")
            || self.command.len() > MAX_ITEMS
            || self.model_args.len() > MAX_ITEMS
            || self
                .command
                .iter()
                .chain(&self.model_args)
                .any(|arg| !argv(arg))
            || self.command.iter().skip(1).any(|arg| arg.contains("{exe}"))
            || self.model_args.iter().any(|arg| arg.contains("{exe}"))
            || !self.strategies_match_driver()
            || (self.resume_check.is_some() && self.resume != ResumeStrategy::AcpLoad)
            || (self.bridge_conflicts.is_some() && self.lab_tools != LabToolsStrategy::PiExtension)
            || (self.model_resume.is_some()
                && (self.driver != ControlDriver::Acp
                    || self.resume != ResumeStrategy::AcpLoad
                    || self.model_args.is_empty()))
        {
            return Err(CatalogError::InvalidControl);
        }
        if let Some(check) = &self.resume_check {
            check.validate()?;
        }
        if let Some(check) = &self.bridge_conflicts {
            check.validate()?;
        }
        if let Some(bypass) = &self.auto_bypass {
            bypass.validate(self.command.len())?;
            if bypass.adapter.is_some_and(|adapter| {
                !adapter.matches_control(self) || !bypass.args.is_empty() || !bypass.env.is_empty()
            }) {
                return Err(CatalogError::InvalidControl);
            }
            // Pi RPC has no approval entry; the dedicated Codex adapter sets
            // typed thread options instead of argv or environment.
            if matches!(
                self.driver,
                ControlDriver::PiRpc | ControlDriver::CodexAppServer
            ) && (!bypass.args.is_empty() || !bypass.env.is_empty())
            {
                return Err(CatalogError::InvalidControl);
            }
        }
        validate_evidence(&self.evidence, true)
    }

    /// A restoration or Lab-tool strategy belongs to one protocol family;
    /// `none` fits every driver.
    fn strategies_match_driver(&self) -> bool {
        let resume = match self.resume {
            ResumeStrategy::DriverNative => matches!(
                self.driver,
                ControlDriver::ClaudeStreamJson | ControlDriver::CodexAppServer
            ),
            ResumeStrategy::AcpLoad | ResumeStrategy::AcpResume => {
                self.driver == ControlDriver::Acp
            }
            ResumeStrategy::SessionIdArg => self.driver == ControlDriver::PiRpc,
            ResumeStrategy::None => true,
        };
        let lab_tools = match self.lab_tools {
            LabToolsStrategy::ClaudeMcpConfig => self.driver == ControlDriver::ClaudeStreamJson,
            LabToolsStrategy::CodexConfigOverride => self.driver == ControlDriver::CodexAppServer,
            LabToolsStrategy::AcpSessionMcp => self.driver == ControlDriver::Acp,
            LabToolsStrategy::PiExtension => self.driver == ControlDriver::PiRpc,
            LabToolsStrategy::ShellCli => self.driver == ControlDriver::Acp,
            LabToolsStrategy::None => true,
        };
        resume && lab_tools
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolGrade {
    NativeContinuousSession,
    StructuredProtocol,
    TextCli,
    Unverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigWriter {
    Claude,
    Codex,
    #[serde(rename = "opencode")]
    OpenCode,
    Pi,
    Kimi,
    Qwen,
    Codebuddy,
    Copilot,
    Droid,
    #[serde(rename = "grok-build")]
    GrokBuild,
    Dsh,
    None,
}

/// Recorded integration state. Whether an entry can be launched now is
/// computed from its control recipe by `catalog_launch_support`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntegrationStatus {
    /// An adapter with real-Agent evidence for both coordinator and worker roles.
    Integrated,
    /// The driver is merged and the recipe resolves to a launch, but no real
    /// Agent of this entry has been run through it yet (RUNTIMES R4).
    Experimental,
    DriverPending,
    NotIntegrated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityStatus {
    Supported,
    Unsupported,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityAssessment {
    pub status: CapabilityStatus,
    pub evidence: Vec<CatalogEvidence>,
}

impl CapabilityAssessment {
    /// Whether this assessment has a versioned real-Agent test record.
    /// The status remains independent: an unsupported capability can have
    /// a tested negative result. Help, source and initialize are not tests.
    pub fn verified(&self) -> bool {
        self.evidence.iter().any(CatalogEvidence::is_runtime_test)
    }

    fn validate(&self) -> Result<(), CatalogError> {
        validate_evidence(&self.evidence, self.status != CapabilityStatus::Unknown)?;
        if self.status != CapabilityStatus::Unknown
            && !self.evidence.iter().any(|item| {
                matches!(
                    item.kind,
                    EvidenceKind::Help | EvidenceKind::Initialize | EvidenceKind::Test
                ) && item.version.is_some()
            })
        {
            return Err(CatalogError::InvalidEvidence);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentCapabilities {
    pub coordinator: CapabilityAssessment,
    pub worker: CapabilityAssessment,
    pub exact_resume: CapabilityAssessment,
    pub structured_events: CapabilityAssessment,
    pub pre_execution_approval: CapabilityAssessment,
    pub disable_all_tools: CapabilityAssessment,
    pub model_override: CapabilityAssessment,
    pub lab_tool_injection: CapabilityAssessment,
}

impl AgentCapabilities {
    fn validate(&self) -> Result<(), CatalogError> {
        for capability in [
            &self.coordinator,
            &self.worker,
            &self.exact_resume,
            &self.structured_events,
            &self.pre_execution_approval,
            &self.disable_all_tools,
            &self.model_override,
            &self.lab_tool_injection,
        ] {
            capability.validate()?;
        }
        Ok(())
    }

    /// Custom files cannot attest capabilities or enable restricted modes.
    pub(super) fn unknown() -> Self {
        let unknown = CapabilityAssessment {
            status: CapabilityStatus::Unknown,
            evidence: Vec::new(),
        };
        Self {
            coordinator: unknown.clone(),
            worker: unknown.clone(),
            exact_resume: unknown.clone(),
            structured_events: unknown.clone(),
            pre_execution_approval: unknown.clone(),
            disable_all_tools: unknown.clone(),
            model_override: unknown.clone(),
            lab_tool_injection: unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogEvidence {
    pub kind: EvidenceKind,
    pub version: Option<String>,
    pub date: String,
    #[serde(rename = "ref")]
    pub reference: String,
}

impl CatalogEvidence {
    /// A complete real-Agent run record, not a synthetic protocol fixture.
    /// Catalog authors must audit what the reference actually demonstrates;
    /// this check validates its kind and required metadata, not its contents.
    pub fn is_runtime_test(&self) -> bool {
        self.kind == EvidenceKind::Test
            && self.version.as_deref().is_some_and(text)
            && date(&self.date)
            && text(&self.reference)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    Help,
    Initialize,
    Test,
    Source,
    Documentation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotReloadState {
    Live,
    RequiresRestart,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigFieldKind {
    Channel,
    Model,
    ReasoningEffort,
    ConfigSource,
    AuthMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HotReloadRule {
    pub fields: Vec<ConfigFieldKind>,
    pub state: HotReloadState,
    pub evidence: Vec<CatalogEvidence>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerificationStatus {
    Verified,
    Unverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdministratorRequirement {
    Required,
    NotRequired,
    Unknown,
}

/// The shell in which a display-only install command was verified. A platform
/// is not a shell: Windows CMD syntax must not be offered as PowerShell input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InstallShell {
    #[serde(rename = "powershell")]
    PowerShell,
    #[serde(rename = "cmd")]
    Cmd,
    #[serde(rename = "posix_sh")]
    PosixSh,
}

/// Nonblocking, source-backed information for a future directory UI. `code`
/// identifies the notice but never selects program behavior or a control mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentNotice {
    pub code: String,
    pub message: String,
    pub evidence: Vec<CatalogEvidence>,
}

impl AgentNotice {
    fn validate(&self) -> Result<(), CatalogError> {
        if !identifier(&self.code) || !text(&self.message) {
            return Err(CatalogError::InvalidEntry);
        }
        validate_evidence(&self.evidence, true)
    }
}

/// Display-only instruction. This module never runs an installation command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallGuide {
    pub platform: CatalogPlatform,
    pub shell: InstallShell,
    pub method: String,
    pub command: Option<String>,
    pub prerequisites: Vec<String>,
    pub administrator: AdministratorRequirement,
    pub executes_remote_script: bool,
    pub source_url: String,
    /// Omitted for existing vendor guides; a bridge project is not the Agent vendor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_kind: Option<InstallSourceKind>,
    pub checked_at: String,
    pub status: VerificationStatus,
}

/// Copy-only native sign-in instructions. Verification is of the command
/// documented by the Agent, not of the user's login state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginGuide {
    pub platform: CatalogPlatform,
    pub shell: InstallShell,
    pub command: Option<String>,
    pub instruction: String,
    pub source_url: String,
    pub checked_at: String,
    pub status: VerificationStatus,
}

impl LoginGuide {
    pub fn can_copy(&self, shell: InstallShell) -> bool {
        self.shell == shell && self.status == VerificationStatus::Verified && self.command.is_some()
    }

    fn validate(&self) -> Result<(), CatalogError> {
        if !text(&self.instruction)
            || !https_url(&self.source_url)
            || !date(&self.checked_at)
            || match self.status {
                VerificationStatus::Verified => {
                    self.command.as_ref().is_none_or(|command| !text(command))
                }
                VerificationStatus::Unverified => self.command.is_some(),
            }
        {
            return Err(CatalogError::InvalidEntry);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallSourceKind {
    Vendor,
    Community,
}

impl InstallGuide {
    /// UI consumers must pass the user's selected shell, independently of the
    /// platform filter. No implicit shell inference or syntax translation.
    pub fn can_copy(&self, shell: InstallShell) -> bool {
        self.shell == shell && self.status == VerificationStatus::Verified && self.command.is_some()
    }

    fn validate(&self) -> Result<(), CatalogError> {
        if !text(&self.method)
            || self.prerequisites.len() > MAX_ITEMS
            || self.prerequisites.iter().any(|item| !text(item))
            || !https_url(&self.source_url)
            || !date(&self.checked_at)
            || match self.status {
                VerificationStatus::Verified => {
                    self.command.as_ref().is_none_or(|command| !text(command))
                }
                VerificationStatus::Unverified => self.command.is_some(),
            }
        {
            return Err(CatalogError::InvalidInstallGuide);
        }
        Ok(())
    }
}

fn validate_evidence(items: &[CatalogEvidence], required: bool) -> Result<(), CatalogError> {
    if (required && items.is_empty()) || items.len() > MAX_ITEMS {
        return Err(CatalogError::InvalidEvidence);
    }
    for item in items {
        if !date(&item.date)
            || !text(&item.reference)
            || item.version.as_ref().is_some_and(|version| !text(version))
            || (item.kind == EvidenceKind::Test && item.version.is_none())
        {
            return Err(CatalogError::InvalidEvidence);
        }
    }
    Ok(())
}

fn validate_paths(paths: &[PathRule]) -> Result<(), CatalogError> {
    if paths.len() > MAX_ITEMS {
        return Err(CatalogError::InvalidPathTemplate);
    }
    for rule in paths {
        rule.validate()?;
    }
    Ok(())
}

fn path_template(path: &str) -> bool {
    if path.len() > MAX_TEXT || !path.starts_with('{') {
        return false;
    }
    let Some(end) = path.find('}') else {
        return false;
    };
    let root = &path[1..end];
    let valid_root = matches!(root, "home" | "appdata" | "localappdata")
        || root.strip_prefix("env:").is_some_and(|name| {
            !name.is_empty()
                && name.len() <= 64
                && name.bytes().enumerate().all(|(index, ch)| {
                    ch == b'_' || ch.is_ascii_alphabetic() || (index > 0 && ch.is_ascii_digit())
                })
        });
    let suffix = &path[end + 1..];
    valid_root
        && (suffix.is_empty()
            || suffix.strip_prefix('/').is_some_and(|suffix| {
                suffix.split('/').all(|part| {
                    !part.is_empty()
                        && !matches!(part, "." | "..")
                        && part
                            .chars()
                            .all(|ch| ch.is_ascii_alphanumeric() || "._- ".contains(ch))
                })
            }))
}

fn argv(arg: &str) -> bool {
    if arg.is_empty() || arg.len() > MAX_TEXT {
        return false;
    }
    let remainder = arg
        .replace("{exe}", "")
        .replace("{model}", "")
        .replace("{session_id}", "");
    remainder
        .chars()
        .all(|ch| !ch.is_control() && !ch.is_whitespace() && !"{};&|><`$\\\"'".contains(ch))
}

fn npm_package(name: &str) -> bool {
    let pieces: Vec<_> = name.split('/').collect();
    match pieces.as_slice() {
        [plain] => identifier(plain),
        [scope, package] => scope.strip_prefix('@').is_some_and(identifier) && identifier(package),
        _ => false,
    }
}

fn executable_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && name
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"-_".contains(&ch))
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 80
        && value
            .bytes()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
        && value
            .bytes()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || b"._-".contains(&ch))
}

fn text(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= MAX_TEXT && !value.chars().any(char::is_control)
}

fn unique(items: &[String]) -> bool {
    items.iter().collect::<BTreeSet<_>>().len() == items.len()
}

fn date(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(index, ch)| {
            if matches!(index, 4 | 7) {
                *ch == b'-'
            } else {
                ch.is_ascii_digit()
            }
        })
        && ("01"..="12").contains(&&value[5..7])
        && ("01"..="31").contains(&&value[8..10])
}

fn https_url(value: &str) -> bool {
    let Some(rest) = value.strip_prefix("https://") else {
        return false;
    };
    text(value)
        && rest.split('/').next().is_some_and(|host| {
            !host.is_empty()
                && host
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || ".-".contains(ch))
        })
}
