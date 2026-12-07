//! Public connection drafts from native configuration, using the same lossless
//! format reader as confirmed writes. Only endpoints, protocol, models, and a
//! masked observation of native authentication are selected. The caller edits
//! and saves through the ordinary channel form.

use std::{
    fmt,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    AgentConfigError, ApiAuthentication, ApiProtocol, AuthObserved, ChannelModel, ConfigRuntime,
    ModelOrigin, channel_headers::mask_key, native_edit::NativeDocument, validation,
};

const MAX_DRAFTS: usize = 128;
const MAX_MODELS: usize = 5000;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeChannelDraft {
    pub source_id: String,
    pub name: String,
    pub provider_label: String,
    pub protocol: ApiProtocol,
    pub base_url: String,
    pub suggested_auth: ApiAuthentication,
    pub auth_observed: AuthObserved,
    pub key_mask: Option<String>,
    pub models: Vec<ChannelModel>,
    pub default_model: Option<String>,
}

impl fmt::Debug for NativeChannelDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeChannelDraft")
            .field("source_id", &self.source_id)
            .field("protocol", &self.protocol)
            .field("models", &self.models.len())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeChannelDrafts {
    pub runtime: ConfigRuntime,
    pub target_path: PathBuf,
    pub additional_paths: Vec<PathBuf>,
    pub drafts: Vec<NativeChannelDraft>,
    /// Stable codes only; native source text is never interpolated in notices.
    pub notices: Vec<String>,
}

/// Aggregate import policy only. Per-runtime drafts retain their original
/// source identities and authentication observations for direct callers.
pub(super) fn collapse_drafts(items: &mut [NativeChannelDrafts], magpie_origin: Option<&str>) {
    let mut retained: Vec<(usize, NativeChannelDraft)> = Vec::new();
    for (index, item) in items.iter_mut().enumerate() {
        for mut draft in std::mem::take(&mut item.drafts) {
            if magpie_origin.is_some_and(|origin| {
                super::magpie_local::base_url_matches_magpie(&draft.base_url, origin)
            }) {
                item.notice("magpie_drafts_collapsed");
                continue;
            }
            draft.base_url = normalized_base_url(&draft.base_url);
            if let Some((_, existing)) = retained.iter_mut().find(|(_, existing)| {
                existing.protocol == draft.protocol && existing.base_url == draft.base_url
            }) {
                for model in draft.models {
                    if let Some(known) = existing
                        .models
                        .iter_mut()
                        .find(|known| known.id == model.id)
                    {
                        merge_model_metadata(known, model);
                    } else if existing.models.len() < MAX_MODELS {
                        existing.models.push(model);
                    } else {
                        item.notice("native_channel_models_truncated");
                    }
                }
                if existing.default_model.is_none() {
                    existing.default_model = draft.default_model;
                }
                // A duplicate endpoint may be backed by different accounts.
                // Preserve the retained source's mask, never suggest its key was imported.
                item.notice("native_channel_drafts_collapsed");
            } else {
                retained.push((index, draft));
            }
        }
    }
    for (index, draft) in retained {
        items[index].drafts.push(draft);
    }
}

fn normalized_base_url(value: &str) -> String {
    let value = value.trim().trim_end_matches('/');
    let Some((scheme, rest)) = value.split_once("://") else {
        return value.into();
    };
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    let authority = authority.to_ascii_lowercase();
    let default_port = if scheme == "https" { ":443" } else { ":80" };
    let authority = authority.strip_suffix(default_port).unwrap_or(&authority);
    let path = if path.is_empty() {
        String::new()
    } else {
        format!("/{path}")
    };
    format!("{scheme}://{authority}{path}")
}

