//! Account availability and the mutually exclusive model source used by Lab.
//! Mechanism references: Orca managed-account-types.ts / codex-config-mirror.ts
//! (a custom provider overrides OAuth); Antumi agent-accounts.ts / model-providers.ts
//! (separate account and API-provider records); Magpie internal/agent/claude.go
//! (`claudeRouted`, `ANTHROPIC_BASE_URL` / `ANTHROPIC_AUTH_TOKEN`) and
//! internal/provider/account.go (`parseClaudeCredentials` requires non-empty
//! `claudeAiOauth.accessToken`, ignoring `mcpOAuth`-only or cleared files).
//! No credential secret value is ever retained, logged, or returned.
//! Cursor/Grok login-file locations: Magpie internal/provider/{cursor,grok}.go;
//! mixed configuration stores: internal/agent/{cline,dsh,hermes,omp}.go.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    AgentCatalog, AgentConfigError, AgentConfigService, AntigravityConfigSource,
    AntigravityResolvedAuth, AppliedChannelState, AppliedStatus, CatalogPlatform, ConfigRuntime,
    DiscoveryEnvironment, VerificationStatus, io,
};

const CREDENTIALS_MAX_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAccountStatus {
    SignedIn,
    SignedOut,
    Unknown,
    OverriddenByChannel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderAccountAuthKind {
    NativeCli,
    OauthBrowser,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderAccount {
    pub id: String,
    pub provider_id: String,
    pub provider_label: String,
    pub runtimes: Vec<String>,
    pub auth_kind: ProviderAccountAuthKind,
    pub status: ProviderAccountStatus,
    pub active_channel_id: Option<String>,
    pub active_channel_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_model: Option<String>,
    #[serde(default)]
    pub can_use_api_channel: bool,
    pub login_command: Option<String>,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelSourceMode {
    ProviderAccount,
    ApiChannel,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentModelSource {
    pub runtime: String,
    pub mode: ModelSourceMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub provider_account_id: Option<String>,
    pub channel_id: Option<String>,
    pub channel_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    pub active_model: Option<String>,
    pub can_use_api_channel: bool,
    pub can_use_provider_account: bool,
    pub detail: String,
}

struct AccountDefinition {
    runtime: &'static str,
    provider: &'static str,
    label: &'static str,
    writer: Option<ConfigRuntime>,
}

const ACCOUNTS: &[AccountDefinition] = &[
    AccountDefinition {
        runtime: "claude",
        provider: "anthropic",
        label: "Anthropic / Claude 账户",
        writer: Some(ConfigRuntime::Claude),
    },
    AccountDefinition {
        runtime: "codex",
        provider: "openai",
        label: "OpenAI / ChatGPT 账户",
        writer: Some(ConfigRuntime::Codex),
    },
    AccountDefinition {
        runtime: "antigravity",
        provider: "google",
        label: "Google / Antigravity 账户",
        writer: None,
    },
    AccountDefinition {
        runtime: "copilot",
        provider: "github",
        label: "GitHub Copilot",
        writer: Some(ConfigRuntime::Copilot),
    },
    AccountDefinition {
        runtime: "cursor",
        provider: "cursor",
        label: "Cursor 账户",
        writer: None,
    },
    AccountDefinition {
        runtime: "grok-build",
        provider: "xai",
        label: "xAI / Grok 账户",
        writer: Some(ConfigRuntime::GrokBuild),
    },
    AccountDefinition {
        runtime: "kimi",
        provider: "moonshot",
        label: "Moonshot / Kimi 账户",
        writer: Some(ConfigRuntime::Kimi),
    },
    AccountDefinition {
        runtime: "dsh",
        provider: "deepseek",
        label: "DeepSeek 账户",
        writer: Some(ConfigRuntime::Dsh),
    },
    AccountDefinition {
        runtime: "mimocode",
        provider: "xiaomi",
        label: "Xiaomi / MiMo 账户",
        writer: None,
    },
    AccountDefinition {
        runtime: "minimax-code",
        provider: "minimax",
        label: "MiniMax 账户",
        writer: None,
    },
    AccountDefinition {
        runtime: "qwen",
        provider: "alibaba",
        label: "阿里云百炼 / Qwen 账户",
        writer: Some(ConfigRuntime::Qwen),
    },
    AccountDefinition {
        runtime: "codebuddy",
        provider: "tencent",
        label: "腾讯 CodeBuddy 账户",
        writer: Some(ConfigRuntime::Codebuddy),
    },
    AccountDefinition {
        runtime: "mistral",
        provider: "mistral",
        label: "Mistral Vibe 账户",
        writer: None,
    },
    AccountDefinition {
        runtime: "opencode",
        provider: "opencode",
        label: "OpenCode 原生账户",
        writer: Some(ConfigRuntime::OpenCode),
    },
    AccountDefinition {
        runtime: "pi",
        provider: "pi",
        label: "Pi 原生提供商账户",
        writer: Some(ConfigRuntime::Pi),
    },
    AccountDefinition {
        runtime: "droid",
        provider: "factory",
        label: "Factory / Droid 账户",
        writer: Some(ConfigRuntime::Droid),
    },
    AccountDefinition {
        runtime: "hermes",
        provider: "hermes",
        label: "Hermes Agent 账户",
        writer: None,
    },
    AccountDefinition {
        runtime: "omp",
        provider: "omp",
        label: "OMP 原生提供商账户",
        writer: None,
    },
    AccountDefinition {
        runtime: "cline",
        provider: "cline",
        label: "Cline 账户",
        writer: None,
    },
    AccountDefinition {
        runtime: "commandcode",
        provider: "commandcode",
        label: "Command Code 账户",
        writer: None,
    },
    AccountDefinition {
        runtime: "kilocode",
        provider: "kilocode",
        label: "Kilo Code 账户",
        writer: None,
    },
    AccountDefinition {
        runtime: "snow",
        provider: "snow",
        label: "Snow CLI 本地配置档",
        writer: None,
    },
    AccountDefinition {
        runtime: "stepcode",
        provider: "stepfun",
        label: "阶跃星辰 / Step Code 账户",
        writer: None,
    },
    AccountDefinition {
        runtime: "amp",
        provider: "amp",
        label: "Amp 账户",
        writer: None,
    },
    AccountDefinition {
        runtime: "gemini",
        provider: "google-gemini-legacy",
        label: "Google / Gemini CLI 账户（旧版）",
        writer: None,
    },
    AccountDefinition {
        runtime: "devin",
        provider: "devin",
        label: "Devin 账户",
        writer: None,
    },
];

impl AgentConfigService {
    pub fn agent_model_source(
        &self,
        runtime: &str,
        environment: &DiscoveryEnvironment,
    ) -> Result<AgentModelSource, AgentConfigError> {
        let definition = ACCOUNTS
            .iter()
            .find(|entry| entry.runtime == runtime)
            .ok_or(AgentConfigError::NotFound)?;
        let mut result = AgentModelSource {
            runtime: runtime.into(),
            mode: ModelSourceMode::ProviderAccount,
            source: Some("native".into()),
            provider_account_id: Some(runtime.into()),
            channel_id: None,
            channel_name: None,
            base_url: None,
            active_model: None,
            can_use_api_channel: definition.writer.is_some() || runtime == "antigravity",
            can_use_provider_account: true,
            detail: "沿用原生登录或本机默认配置。".into(),
        };
        if runtime == "antigravity" {
            let auth = self.antigravity_auth(environment)?;
            if auth.resolved == AntigravityResolvedAuth::LocalApiKey {
                result.mode = ModelSourceMode::ApiChannel;
                result.source = Some(
                    if auth.local_config.source == AntigravityConfigSource::Magpie {
                        "magpie"
                    } else {
                        "custom_api"
                    }
                    .into(),
                );
                result.provider_account_id = None;
                result.base_url = auth.local_config.endpoint;
                result.active_model = auth.local_config.model;
                result.detail = if auth.local_config.source == AntigravityConfigSource::Magpie {
                    result.channel_name = Some("本机 Magpie".into());
                    "当前使用本机 Magpie 配置。"
                } else {
                    "当前使用本机 API 配置。"
                }
                .into();
                // Native API configuration has no Lab application record.
                // An equal endpoint alone does not establish channel identity.
            } else {
                result.source = Some("native".into());
                result.detail = "当前使用 Google 官方账户登录。".into();
            }
            return Ok(result);
        }
        if runtime == "gemini" {
            let catalog =
                super::builtin_catalog().map_err(|_| AgentConfigError::UnsupportedSchema)?;
            if let Some(entry) = catalog.get(runtime) {
                result.active_model = super::native_models::native_model_choices(
                    entry,
                    environment,
                    None,
                    &BTreeMap::new(),
                )
                .default_model;
            }
        }
        if let Some(writer) = definition
            .writer
            .filter(|writer| self.native_target(*writer).is_some())
        {
            let applied = self.applied(writer)?;
            let magpie_origin = super::magpie_local::configured_gateway_origin(environment);
            result.active_model = applied
                .current
                .as_ref()
                .and_then(|current| current.model.clone());
            if applied.status == AppliedStatus::Managed {
                result.mode = ModelSourceMode::ApiChannel;
                result.provider_account_id = None;
                result.channel_id = applied.channel_id;
                let matched_channel = self
                    .channels()?
                    .into_iter()
                    .find(|channel| Some(&channel.id) == result.channel_id.as_ref());
                let is_magpie = matched_channel.as_ref().is_some_and(|channel| {
                    channel.preset_id.as_deref() == Some("magpie-local")
                        || magpie_origin.as_deref().is_some_and(|origin| {
                            super::magpie_local::channel_matches_origin(channel, origin)
                        })
                });
                result.source = Some(if is_magpie { "magpie" } else { "channel" }.into());
                result.channel_name = matched_channel.as_ref().map(|channel| channel.name.clone());
                result.base_url = matched_channel.map(|channel| channel.base_url);
                result.detail = match self.applied_channel(writer)? {
                    AppliedChannelState::Active(_) => "当前使用 Lab 已应用的 API 渠道。",
                    AppliedChannelState::Drifted => {
                        "Lab 已应用 API 渠道，但原生配置已在外部修改，请重新预览核对。"
                    }
                    AppliedChannelState::ChannelChanged => {
                        "当前原生配置仍使用已应用渠道的旧版本，更新后需重新应用。"
                    }
                    AppliedChannelState::Pending => "本机配置写入尚待恢复核对。",
                    AppliedChannelState::Unmanaged => {
                        return Err(AgentConfigError::VersionConflict);
                    }
                }
                .into();
            } else if applied.pending_write {
                result.detail = "本机配置写入尚待恢复核对，保留上次已确认的模型来源。".into();
            } else if applied
                .current
                .as_ref()
                .is_some_and(|current| current.state == "unreadable")
            {
                result.detail = "沿用本机默认配置；当前配置无法读取，活动模型未知。".into();
            } else if let Some(obs) =
                self.native_source_observation(writer, magpie_origin.as_deref())?
            {
                result.active_model = obs.active_model.or(result.active_model);
                if obs.raw_base_url_matches_magpie {
                    result.mode = ModelSourceMode::ApiChannel;
                    result.source = Some("magpie".into());
                    result.provider_account_id = None;
                    result.channel_id = None;
                    result.channel_name = Some("本机 Magpie".into());
                    result.base_url = magpie_origin.or(obs.public_base_url);
                    result.detail = "当前使用本机 Magpie 网关提供模型。".into();
                } else if (obs.has_base_url && !obs.is_official_endpoint)
                    || obs.has_explicit_api_auth
                {
                    result.mode = ModelSourceMode::ApiChannel;
                    result.source = Some("custom_api".into());
                    result.provider_account_id = None;
                    result.base_url = obs.public_base_url;
                    result.detail = match obs.base_host {
                        Some(host) => format!("当前使用本机 API 配置（{host}）。"),
                        None => "当前使用本机 API 密钥或自定义提供方配置。".into(),
                    };
                }
            }
        }
        if runtime == "codex" && result.mode == ModelSourceMode::ProviderAccount {
            let auth_file = codex_auth_file(self, environment);
            if codex_auth_presence(auth_file.as_deref()).is_some_and(|auth| auth.uses_api_key) {
                result.mode = ModelSourceMode::ApiChannel;
                result.source = Some("custom_api".into());
                result.provider_account_id = None;
                result.detail = "当前使用 Codex 本机 API Key 配置。".into();
            }
        }
        Ok(result)
    }

    pub fn provider_accounts(
        &self,
        environment: &DiscoveryEnvironment,
        catalog: &AgentCatalog,
    ) -> Result<Vec<ProviderAccount>, AgentConfigError> {
        ACCOUNTS
            .iter()
            .map(|definition| {
                let source = self.agent_model_source(definition.runtime, environment)?;
                let (status, detail) = if source.mode == ModelSourceMode::ApiChannel {
                    (ProviderAccountStatus::OverriddenByChannel, source.detail)
                } else {
                    account_presence(self, definition, environment)
                };
                let login_command = catalog.get(definition.runtime).and_then(|entry| {
                    entry
                        .login_guides
                        .iter()
                        .find(|guide| {
                            (matches!(guide.platform, CatalogPlatform::Any)
                                || guide.platform == environment.platform)
                                && guide.status == VerificationStatus::Verified
                        })
                        .and_then(|guide| guide.command.clone())
                });
                Ok(ProviderAccount {
                    id: definition.runtime.into(),
                    provider_id: definition.provider.into(),
                    provider_label: definition.label.into(),
                    runtimes: vec![definition.runtime.into()],
                    auth_kind: if definition.runtime == "antigravity" {
                        ProviderAccountAuthKind::OauthBrowser
                    } else {
                        ProviderAccountAuthKind::NativeCli
                    },
                    status,
                    active_channel_id: source.channel_id,
                    active_channel_name: source.channel_name,
                    active_source: Some(
                        match source.source.as_deref() {
                            Some("magpie") => "magpie",
                            Some("channel") => "channel",
                            Some("custom_api") => "custom_api",
                            _ => "native_account",
                        }
                        .into(),
                    ),
                    active_base_url: source.base_url,
                    active_model: source.active_model,
                    can_use_api_channel: source.can_use_api_channel,
                    login_command,
                    detail,
                })
            })
            .collect()
    }
}

/// OAuth JSON stores require actual non-empty credential fields. Files whose
/// credential schema is not established retain their native metadata policy.
fn account_presence(
    service: &AgentConfigService,
    definition: &AccountDefinition,
    environment: &DiscoveryEnvironment,
) -> (ProviderAccountStatus, String) {
    let home = environment.home.as_ref().filter(|home| home.is_absolute());
    let target_dir = definition
        .writer
        .and_then(|runtime| service.native_target(runtime))
        .and_then(|path| path.parent())
        .map(|path| path.to_path_buf());
    let home_dir = |suffix: &str| home.map(|home| home.join(suffix));
    let env_dir = |name: &str| {
        environment
            .variables
            .get(name)
            .filter(|dir| dir.is_absolute())
            .cloned()
    };
    if definition.runtime == "claude" {
        let credentials = target_dir.map(|dir| dir.join(".credentials.json"));
        return claude_account_presence(credentials.as_deref(), environment.platform);
    }
    if definition.runtime == "codex" {
        let file = codex_auth_file(service, environment);
        return codex_account_presence(file.as_deref());
    }
    let (file, dedicated, absent_known): (Option<PathBuf>, bool, bool) = match definition.runtime {
        "antigravity" => (
            home_dir(".gemini/antigravity-cli/antigravity-oauth-token"),
            true,
            false,
        ),
        "gemini" => (home_dir(".gemini/oauth_creds.json"), true, true),
        "cursor" => {
            // Magpie cursorAuthFile: native sign-in file off macOS Keychain.
            // cli-config.json also contains ordinary settings, so it is not
            // a sign-in marker. Never query the Keychain or execute the CLI.
            let file = match environment.platform {
                CatalogPlatform::Windows => environment
                    .appdata
                    .as_ref()
                    .filter(|dir| dir.is_absolute())
                    .cloned()
                    .or_else(|| env_dir("APPDATA"))
                    .or_else(|| home_dir("AppData/Roaming"))
                    .map(|dir| dir.join("Cursor/auth.json")),
                CatalogPlatform::Linux => env_dir("XDG_CONFIG_HOME")
                    .or_else(|| home_dir(".config"))
                    .map(|dir| dir.join("cursor/auth.json")),
                CatalogPlatform::Macos => home_dir(".cursor/auth.json"),
                CatalogPlatform::Any => None,
            };
            (
                file,
                true,
                environment.platform != CatalogPlatform::Macos,
            )
        }
        "grok-build" => (
            env_dir("GROK_HOME")
                .or_else(|| home_dir(".grok"))
                .map(|dir| dir.join("auth.json")),
            true,
            true,
        ),
        "qwen" => (
            target_dir
                .or_else(|| home_dir(".qwen"))
                .map(|dir| dir.join("oauth_creds.json")),
            true,
            true,
        ),
        "kimi" => (
            target_dir.or_else(|| home_dir(".kimi"))
                .map(|dir| dir.join("credentials/kimi-code.json")),
            true,
            false,
        ),
        "pi" => (target_dir.map(|dir| dir.join("auth.json")), false, false),
        "opencode" => {
            let data = env_dir("XDG_DATA_HOME").or_else(|| home_dir(".local/share"));
            (data.map(|dir| dir.join("opencode/auth.json")), false, true)
        }
        "mimocode" => {
            let data = env_dir("XDG_DATA_HOME").or_else(|| home_dir(".local/share"));
            (data.map(|dir| dir.join("mimocode/auth.json")), false, true)
        }
        "kilocode" => {
            let data = env_dir("XDG_DATA_HOME").or_else(|| home_dir(".local/share"));
            (data.map(|dir| dir.join("kilo/auth.json")), false, true)
        }
        "commandcode" => (home_dir(".commandcode/auth.json"), true, true),
        "stepcode" => (home_dir(".stepcode/auth.json"), false, true),
        "devin" => {
            let file = match environment.platform {
                CatalogPlatform::Windows => environment
                    .appdata
                    .as_ref()
                    .filter(|dir| dir.is_absolute())
                    .cloned()
                    .or_else(|| env_dir("APPDATA"))
                    .or_else(|| home_dir("AppData/Roaming"))
                    .map(|dir| dir.join("devin/credentials.toml")),
                CatalogPlatform::Linux | CatalogPlatform::Macos => env_dir("XDG_DATA_HOME")
                    .or_else(|| home_dir(".local/share"))
                    .map(|dir| dir.join("devin/credentials.toml")),
                CatalogPlatform::Any => None,
            };
            (file, true, true)
        }
        // These CLIs may keep login in a system store or in a settings file
        // containing both API keys and account data. Directory presence alone
        // says nothing about sign-in; keep the existing native login entry.
        _ => (None, false, false),
    };
    let Some(file) = file else {
        return (
            ProviderAccountStatus::Unknown,
            "原生账户状态尚未取得，请通过原生登录入口确认。".into(),
        );
    };
    if matches!(definition.runtime, "qwen" | "kimi" | "grok-build" | "gemini" | "commandcode") {
        return json_account_presence(&file, definition.runtime, absent_known);
    }
    match fs::symlink_metadata(file) {
        Ok(metadata) if metadata.is_file() && metadata.len() > 0 && dedicated => (
            ProviderAccountStatus::SignedIn,
            "已检测到本机原生登录记录。".into(),
        ),
        Ok(metadata) if metadata.is_file() && metadata.len() > 0 => (
            ProviderAccountStatus::Unknown,
            "已检测到本机认证存储；其可能包含账户或 API Key，登录类型由原生 Agent 确认。".into(),
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && absent_known => (
            ProviderAccountStatus::SignedOut,
            "未检测到本机原生登录记录。".into(),
        ),
        _ => (
            ProviderAccountStatus::Unknown,
            "本机文件不足以确认登录状态，请通过原生登录入口确认。".into(),
        ),
    }
}

fn codex_auth_file(
    service: &AgentConfigService,
    environment: &DiscoveryEnvironment,
) -> Option<PathBuf> {
    service
        .native_target(ConfigRuntime::Codex)
        .and_then(Path::parent)
        .map(|dir| dir.join("auth.json"))
        .or_else(|| {
            environment
                .variables
                .get("CODEX_HOME")
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join("auth.json"))
        })
        .or_else(|| {
            environment
                .home
                .as_ref()
                .filter(|dir| dir.is_absolute())
                .map(|dir| dir.join(".codex/auth.json"))
        })
}

/// Only booleans survive the bounded in-memory credential read.
fn credential_facts<T>(file: &Path, inspect: impl FnOnce(&Value) -> T) -> Result<Option<T>, ()> {
    let Some(bytes) = io::read_with_limit(file, CREDENTIALS_MAX_BYTES).map_err(|_| ())? else {
        return Ok(None);
    };
    let parsed = serde_json::from_slice::<Value>(&bytes).map_err(|_| ());
    drop(bytes);
    let parsed = parsed?;
    if !parsed.is_object() {
        return Err(());
    }
    let facts = inspect(&parsed);
    drop(parsed);
    Ok(Some(facts))
}

fn non_empty_credential(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|value| !value.trim().is_empty())
}

#[derive(Default)]
struct CodexAuthPresence {
    has_oauth: bool,
    uses_api_key: bool,
}

fn codex_auth_presence(file: Option<&Path>) -> Option<CodexAuthPresence> {
    credential_facts(file?, |root| {
        let has_oauth = ["/tokens/access_token", "/tokens/id_token"]
            .iter()
            .any(|path| non_empty_credential(root.pointer(path)));
        let has_key = non_empty_credential(root.get("OPENAI_API_KEY"));
        CodexAuthPresence {
            has_oauth,
            uses_api_key: has_key
                && (!has_oauth || root.get("auth_mode").and_then(Value::as_str) == Some("apikey")),
        }
    })
    .ok()
    .map(|facts| facts.unwrap_or_default())
}

fn codex_account_presence(file: Option<&Path>) -> (ProviderAccountStatus, String) {
    match codex_auth_presence(file) {
        Some(facts) if facts.has_oauth && !facts.uses_api_key => (
            ProviderAccountStatus::SignedIn,
            "已检测到本机 ChatGPT OAuth 登录凭据。".into(),
        ),
        Some(_) => (
            ProviderAccountStatus::SignedOut,
            "未检测到本机 ChatGPT OAuth 登录凭据。".into(),
        ),
        None => (
            ProviderAccountStatus::Unknown,
            "本机凭据文件不足以确认登录状态，请通过原生登录入口确认。".into(),
        ),
    }
}

fn json_account_presence(
    file: &Path,
    runtime: &str,
    absent_known: bool,
) -> (ProviderAccountStatus, String) {
    // Magpie provider/grok.go stores named {key} records; Command Code's
    // native subscription file uses apiKey (provider/commandcode_plan.go).
    let facts = credential_facts(file, |root| match runtime {
        "grok-build" => root.as_object().is_some_and(|entries| {
            entries
                .values()
                .any(|entry| non_empty_credential(entry.get("key")))
        }),
        "commandcode" => non_empty_credential(root.get("apiKey")),
        _ => ["access_token", "refresh_token", "id_token"]
            .iter()
            .any(|field| non_empty_credential(root.get(*field))),
    });
    match facts {
        Ok(Some(true)) => (
            ProviderAccountStatus::SignedIn,
            "已检测到本机原生登录凭据。".into(),
        ),
        Ok(Some(false)) => (
            ProviderAccountStatus::SignedOut,
            "本机登录记录中没有有效凭据字段。".into(),
        ),
        Ok(None) if absent_known => (
            ProviderAccountStatus::SignedOut,
            "未检测到本机原生登录记录。".into(),
        ),
        _ => (
            ProviderAccountStatus::Unknown,
            "本机文件不足以确认登录状态，请通过原生登录入口确认。".into(),
        ),
    }
}

/// Checks Claude Code's `.credentials.json` strictly for a non-empty
/// `claudeAiOauth.accessToken` (matching Magpie's `parseClaudeCredentials`).
/// Files containing only `mcpOAuth` or cleared/empty OAuth fields are treated as
/// signed out (or unknown on macOS where Keychain may still hold the session).
/// Token values are inspected in memory and dropped immediately without retention.
fn claude_account_presence(
    file: Option<&Path>,
    platform: CatalogPlatform,
) -> (ProviderAccountStatus, String) {
    let Some(file) = file else {
        return (
            ProviderAccountStatus::Unknown,
            "原生账户状态尚未取得，请通过原生登录入口确认。".into(),
        );
    };
    let absent_or_cleared = || {
        if platform == CatalogPlatform::Macos {
            (
                ProviderAccountStatus::Unknown,
                "macOS 凭据可能位于系统钥匙串中，请通过原生登录入口确认。".into(),
            )
        } else {
            (
                ProviderAccountStatus::SignedOut,
                "未检测到本机 Claude 官方订阅登录凭据。".into(),
            )
        }
    };
    let bytes = match io::read_with_limit(file, CREDENTIALS_MAX_BYTES) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return absent_or_cleared(),
        Err(_) => {
            return (
                ProviderAccountStatus::Unknown,
                "本机文件不足以确认登录状态，请通过原生登录入口确认。".into(),
            );
        }
    };
    let parsed = serde_json::from_slice::<Value>(&bytes);
    drop(bytes);
    let Ok(Value::Object(root)) = parsed else {
        return (
            ProviderAccountStatus::Unknown,
            "本机凭据文件格式无法确认，请通过原生登录入口确认。".into(),
        );
    };
    let has_oauth_token = root
        .get("claudeAiOauth")
        .and_then(Value::as_object)
        .and_then(|oauth| oauth.get("accessToken"))
        .and_then(Value::as_str)
        .is_some_and(|token| !token.trim().is_empty());
    drop(root);
    if has_oauth_token {
        (
            ProviderAccountStatus::SignedIn,
            "已检测到本机 Claude 官方 OAuth 登录凭据。".into(),
        )
    } else {
        absent_or_cleared()
    }
}
