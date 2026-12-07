use std::{collections::BTreeMap, fmt, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::NativeRuntime;

/// A native configuration format, independent of the Agent's execution driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigRuntime {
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
}

impl ConfigRuntime {
    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
            Self::Pi => "pi",
            Self::Kimi => "kimi",
            Self::Qwen => "qwen",
            Self::Codebuddy => "codebuddy",
            Self::Copilot => "copilot",
            Self::Droid => "droid",
            Self::GrokBuild => "grok-build",
            Self::Dsh => "dsh",
        }
    }

    pub fn is_toml(self) -> bool {
        matches!(self, Self::Codex | Self::Kimi | Self::GrokBuild)
    }

    pub fn paired_config(self) -> bool {
        matches!(self, Self::Pi | Self::Codebuddy | Self::Copilot | Self::Dsh)
    }

    pub fn primary_file(self) -> &'static str {
        match self {
            Self::Dsh => "cordis.patch.yml",
            _ => "settings.json",
        }
    }

    pub fn secondary_file(self) -> Option<&'static str> {
        match self {
            Self::Pi | Self::Codebuddy => Some("models.json"),
            Self::Copilot => Some("providers.json"),
            Self::Dsh => Some(".credentials.yaml"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthObserved {
    Present,
    Absent,
    Unknown,
}

impl From<NativeRuntime> for ConfigRuntime {
    fn from(runtime: NativeRuntime) -> Self {
        match runtime {
            NativeRuntime::Claude => Self::Claude,
            NativeRuntime::Codex => Self::Codex,
        }
    }
}

impl PartialEq<NativeRuntime> for ConfigRuntime {
    fn eq(&self, other: &NativeRuntime) -> bool {
        *self == Self::from(*other)
    }
}

impl PartialEq<ConfigRuntime> for NativeRuntime {
    fn eq(&self, other: &ConfigRuntime) -> bool {
        ConfigRuntime::from(*self) == *other
    }
}

/// Additional targets are supplied by the trusted launcher, never by HTTP.
/// Pi's target is settings.json; models.json in the same directory is one
/// confirmed, journalled configuration operation with it.
pub type AdditionalConfigTargets = BTreeMap<ConfigRuntime, PathBuf>;

/// Only a trusted host chooses these paths; there is no implicit user-home I/O.
#[derive(Debug, Clone)]
pub struct AgentConfigPaths {
    pub private_root: PathBuf,
    pub claude_settings: PathBuf,
    pub codex_config: PathBuf,
    pub forbidden_roots: Vec<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApiProtocol {
    AnthropicMessages,
    OpenaiResponses,
    OpenaiChat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApiAuthentication {
    XApiKey,
    Bearer,
    None,
}

/// A write-only input. It deliberately cannot be serialized into an HTTP view.
#[derive(Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum SecretUpdate {
    Keep,
    Set { value: String },
    Clear,
}

impl fmt::Debug for SecretUpdate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Keep => "Keep",
            Self::Set { .. } => "Set([REDACTED])",
            Self::Clear => "Clear",
        })
    }
}

/// A literal, credential-free proxy setting for Lab's explicit channel checks.
#[derive(Clone, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum HttpProxyUpdate {
    Keep,
    Set { url: String },
    Clear,
}