pub(super) fn drafts(
    runtime: ConfigRuntime,
    target: &Path,
    secondary: Option<&Path>,
    bytes: Option<&[u8]>,
) -> Result<NativeChannelDrafts, AgentConfigError> {
    let mut out = NativeChannelDrafts {
        runtime,
        target_path: target.into(),
        additional_paths: secondary.into_iter().map(Path::to_owned).collect(),
        drafts: Vec::new(),
        notices: Vec::new(),
    };
    if bytes.is_none() {
        out.notice("native_configuration_absent");
        return Ok(out);
    }
    let doc = NativeDocument::parse(runtime, bytes)?;
    match runtime {
        ConfigRuntime::Claude => {
            let endpoint = field(&doc, &["env", "ANTHROPIC_BASE_URL"])?;
            let selected = field(&doc, &["model"])?.or(field(&doc, &["env", "ANTHROPIC_MODEL"])?);
            let mut models = Vec::new();
            for value in selected.iter().chain(
                [
                    field(&doc, &["env", "ANTHROPIC_DEFAULT_OPUS_MODEL"])?,
                    field(&doc, &["env", "ANTHROPIC_DEFAULT_SONNET_MODEL"])?,
                    field(&doc, &["env", "ANTHROPIC_DEFAULT_HAIKU_MODEL"])?,
                ]
                .iter()
                .flatten(),
            ) {
                out.model(&mut models, value.as_str(), None);
            }
            let helper = field(&doc, &["apiKeyHelper"])?;
            let auth_token = field(&doc, &["env", "ANTHROPIC_AUTH_TOKEN"])?;
            let api_key = field(&doc, &["env", "ANTHROPIC_API_KEY"])?;
            let (auth_observed, key_mask) = if has_native_auth_source(helper.as_ref()) {
                (AuthObserved::Unknown, None)
            } else {
                merge_auth([
                    literal_auth(auth_token.as_ref()),
                    literal_auth(api_key.as_ref()),
                ])
            };
            let suggested_auth = if has_native_auth_source(auth_token.as_ref())
                && !has_native_auth_source(api_key.as_ref())
            {
                Some(ApiAuthentication::Bearer)
            } else {
                Some(ApiAuthentication::XApiKey)
            };
            out.add_with_auth_suggestion(
                "Anthropic",
                Some(ApiProtocol::AnthropicMessages),
                endpoint.as_ref(),
                models,
                selected.as_ref().and_then(Value::as_str),
                auth_observed,
                key_mask,
                suggested_auth,
            );
        }
        ConfigRuntime::Codex => {
            let providers = field(&doc, &["model_providers"])?;
            let profiles = field(&doc, &["profiles"])?;
            let selected_provider = field(&doc, &["model_provider"])?;
            let selected = field(&doc, &["model"])?;
            if let Some(providers) = providers {
                let providers = object(&providers)?;
                let active_id = selected_provider.as_ref().and_then(Value::as_str);
                let ordered = active_id
                    .into_iter()
                    .filter_map(|id| providers.get_key_value(id))
                    .chain(
                        providers
                            .iter()
                            .filter(|(id, _)| Some(id.as_str()) != active_id),
                    );
                for (id, provider) in ordered {
                    let provider = object(provider)?;
                    let protocol = match provider.get("wire_api") {
                        None => Some(ApiProtocol::OpenaiResponses),
                        Some(Value::String(value)) if value == "responses" => {
                            Some(ApiProtocol::OpenaiResponses)
                        }
                        Some(Value::String(value)) if value == "chat" => {
                            Some(ApiProtocol::OpenaiChat)
                        }
                        Some(Value::String(_)) => None,
                        Some(_) => return Err(AgentConfigError::InvalidNativeConfiguration),
                    };
                    let default = (selected_provider.as_ref().and_then(Value::as_str)
                        == Some(id.as_str()))
                    .then(|| selected.as_ref().and_then(Value::as_str))
                    .flatten();
                    let mut models = Vec::new();
                    out.model(&mut models, default, None);
                    if let Some(profiles) = &profiles {
                        for profile in object(profiles)?.values() {
                            let profile = object(profile)?;
                            if profile.get("model_provider").and_then(Value::as_str)
                                == Some(id.as_str())
                            {
                                out.model(
                                    &mut models,
                                    profile.get("model").and_then(Value::as_str),
                                    None,
                                );
                            }
                        }
                    }
                    let (auth_observed, key_mask) = if provider.contains_key("env_key") {
                        (AuthObserved::Unknown, None)
                    } else {
                        literal_auth(provider.get("experimental_bearer_token"))
                    };
                    out.add_with_auth(
                        provider.get("name").and_then(Value::as_str).unwrap_or(id),
                        protocol,
                        provider.get("base_url"),
                        models,
                        default,
                        auth_observed,
                        key_mask,
                    );
                }
            }
        }
        ConfigRuntime::OpenCode => {
            if field(&doc, &["providers"])?.is_some() {
                out.notice("native_channel_schema_not_supported");
                return Ok(out);
            }
            let selected = field(&doc, &["model"])?;
            if let Some(providers) = field(&doc, &["provider"])? {
                for (id, provider) in object(&providers)?.iter() {
                    let provider = object(provider)?;
                    let protocol = match provider.get("npm").and_then(Value::as_str) {
                        Some("@ai-sdk/anthropic") => Some(ApiProtocol::AnthropicMessages),
                        Some("@ai-sdk/openai") => Some(ApiProtocol::OpenaiResponses),
                        Some("@ai-sdk/openai-compatible") => Some(ApiProtocol::OpenaiChat),
                        _ => None,
                    };
                    let default = selected
                        .as_ref()
                        .and_then(Value::as_str)
                        .and_then(|selected| selected.strip_prefix(&format!("{id}/")));
                    let mut models = Vec::new();
                    if let Some(native_models) = provider.get("models") {
                        for (id, model) in object(native_models)?.iter() {
                            let efforts = opencode_variant_efforts(model);
                            let reasoning = model
                                .get("reasoning")
                                .and_then(Value::as_bool)
                                .or_else(|| efforts.as_ref().map(|e| !e.is_empty()));
                            out.model_with_efforts(
                                &mut models,
                                Some(id),
                                model.get("name").and_then(Value::as_str),
                                reasoning,
                                efforts,
                                None,
                            );
                        }
                    }
                    let options = provider.get("options").map(object).transpose()?;
                    let endpoint = options.and_then(|options| options.get("baseURL"));
                    let (auth_observed, key_mask) =
                        literal_auth(options.and_then(|options| options.get("apiKey")));
                    out.add_with_auth(
                        provider.get("name").and_then(Value::as_str).unwrap_or(id),
                        protocol,
                        endpoint,
                        models,
                        default,
                        auth_observed,
                        key_mask,
                    );
                }
            }
        }
        ConfigRuntime::Pi => {
            let selected_provider = field(&doc, &["settings", "defaultProvider"])?;
            let selected = field(&doc, &["settings", "defaultModel"])?;
            if let Some(providers) = field(&doc, &["models", "providers"])? {
                for (id, provider) in object(&providers)?.iter() {
                    let provider = object(provider)?;
                    let default = (selected_provider.as_ref().and_then(Value::as_str)
                        == Some(id.as_str()))
                    .then(|| selected.as_ref().and_then(Value::as_str))
                    .flatten();
                    if let Some(models) = provider.get("models") {
                        let models = array(models)?;
                        if models.is_empty() {
                            let (auth_observed, key_mask) =
                                literal_auth_with_pi(provider.get("apiKey"));
                            out.add_with_auth(
                                id,
                                native_api(provider.get("api")),
                                provider.get("baseUrl"),
                                Vec::new(),
                                default,
                                auth_observed,
                                key_mask,
                            );
                        }
                        for model in models {
                            let mut entries = Vec::new();
                            let reasoning = model.get("reasoning").and_then(Value::as_bool);
                            let efforts = (reasoning == Some(true))
                                .then(|| super::native_models::pi_reasoning_choices(model))
                                .flatten()
                                .map(|choices| {
                                    choices
                                        .into_iter()
                                        .map(|choice| choice.value)
                                        .take(16)
                                        .collect::<Vec<_>>()
                                })
                                .filter(|list| !list.is_empty());
                            out.model_with_efforts(
                                &mut entries,
                                model.get("id").and_then(Value::as_str),
                                model.get("name").and_then(Value::as_str),
                                reasoning,
                                efforts,
                                None,
                            );
                            let protocol =
                                native_api(model.get("api").or_else(|| provider.get("api")));
                            let (auth_observed, key_mask) =
                                literal_auth_with_pi(provider.get("apiKey"));
                            out.add_with_auth(
                                id,
                                protocol,
                                model.get("baseUrl").or_else(|| provider.get("baseUrl")),
                                entries,
                                default.filter(|selected| {
                                    model.get("id").and_then(Value::as_str) == Some(*selected)
                                }),
                                auth_observed,
                                key_mask,
                            );
                        }
                    } else {
                        let (auth_observed, key_mask) =
                            literal_auth_with_pi(provider.get("apiKey"));
                        out.add_with_auth(
                            id,
                            native_api(provider.get("api")),
                            provider.get("baseUrl"),
                            Vec::new(),
                            default,
                            auth_observed,
                            key_mask,
                        );
                    }
                }
            }
        }
        ConfigRuntime::Kimi => {
            let selected = field(&doc, &["default_model"])?;
            let native_models = field(&doc, &["models"])?;
            if let Some(providers) = field(&doc, &["providers"])? {
                for (id, provider) in object(&providers)?.iter() {
                    let provider = object(provider)?;
                    let protocol = match provider.get("type").and_then(Value::as_str) {
                        Some("kimi" | "openai_legacy") => Some(ApiProtocol::OpenaiChat),
                        _ => None,
                    };
                    let mut models = Vec::new();
                    let mut default = None;
                    if let Some(native_models) = &native_models {
                        for (name, model) in object(native_models)?.iter() {
                            if model.get("provider").and_then(Value::as_str) == Some(id.as_str()) {
                                let efforts = string_list_efforts(model.get("support_efforts"));
                                let default_effort = model
                                    .get("default_effort")
                                    .and_then(Value::as_str)
                                    .and_then(clean_effort_token);
                                let has_thinking_cap = model
                                    .get("capabilities")
                                    .and_then(Value::as_array)
                                    .is_some_and(|caps| {
                                        caps.iter().any(|c| c.as_str() == Some("thinking"))
                                    });
                                let reasoning =
                                    (has_thinking_cap || efforts.is_some()).then_some(true);
                                out.model_with_efforts(
                                    &mut models,
                                    model.get("model").and_then(Value::as_str),
                                    None,
                                    reasoning,
                                    efforts,
                                    default_effort,
                                );
                                if selected.as_ref().and_then(Value::as_str) == Some(name.as_str())
                                {
                                    default = model.get("model").and_then(Value::as_str);
                                }
                            }
                        }
                    }
                    let (auth_observed, key_mask) = literal_auth(provider.get("api_key"));
                    out.add_with_auth(
                        id,
                        protocol,
                        provider.get("base_url"),
                        models,
                        default,
                        auth_observed,
                        key_mask,
                    );
                }
            }
        }
        ConfigRuntime::Qwen => {
            let selected = field(&doc, &["model", "name"])?;
            let endpoint = field(&doc, &["model", "baseUrl"])?;
            let env_map = field(&doc, &["env"])?;
            let base_auth = merge_auth([
                literal_auth(field(&doc, &["model", "apiKey"])?.as_ref()),
                literal_auth(field(&doc, &["env", "PRISMLAB_API_KEY"])?.as_ref()),
                literal_auth(field(&doc, &["env", "OPENAI_API_KEY"])?.as_ref()),
                literal_auth(field(&doc, &["env", "MAGPIE_QWEN_API_KEY"])?.as_ref()),
            ]);
            if let Some(providers) = field(&doc, &["providers"])? {
                for (id, provider) in object(&providers)?.iter() {
                    let provider = object(provider)?;
                    let prov_auth =
                        merge_auth([literal_auth(provider.get("apiKey")), base_auth.clone()]);
                    let mut entries = Vec::new();
                    if let Some(models) = provider.get("models").and_then(Value::as_array) {
                        for model in models {
                            let efforts = string_list_efforts(
                                model.pointer("/thinking/supportedEffortLevels"),
                            );
                            let default_effort = model
                                .pointer("/thinking/defaultEffortLevel")
                                .and_then(Value::as_str)
                                .and_then(clean_effort_token);
                            let reasoning = efforts.as_ref().map(|e| !e.is_empty());
                            out.model_with_efforts(
                                &mut entries,
                                model.get("id").and_then(Value::as_str),
                                model.get("name").and_then(Value::as_str),
                                reasoning,
                                efforts,
                                default_effort,
                            );
                        }
                    }
                    let default = selected
                        .as_ref()
                        .and_then(Value::as_str)
                        .and_then(|sel| sel.strip_prefix(&format!("{id}/")));
                    let protocol = match provider.get("api").and_then(Value::as_str) {
                        Some("anthropic" | "anthropic-messages") => {
                            Some(ApiProtocol::AnthropicMessages)
                        }
                        Some("openai-responses" | "responses") => {
                            Some(ApiProtocol::OpenaiResponses)
                        }
                        _ => Some(ApiProtocol::OpenaiChat),
                    };
                    out.add_with_auth(
                        provider.get("name").and_then(Value::as_str).unwrap_or(id),
                        protocol,
                        provider.get("baseUrl").or(endpoint.as_ref()),
                        entries,
                        default,
                        prov_auth.0,
                        prov_auth.1,
                    );
                }
            }
            if let Some(providers) = field(&doc, &["modelProviders"])? {
                for (id, models) in object(&providers)?.iter() {
                    let protocol = (id == "openai").then_some(ApiProtocol::OpenaiChat);
                    for model in array(models)? {
                        let mut entries = Vec::new();
                        let efforts =
                            string_list_efforts(model.pointer("/thinking/supportedEffortLevels"));
                        let default_effort = model
                            .pointer("/thinking/defaultEffortLevel")
                            .and_then(Value::as_str)
                            .and_then(clean_effort_token);
                        let reasoning = efforts.as_ref().map(|e| !e.is_empty());
                        out.model_with_efforts(
                            &mut entries,
                            model.get("id").and_then(Value::as_str),
                            model.get("name").and_then(Value::as_str),
                            reasoning,
                            efforts,
                            default_effort,
                        );
                        let env_ref_auth = model
                            .get("envKey")
                            .and_then(Value::as_str)
                            .filter(|k| !k.is_empty())
                            .map(|env_key| {
                                env_map
                                    .as_ref()
                                    .and_then(|map| map.get(env_key))
                                    .map(|v| literal_auth(Some(v)))
                                    .unwrap_or((AuthObserved::Unknown, None))
                            })
                            .unwrap_or((AuthObserved::Absent, None));
                        let (auth_observed, key_mask) = merge_auth([
                            literal_auth(model.get("apiKey")),
                            env_ref_auth,
                            base_auth.clone(),
                        ]);
                        out.add_with_auth(
                            "Qwen OpenAI",
                            protocol,
                            model.get("baseUrl").or(endpoint.as_ref()),
                            entries,
                            selected
                                .as_ref()
                                .and_then(Value::as_str)
                                .filter(|selected| {
                                    model.get("id").and_then(Value::as_str) == Some(*selected)
                                }),
                            auth_observed,
                            key_mask,
                        );
                    }
                }
            }
            if out.drafts.is_empty() && endpoint.is_some() {
                let mut models = Vec::new();
                out.model(&mut models, selected.as_ref().and_then(Value::as_str), None);
                let auth_type = field(&doc, &["security", "auth", "selectedType"])?;
                out.add_with_auth(
                    "Qwen OpenAI",
                    (auth_type.as_ref().and_then(Value::as_str) == Some("openai"))
                        .then_some(ApiProtocol::OpenaiChat),
                    endpoint.as_ref(),
                    models,
                    selected.as_ref().and_then(Value::as_str),
                    base_auth.0,
                    base_auth.1,
                );
            }
        }
        ConfigRuntime::Codebuddy => {
            let selected = field(&doc, &["settings", "model"])?;
            if let Some(models) = field(&doc, &["models", "models"])? {
                for model in array(&models)? {
                    let mut entries = Vec::new();
                    out.model(
                        &mut entries,
                        model.get("id").and_then(Value::as_str),
                        model.get("name").and_then(Value::as_str),
                    );
                    let protocol = native_api(model.get("api"));
                    // CodeBuddy stores the chat operation URL, whereas a Lab
                    // channel stores the base before /chat/completions.
                    let endpoint = model
                        .get("url")
                        .map(|value| match (protocol, value.as_str()) {
                            (Some(ApiProtocol::OpenaiChat), Some(url)) => Value::String(
                                url.trim_end_matches('/')
                                    .strip_suffix("/chat/completions")
                                    .unwrap_or(url)
                                    .to_owned(),
                            ),
                            _ => value.clone(),
                        });
                    let (auth_observed, key_mask) = literal_auth(model.get("apiKey"));
                    out.add_with_auth(
                        model
                            .get("vendor")
                            .and_then(Value::as_str)
                            .unwrap_or("CodeBuddy"),
                        protocol,
                        endpoint.as_ref(),
                        entries,
                        selected
                            .as_ref()
                            .and_then(Value::as_str)
                            .filter(|selected| {
                                model.get("id").and_then(Value::as_str) == Some(*selected)
                            }),
                        auth_observed,
                        key_mask,
                    );
                }
            }
        }
        ConfigRuntime::Copilot => {
            let selected = field(&doc, &["settings", "model"])?;
            let models = field(&doc, &["models", "models"])?;
            if let Some(providers) =
                field(&doc, &["models", "providers"])?.filter(|value| !value.is_null())
            {
                for provider in array(&providers)? {
                    let Some(id) = provider.get("name").and_then(Value::as_str) else {
                        return Err(AgentConfigError::InvalidNativeConfiguration);
                    };
                    let protocol = match provider.get("type").and_then(Value::as_str) {
                        Some("anthropic") => Some(ApiProtocol::AnthropicMessages),
                        Some("openai") => match provider.get("wireApi").and_then(Value::as_str) {
                            Some("responses") => Some(ApiProtocol::OpenaiResponses),
                            None | Some("completions" | "chat") => Some(ApiProtocol::OpenaiChat),
                            _ => None,
                        },
                        _ => None,
                    };
                    let mut entries = Vec::new();
                    if let Some(models) = models.as_ref().filter(|value| !value.is_null()) {
                        for model in array(models)? {
                            if model.get("provider").and_then(Value::as_str) == Some(id) {
                                let efforts = string_list_efforts(
                                    model.pointer("/capabilities/supports/reasoning_effort"),
                                );
                                let reasoning =
                                    efforts.as_ref().map(|e| !e.is_empty()).or_else(|| {
                                        model
                                            .pointer("/capabilities/supports/reasoning_effort")
                                            .and_then(Value::as_bool)
                                    });
                                out.model_with_efforts(
                                    &mut entries,
                                    model.get("id").and_then(Value::as_str),
                                    model.get("name").and_then(Value::as_str),
                                    reasoning,
                                    efforts,
                                    None,
                                );
                            }
                        }
                    }
                    let default = selected
                        .as_ref()
                        .and_then(Value::as_str)
                        .and_then(|model| model.strip_prefix(&format!("{id}/")));
                    let api_key_val = provider.get("apiKey");
                    let bearer_val = provider.get("bearerToken");
                    let (auth_observed, key_mask) =
                        if protocol == Some(ApiProtocol::AnthropicMessages) {
                            merge_auth([literal_auth(api_key_val), literal_auth(bearer_val)])
                        } else {
                            merge_auth([literal_auth(bearer_val), literal_auth(api_key_val)])
                        };
                    let suggested_auth = if protocol == Some(ApiProtocol::AnthropicMessages)
                        && has_native_auth_source(bearer_val)
                        && !has_native_auth_source(api_key_val)
                    {
                        Some(ApiAuthentication::Bearer)
                    } else {
                        None
                    };
                    out.add_with_auth_suggestion(
                        id,
                        protocol,
                        provider.get("baseUrl"),
                        entries,
                        default,
                        auth_observed,
                        key_mask,
                        suggested_auth,
                    );
                }
            }
        }
        ConfigRuntime::Droid => {
            let selected = field(&doc, &["sessionDefaultSettings", "model"])?;
            if let Some(models) = field(&doc, &["customModels"])? {
                for model in array(&models)? {
                    let provider = model
                        .get("provider")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_lowercase()
                        .replace('_', "-");
                    let protocol = match provider.as_str() {
                        "anthropic" => Some(ApiProtocol::AnthropicMessages),
                        "openai" => Some(ApiProtocol::OpenaiResponses),
                        "generic-chat-completion-api" => Some(ApiProtocol::OpenaiChat),
                        _ => None,
                    };
                    let mut entries = Vec::new();
                    let wire_model = model.get("model").and_then(Value::as_str);
                    let default_effort = model
                        .get("reasoningEffort")
                        .and_then(Value::as_str)
                        .and_then(clean_effort_token);
                    let reasoning = default_effort
                        .as_deref()
                        .map(|e| !matches!(e, "none" | "off"));
                    out.model_with_efforts(
                        &mut entries,
                        wire_model,
                        model.get("displayName").and_then(Value::as_str),
                        reasoning,
                        None,
                        default_effort,
                    );
                    let (auth_observed, key_mask) = literal_auth(model.get("apiKey"));
                    let suggested_auth = if protocol == Some(ApiProtocol::AnthropicMessages)
                        && model.get("authMode").and_then(Value::as_str) == Some("bearer")
                    {
                        Some(ApiAuthentication::Bearer)
                    } else {
                        None
                    };
                    out.add_with_auth_suggestion(
                        "Droid",
                        protocol,
                        model.get("baseUrl"),
                        entries,
                        selected
                            .as_ref()
                            .and_then(Value::as_str)
                            .filter(|selected| {
                                model.get("id").and_then(Value::as_str) == Some(*selected)
                            })
                            .and(wire_model),
                        auth_observed,
                        key_mask,
                        suggested_auth,
                    );
                }
            }
        }
        ConfigRuntime::GrokBuild => {
            let selected = field(&doc, &["models", "default"])?;
            if let Some(models) = field(&doc, &["model"])? {
                for (id, entry) in object(&models)?.iter() {
                    let entry = object(entry)?;
                    if entry.get("base_url").is_none() {
                        continue;
                    }
                    let protocol = match entry.get("api_backend").and_then(Value::as_str) {
                        Some("messages") => Some(ApiProtocol::AnthropicMessages),
                        Some("responses") => Some(ApiProtocol::OpenaiResponses),
                        Some("chat_completions") | None => Some(ApiProtocol::OpenaiChat),
                        _ => None,
                    };
                    let wire_model = entry.get("model").and_then(Value::as_str).unwrap_or(id);
                    let mut entries = Vec::new();
                    let efforts = string_list_efforts(entry.get("reasoning_efforts"));
                    let default_effort = entry
                        .get("default_reasoning_effort")
                        .and_then(Value::as_str)
                        .and_then(clean_effort_token);
                    let reasoning = entry
                        .get("supports_reasoning_effort")
                        .and_then(Value::as_bool)
                        .or_else(|| efforts.as_ref().map(|e| !e.is_empty()));
                    out.model_with_efforts(
                        &mut entries,
                        Some(wire_model),
                        entry.get("name").and_then(Value::as_str),
                        reasoning,
                        efforts,
                        default_effort,
                    );
                    let (auth_observed, key_mask) = if entry.contains_key("env_key") {
                        (AuthObserved::Unknown, None)
                    } else {
                        literal_auth(entry.get("api_key"))
                    };
                    let default = (selected.as_ref().and_then(Value::as_str) == Some(id.as_str()))
                        .then_some(wire_model);
                    out.add_with_auth(
                        "Grok Build",
                        protocol,
                        entry.get("base_url"),
                        entries,
                        default,
                        auth_observed,
                        key_mask,
                    );
                }
            }
        }
        ConfigRuntime::Dsh => {
            let selected_provider = field(&doc, &["settings", "acpProvider"])?
                .or(field(&doc, &["settings", "defaultProvider"])?);
            let selected = field(&doc, &["settings", "acpModel"])?
                .or(field(&doc, &["settings", "defaultModel"])?);
            let refs = field(&doc, &["models", "refs"])?;
            if let Some(providers) = field(&doc, &["settings", "providers"])? {
                for (id, provider) in object(&providers)?.iter() {
                    let provider = object(provider)?;
                    let protocol = native_api(provider.get("api"));
                    let default = (selected_provider.as_ref().and_then(Value::as_str)
                        == Some(id.as_str()))
                    .then(|| selected.as_ref().and_then(Value::as_str))
                    .flatten();
                    let mut entries = Vec::new();
                    if let Some(models) = provider.get("models").and_then(Value::as_array) {
                        for model in models {
                            let efforts = dsh_efforts(model.get("reasoningEfforts"));
                            let reasoning = efforts.as_ref().map(|e| !e.is_empty());
                            out.model_with_efforts(
                                &mut entries,
                                model.get("id").and_then(Value::as_str),
                                model.get("name").and_then(Value::as_str),
                                reasoning,
                                efforts,
                                None,
                            );
                        }
                    }
                    let (auth_observed, key_mask) =
                        match provider.get("apiKeyEnv").and_then(Value::as_str) {
                            Some(env_name) => match refs.as_ref().and_then(|map| map.get(env_name))
                            {
                                Some(val) => literal_auth(Some(val)),
                                None => (AuthObserved::Unknown, None),
                            },
                            None => (AuthObserved::Absent, None),
                        };
                    out.add_with_auth(
                        provider
                            .get("displayName")
                            .and_then(Value::as_str)
                            .unwrap_or(id),
                        protocol,
                        provider.get("baseURL"),
                        entries,
                        default,
                        auth_observed,
                        key_mask,
                    );
                }
            }
        }
    }
    if out.drafts.is_empty() && out.notices.is_empty() {
        out.notice("native_channel_connection_absent");
    }
    Ok(out)
}