impl fmt::Debug for HttpProxyUpdate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Keep => "Keep",
            Self::Set { .. } => "Set([REDACTED])",
            Self::Clear => "Clear",
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelOrigin {
    #[default]
    Manual,
    Preset,
    Remote,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelModel {
    pub id: String,
    pub label: Option<String>,
    pub origin: ModelOrigin,
    pub observed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_efforts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tiers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_efforts: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_disabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_offered: Option<bool>,
}

impl ChannelModel {
    /// Resolves the effective effort levels for this model, prioritizing user
    /// overrides (`reasoning_disabled`, `custom_efforts`) over discovered
    /// upstream `reasoning_efforts`.
    pub fn effective_efforts(&self) -> Option<Vec<String>> {
        if self.reasoning_disabled == Some(true) {
            return Some(Vec::new());
        }
        if let Some(custom) = &self.custom_efforts
            && !custom.is_empty()
        {
            return Some(custom.clone());
        }
        if let Some(efforts) = &self.reasoning_efforts
            && !efforts.is_empty()
        {
            return Some(efforts.clone());
        }
        None
    }

    pub fn effective_fast_mode(&self) -> Option<bool> {
        self.fast_offered.or(self.fast_mode)
    }
}

/// Pure-std UTC RFC3339 timestamp for model observation metadata.
pub(crate) fn now_rfc3339() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (seconds / 86_400) as i64;
    let day_seconds = seconds % 86_400;
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    let hour = day_seconds / 3_600;
    let minute = day_seconds % 3_600 / 60;
    let second = day_seconds % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Shared defensive parser for upstream `/v1/models` capability metadata.
/// Ignores malformed/unknown values and rejects any string containing a secret.
pub(crate) fn populate_remote_model_metadata(
    model: &mut ChannelModel,
    row: &serde_json::Value,
    is_safe: impl Fn(&str) -> bool,
) {
    use serde_json::Value;
    const MAX_TOKEN_COUNT: u64 = 9_007_199_254_740_991;
    let bounded_u64 = |val: Option<&Value>| {
        val.and_then(Value::as_u64)
            .filter(|v| (1..=MAX_TOKEN_COUNT).contains(v))
    };
    let clean_token = |raw: &str| -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.len() > 64
            || trimmed.chars().any(char::is_control)
            || !is_safe(trimmed)
        {
            return None;
        }
        Some(trimmed.to_owned())
    };
    let push_unique = |out: &mut Vec<String>, raw: &str| {
        if out.len() >= 16 {
            return;
        }
        if let Some(tok) = clean_token(raw)
            && !out.iter().any(|existing| existing == &tok)
        {
            out.push(tok);
        }
    };

    let mut reasoning = row
        .get("reasoning")
        .and_then(Value::as_bool)
        .or_else(|| {
            row.pointer("/capabilities/supports/reasoning")
                .and_then(Value::as_bool)
        })
        .or_else(|| row.pointer("/capabilities/reasoning").and_then(Value::as_bool));

    let mut efforts = Vec::new();
    for source in [
        row.get("supported_reasoning_levels"),
        row.get("supportedReasoningEfforts"),
        row.get("reasoning_levels"),
        row.get("reasoning_efforts"),
        row.get("reasoningEfforts"),
        row.get("effort_levels"),
        row.pointer("/capabilities/supports/reasoning_effort"),
        row.pointer("/capabilities/reasoning_effort"),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(flag) = source.as_bool() {
            if flag && reasoning.is_none() {
                reasoning = Some(true);
            }
        } else if let Some(arr) = source.as_array() {
            for entry in arr.iter().take(32) {
                if let Some(s) = entry
                    .as_str()
                    .or_else(|| entry.get("effort").and_then(Value::as_str))
                    .or_else(|| entry.get("value").and_then(Value::as_str))
                    .or_else(|| entry.get("id").and_then(Value::as_str))
                {
                    push_unique(&mut efforts, s);
                }
            }
        } else if let Some(obj) = source.as_object() {
            for (key, val) in obj.iter().take(32) {
                if val.is_null() || val == &Value::Bool(false) {
                    continue;
                }
                push_unique(&mut efforts, key);
            }
        }
        if !efforts.is_empty() {
            break;
        }
    }

    let default_effort = [
        row.get("default_reasoning_level"),
        row.get("defaultReasoningEffort"),
        row.get("default_effort"),
        row.get("default_reasoning_effort"),
    ]
    .into_iter()
    .flatten()
    .find_map(|v| v.as_str().and_then(clean_token));

    let mut tiers = Vec::new();
    if let Some(arr) = row
        .get("service_tiers")
        .or_else(|| row.get("serviceTiers"))
        .and_then(Value::as_array)
    {
        for entry in arr.iter().take(32) {
            if let Some(s) = entry
                .as_str()
                .or_else(|| entry.get("id").and_then(Value::as_str))
                .or_else(|| entry.get("value").and_then(Value::as_str))
            {
                push_unique(&mut tiers, s);
            }
        }
    }

    let fast_mode = row
        .get("fast_mode")
        .or_else(|| row.get("fastMode"))
        .or_else(|| row.pointer("/capabilities/fast_mode"))
        .or_else(|| row.pointer("/capabilities/supports/fast_mode"))
        .and_then(Value::as_bool)
        .or_else(|| {
            row.get("capabilities")
                .and_then(Value::as_array)
                .is_some_and(|caps| {
                    caps.iter()
                        .any(|c| c.as_str() == Some("fast_mode"))
                })
                .then_some(true)
        });

    let context_window = bounded_u64(
        row.get("context_window")
            .or_else(|| row.get("context_length"))
            .or_else(|| row.get("max_input_tokens"))
            .or_else(|| row.get("contextWindow"))
            .or_else(|| row.pointer("/limit/context"))
            .or_else(|| row.pointer("/limits/context")),
    );
    let max_output_tokens = bounded_u64(
        row.get("max_output_tokens")
            .or_else(|| row.get("max_tokens"))
            .or_else(|| row.get("maxOutputTokens"))
            .or_else(|| row.pointer("/limit/output"))
            .or_else(|| row.pointer("/limits/output")),
    );

    if !efforts.is_empty() {
        if reasoning.is_none() {
            reasoning = Some(true);
        }
        model.reasoning_efforts = Some(efforts);
    }
    model.reasoning = reasoning;
    model.default_effort = default_effort;
    if !tiers.is_empty() {
        model.service_tiers = Some(tiers);
    }
    model.fast_mode = fast_mode;
    model.context_window = context_window;
    model.max_output_tokens = max_output_tokens;
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelInput {
    pub name: String,
    pub preset_id: Option<String>,
    pub provider_label: String,
    pub protocol: ApiProtocol,
    pub base_url: String,
    pub auth: ApiAuthentication,
    pub key: SecretUpdate,
    /// Write-only per-header patches. Omitted or empty patches keep saved headers.
    #[serde(default)]
    pub headers: BTreeMap<String, SecretUpdate>,
    /// Omission keeps the existing check proxy; it never changes Agent networking.
    #[serde(default)]
    pub http_proxy: Option<HttpProxyUpdate>,
    pub models: Vec<ChannelModel>,
    pub default_model: Option<String>,
    pub allow_loopback_http: bool,
}

impl fmt::Debug for ChannelInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Inputs have not been validated yet: even a purported URL or label
        // may contain a pasted credential. Never format their raw text.
        f.debug_struct("ChannelInput")
            .field("protocol", &self.protocol)
            .field("auth", &self.auth)
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

/// This is the only public representation of a saved channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelView {
    pub id: String,
    pub version: u64,
    pub name: String,
    pub preset_id: Option<String>,
    pub provider_label: String,
    pub protocol: ApiProtocol,
    pub base_url: String,
    pub auth: ApiAuthentication,
    pub key_mask: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub header_masks: BTreeMap<String, String>,
    /// Validated HTTP(S) origin only: no credentials, path, query or fragment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_proxy: Option<String>,
    pub models: Vec<ChannelModel>,
    pub default_model: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AntigravityAuthMode {
    #[default]
    Auto,
    GoogleAccount,
    LocalApiKey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AntigravityResolvedAuth {
    GoogleAccount,
    LocalApiKey,
}

impl From<AntigravityResolvedAuth> for AntigravityAuthMode {
    fn from(value: AntigravityResolvedAuth) -> Self {
        match value {
            AntigravityResolvedAuth::GoogleAccount => Self::GoogleAccount,
            AntigravityResolvedAuth::LocalApiKey => Self::LocalApiKey,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AntigravityAuthResolution {
    Explicit,
    LocalConfigPresent,
    NativeLogin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AntigravityConfigSource {
    Magpie,
    Environment,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AntigravityEndpointReason {
    Environment,
    ResolvedAtLaunch,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeAuthLocalConfig {
    pub source: AntigravityConfigSource,
    pub model: Option<String>,
    pub models: usize,
    pub endpoint: Option<String>,
    pub endpoint_reason: AntigravityEndpointReason,
    pub key_mask: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeAuthView {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_id: Option<String>,
    pub runtime: String,
    pub version: u64,
    pub mode: AntigravityAuthMode,
    pub resolved: AntigravityResolvedAuth,
    pub resolution: AntigravityAuthResolution,
    pub local_config: RuntimeAuthLocalConfig,
    pub hot_reload: super::HotReloadState,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeAuthWrite {
    pub command_id: String,
    pub expected_version: String,
    pub mode: AntigravityAuthMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppliedStatus {
    Unmanaged,
    Managed,
    Restored,
    Released,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedConfigView {
    pub runtime: ConfigRuntime,
    pub version: u64,
    pub target_path: PathBuf,
    pub status: AppliedStatus,
    pub channel_id: Option<String>,
    pub channel_version: Option<u64>,
    /// Last Lab-written channel after release; not current management or drift evidence.
    #[serde(default)]
    pub released_channel_id: Option<String>,
    pub pending_write: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<NativeConfigSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeConfigSummary {
    pub state: String,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub base_host: Option<String>,
}

/// Non-sensitive facts of the Lab channel applied to one runtime's native
/// file, for a launch observation (CONFIG DESIGN §6.2): never a URL, key,
/// backup or file content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedChannelFacts {
    pub channel_id: String,
    pub channel_version: u64,
    pub name: String,
    pub provider_label: String,
    pub protocol: ApiProtocol,
    /// The endpoint's host name only.
    pub base_host: Option<String>,
    /// The native file's top-level `model` when it was checked.
    pub model: Option<String>,
    /// Codex: the native file's `model_provider` (the Lab provider table).
    pub model_provider: Option<String>,
    /// The native file Lab wrote. The caller decides whether a process reads it.
    pub target_path: PathBuf,
}

/// Whether one runtime's native file currently carries a Lab channel that can
/// be attributed, checked against its owned fields and the saved channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppliedChannelState {
    /// No Lab channel manages the file: never applied, restored or released.
    Unmanaged,
    /// A confirmed write still awaits its crash reconciliation.
    Pending,
    /// Lab-owned fields changed outside Lab (or the file no longer parses).
    Drifted,
    /// The applied channel was saved again, or removed, without re-applying.
    ChannelChanged,
    Active(AppliedChannelFacts),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum NativeConfigAction {
    Apply {
        channel_id: String,
        channel_version: u64,
    },
    Restore,
    Rollback,
}

#[derive(Debug, Clone)]
pub struct NativePreviewRequest<R = NativeRuntime> {
    pub runtime: R,
    pub expected_version: u64,
    pub action: NativeConfigAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum FieldDisplay {
    Absent,
    Masked,
    Value(serde_json::Value),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldChangeKind {
    Add,
    Change,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeFieldDiff {
    pub path: String,
    pub change: FieldChangeKind,
    pub before: FieldDisplay,
    pub after: FieldDisplay,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeConfigPreview {
    pub preview_id: String,
    pub runtime: ConfigRuntime,
    pub target_path: PathBuf,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_paths: Vec<PathBuf>,
    pub expected_version: u64,
    pub action: NativeConfigAction,
    pub changes: Vec<NativeFieldDiff>,
    pub warnings: Vec<String>,
    pub valid_for_seconds: u64,
}

/// Non-sensitive restart input; a restored target need not name a Lab channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeConfigTarget {
    pub provider: Option<String>,
    pub model: Option<String>,
    pub base_host: Option<String>,
    pub requires_native_resolution: bool,
}

/// Port for root's ConfigChanged consumer. No collaborator is invoked here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeConfigChanged {
    pub runtime: ConfigRuntime,
    pub target_path: PathBuf,
    pub applied_version: u64,
    pub changed_fields: Vec<String>,
    pub target: NativeConfigTarget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeWriteReceipt {
    pub command_id: String,
    pub runtime: ConfigRuntime,
    pub applied_version: u64,
    pub status: AppliedStatus,
    pub backup_id: Option<String>,
    pub change: Option<NativeConfigChanged>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelWriteReceipt {
    pub command_id: String,
    pub channel: ChannelView,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteChannelReceipt {
    pub command_id: String,
    pub channel_id: String,
    pub deleted_version: u64,
}

/// The HTTP operation query never exposes a private journal or native backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "receipt",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum AgentConfigOperation {
    ChannelWrite(ChannelWriteReceipt),
    ChannelDelete(DeleteChannelReceipt),
    RuntimeAuth(RuntimeAuthView),
    NativeWrite(NativeWriteReceipt),
    NativePending {
        command_id: String,
        runtime: ConfigRuntime,
        applied_version: u64,
    },
    NativeAborted {
        command_id: String,
    },
    Check(super::checks::CheckView),
    Scan(super::checks::ScanView),
}

/// Binds a native confirmation route before either mutation or replay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeActionKind {
    Apply,
    Restore,
    Rollback,
}