fn field(doc: &NativeDocument, path: &[&str]) -> Result<Option<Value>, AgentConfigError> {
    Ok(doc
        .field(&path.iter().map(|part| (*part).into()).collect::<Vec<_>>())?
        .map(|field| field.value))
}

fn object(value: &Value) -> Result<&serde_json::Map<String, Value>, AgentConfigError> {
    value
        .as_object()
        .ok_or(AgentConfigError::InvalidNativeConfiguration)
}

fn array(value: &Value) -> Result<&[Value], AgentConfigError> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or(AgentConfigError::InvalidNativeConfiguration)
}

fn native_api(value: Option<&Value>) -> Option<ApiProtocol> {
    match value.and_then(Value::as_str) {
        Some("anthropic-messages") => Some(ApiProtocol::AnthropicMessages),
        Some("openai-responses") => Some(ApiProtocol::OpenaiResponses),
        Some("openai-completions") => Some(ApiProtocol::OpenaiChat),
        _ => None,
    }
}

fn public_text(value: &str, limit: usize) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.len() <= limit
        && !value.chars().any(char::is_control)
        && !value.contains(['{', '}', '@'])
        && !["sk-", "ghp_", "github_pat_", "xoxb-"]
            .iter()
            .any(|prefix| value.contains(prefix))
}

fn literal_auth(value: Option<&Value>) -> (AuthObserved, Option<String>) {
    match value {
        None | Some(Value::Null) => (AuthObserved::Absent, None),
        Some(Value::String(value)) if value.is_empty() => (AuthObserved::Absent, None),
        Some(Value::String(value)) if auth_reference(value) => (AuthObserved::Unknown, None),
        Some(Value::String(value)) => (AuthObserved::Present, Some(mask_key(value))),
        Some(_) => (AuthObserved::Unknown, None),
    }
}

fn has_native_auth_source(value: Option<&Value>) -> bool {
    value.is_some_and(|value| match value {
        Value::Null => false,
        Value::String(value) => !value.is_empty(),
        _ => true,
    })
}

fn literal_auth_with_pi(value: Option<&Value>) -> (AuthObserved, Option<String>) {
    if value.and_then(Value::as_str).is_some_and(pi_auth_reference) {
        (AuthObserved::Unknown, None)
    } else {
        literal_auth(value)
    }
}

fn merge_auth(
    values: impl IntoIterator<Item = (AuthObserved, Option<String>)>,
) -> (AuthObserved, Option<String>) {
    let mut unknown = false;
    for (observed, key_mask) in values {
        match observed {
            AuthObserved::Present => return (AuthObserved::Present, key_mask),
            AuthObserved::Unknown => unknown = true,
            AuthObserved::Absent => {}
        }
    }
    if unknown {
        (AuthObserved::Unknown, None)
    } else {
        (AuthObserved::Absent, None)
    }
}

fn auth_reference(value: &str) -> bool {
    let value = value.trim();
    value.starts_with('!')
        || value.starts_with('$')
        || value.contains("${")
        || value.starts_with("{env:")
}

fn pi_auth_reference(value: &str) -> bool {
    let value = value.trim();
    if auth_reference(value) || value.contains('$') {
        return true;
    }
    !value.is_empty()
        && value.bytes().any(|byte| byte.is_ascii_alphabetic())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
}

fn clean_effort_token(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || trimmed.chars().any(char::is_control)
        || !public_text(trimmed, 64)
    {
        return None;
    }
    Some(trimmed.to_owned())
}

fn string_list_efforts(value: Option<&Value>) -> Option<Vec<String>> {
    let arr = value?.as_array()?;
    let mut out = Vec::new();
    for item in arr.iter().take(32) {
        if out.len() >= 16 {
            break;
        }
        if let Some(tok) = item.as_str().and_then(clean_effort_token)
            && !out.iter().any(|existing| existing == &tok)
        {
            out.push(tok);
        }
    }
    (!out.is_empty()).then_some(out)
}

fn opencode_variant_efforts(model: &Value) -> Option<Vec<String>> {
    let variants = model.get("variants")?;
    let mut out = Vec::new();
    if let Some(obj) = variants.as_object() {
        for (key, settings) in obj.iter().take(32) {
            if settings.get("disabled") == Some(&Value::Bool(true)) {
                continue;
            }
            if out.len() >= 16 {
                break;
            }
            if let Some(tok) = clean_effort_token(key)
                && !out.iter().any(|existing| existing == &tok)
            {
                out.push(tok);
            }
        }
    } else if let Some(arr) = variants.as_array() {
        for item in arr.iter().take(32) {
            if item.get("disabled") == Some(&Value::Bool(true)) {
                continue;
            }
            if out.len() >= 16 {
                break;
            }
            if let Some(tok) = item
                .get("id")
                .and_then(Value::as_str)
                .and_then(clean_effort_token)
                && !out.iter().any(|existing| existing == &tok)
            {
                out.push(tok);
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

fn dsh_efforts(value: Option<&Value>) -> Option<Vec<String>> {
    const ORDER: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max"];
    let value = value?;
    let mut out = Vec::new();
    if let Some(obj) = value.as_object() {
        for (key, val) in obj.iter().take(32) {
            if val.is_null() || val == &Value::Bool(false) {
                continue;
            }
            if out.len() >= 16 {
                break;
            }
            if let Some(tok) = clean_effort_token(key)
                && !out.iter().any(|existing| existing == &tok)
            {
                out.push(tok);
            }
        }
    } else if let Some(arr) = value.as_array() {
        for item in arr.iter().take(32) {
            if out.len() >= 16 {
                break;
            }
            if let Some(tok) = item.as_str().and_then(clean_effort_token)
                && !out.iter().any(|existing| existing == &tok)
            {
                out.push(tok);
            }
        }
    }
    out.sort_by_key(|level| {
        ORDER
            .iter()
            .position(|known| *known == level.as_str())
            .unwrap_or(ORDER.len())
    });
    (!out.is_empty()).then_some(out)
}

fn merge_model_metadata(known: &mut ChannelModel, incoming: ChannelModel) {
    if known.label.is_none() {
        known.label = incoming.label;
    }
    if known.reasoning.is_none() {
        known.reasoning = incoming.reasoning;
    }
    if known.reasoning_efforts.is_none() {
        known.reasoning_efforts = incoming.reasoning_efforts;
    }
    if known.default_effort.is_none() {
        known.default_effort = incoming.default_effort;
    }
    if known.service_tiers.is_none() {
        known.service_tiers = incoming.service_tiers;
    }
    if known.fast_mode.is_none() {
        known.fast_mode = incoming.fast_mode;
    }
    if known.context_window.is_none() {
        known.context_window = incoming.context_window;
    }
    if known.max_output_tokens.is_none() {
        known.max_output_tokens = incoming.max_output_tokens;
    }
}

impl NativeChannelDrafts {
    fn notice(&mut self, code: &'static str) {
        if !self.notices.iter().any(|notice| notice == code) {
            self.notices.push(code.into());
        }
    }

    fn model(&mut self, models: &mut Vec<ChannelModel>, id: Option<&str>, label: Option<&str>) {
        self.model_with_efforts(models, id, label, None, None, None);
    }

    fn model_with_efforts(
        &mut self,
        models: &mut Vec<ChannelModel>,
        id: Option<&str>,
        label: Option<&str>,
        reasoning: Option<bool>,
        reasoning_efforts: Option<Vec<String>>,
        default_effort: Option<String>,
    ) {
        let Some(id) = id else {
            return;
        };
        if !public_text(id, 256) {
            self.notice("native_channel_model_not_public");
            return;
        }
        let candidate = ChannelModel {
            id: id.into(),
            label: label
                .filter(|label| public_text(label, 256))
                .map(str::to_owned),
            origin: ModelOrigin::Manual,
            observed_at: None,
            reasoning,
            reasoning_efforts,
            default_effort,
            ..Default::default()
        };
        if let Some(known) = models.iter_mut().find(|model| model.id == id) {
            merge_model_metadata(known, candidate);
            return;
        }
        if models.len() >= MAX_MODELS {
            self.notice("native_channel_models_truncated");
            return;
        }
        models.push(candidate);
    }

    #[allow(clippy::too_many_arguments)]
    fn add_with_auth(
        &mut self,
        provider: &str,
        protocol: Option<ApiProtocol>,
        endpoint: Option<&Value>,
        models: Vec<ChannelModel>,
        default: Option<&str>,
        auth_observed: AuthObserved,
        key_mask: Option<String>,
    ) {
        self.add_with_auth_suggestion(
            provider,
            protocol,
            endpoint,
            models,
            default,
            auth_observed,
            key_mask,
            None,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn add_with_auth_suggestion(
        &mut self,
        provider: &str,
        protocol: Option<ApiProtocol>,
        endpoint: Option<&Value>,
        mut models: Vec<ChannelModel>,
        default: Option<&str>,
        auth_observed: AuthObserved,
        key_mask: Option<String>,
        suggested_auth_override: Option<ApiAuthentication>,
    ) {
        let Some(protocol) = protocol else {
            self.notice("native_channel_protocol_unknown");
            return;
        };
        let Some(endpoint) = endpoint else {
            self.notice("native_channel_connection_absent");
            return;
        };
        let Some(endpoint) = endpoint.as_str().filter(|endpoint| {
            public_text(endpoint, 2048) && validation::endpoint_host(endpoint, true).is_ok()
        }) else {
            self.notice("native_channel_endpoint_not_public");
            return;
        };
        let provider = if public_text(provider, 160) {
            provider
        } else {
            self.runtime.id()
        };
        let default = default.filter(|id| public_text(id, 256)).map(str::to_owned);
        self.model(&mut models, default.as_deref(), None);
        let mut truncated = false;
        if let Some(existing) = self.drafts.iter_mut().find(|draft| {
            draft.provider_label == provider
                && draft.protocol == protocol
                && draft.base_url == endpoint
        }) {
            if auth_observed == AuthObserved::Present
                || existing.auth_observed == AuthObserved::Absent
                    && auth_observed == AuthObserved::Unknown
            {
                existing.auth_observed = auth_observed;
                existing.key_mask = key_mask;
            }
            for model in models {
                if let Some(known) = existing
                    .models
                    .iter_mut()
                    .find(|known| known.id == model.id)
                {
                    merge_model_metadata(known, model);
                    continue;
                }
                if existing.models.len() < MAX_MODELS {
                    existing.models.push(model);
                } else {
                    truncated = true;
                }
            }
            if existing.default_model.is_none() {
                existing.default_model = default;
            }
            if truncated {
                self.notice("native_channel_models_truncated");
            }
            return;
        }
        if self.drafts.len() >= MAX_DRAFTS {
            self.notice("native_channel_drafts_truncated");
            return;
        }
        let suggested_auth =
            suggested_auth_override.unwrap_or(if protocol == ApiProtocol::AnthropicMessages {
                ApiAuthentication::XApiKey
            } else {
                ApiAuthentication::Bearer
            });
        self.drafts.push(NativeChannelDraft {
            source_id: format!("native-{}-{}", self.runtime.id(), self.drafts.len() + 1),
            name: provider.into(),
            provider_label: provider.into(),
            protocol,
            base_url: endpoint.into(),
            suggested_auth,
            auth_observed,
            key_mask,
            models,
            default_model: default,
        });
    }
}
