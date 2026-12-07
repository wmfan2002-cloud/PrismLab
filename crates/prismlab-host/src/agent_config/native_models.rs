//! Native model choices from local configuration and the Agent's own cache.
//! No process, authentication file, network request or native write is involved.

use super::{AgentConfigError, AgentEntry, DiscoveryEnvironment, io, resolve_catalog_path};
use jsonc_parser::{ParseOptions, cst::CstRootNode};
use serde::Serialize;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    path::{Path, PathBuf},
};

mod omp_yaml;

const MAX_NATIVE_MODEL_CHOICES: usize = 1000;
const CODEX_MODEL_CATALOG_MAX_BYTES: u64 = 16 * 1024 * 1024;
const ANTIGRAVITY_MAGPIE_SETTINGS_MAX_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NativeServiceTier {
    pub value: String,
    pub label: String,
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct NativeModelControls {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub service_tiers: Vec<NativeServiceTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_mode_supported: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_fast_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ultracode_supported: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_ultracode: Option<bool>,
}

/// Codex config accepts `fast`; app-server/catalog requests use `priority`.
pub fn codex_service_tier(value: &str) -> Option<&str> {
    match value {
        "fast" => Some("priority"),
        "default" | "priority" | "ultrafast" | "flex" => Some(value),
        _ => None,
    }
}

/// Optional facts supplied by the Agent's local menu/configuration. Missing
/// values stay unknown; these hints do not enable a native selector or tools.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NativeModelMetadata {
    pub source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<bool>,
}

#[derive(Clone, Serialize)]
pub struct NativeModelChoice {
    pub id: String,
    pub label: String,
    pub source: &'static str,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wire_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<crate::NativeReasoningOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<NativeModelMetadata>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controls: Option<NativeModelControls>,
}

impl fmt::Debug for NativeModelChoice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeModelChoice")
            .field("source", &self.source)
            .field("metadata", &self.metadata)
            .finish_non_exhaustive()
    }
}

#[derive(Serialize)]
pub struct NativeModelChoices {
    pub items: Vec<NativeModelChoice>,
    pub default_model: Option<String>,
    /// The thinking level the Agent's own configuration gives a session that
    /// names none; `None` where the configuration does not say.
    pub default_thinking: Option<String>,
    pub notices: Vec<&'static str>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controls: Option<NativeModelControls>,
}

impl fmt::Debug for NativeModelChoices {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeModelChoices")
            .field("items", &self.items.len())
            .field("notices", &self.notices)
            .finish_non_exhaustive()
    }
}

struct Inventory {
    items: BTreeMap<String, NativeModelChoice>,
    default: Option<String>,
    thinking: Option<String>,
    controls: Option<NativeModelControls>,
    failed: bool,
}

fn model_metadata(
    model: &Value,
    runtime: &str,
    source: &'static str,
) -> Option<NativeModelMetadata> {
    let count = |value: &Value| {
        value
            .as_u64()
            .filter(|value| (1..=9_007_199_254_740_991).contains(value))
    };
    let (context, output, inputs) = match runtime {
        "codex" => (
            &model["context_window"],
            &model["max_output_tokens"],
            &model["input_modalities"],
        ),
        "pi" => (
            &model["contextWindow"],
            &model["maxTokens"],
            &model["input"],
        ),
        "opencode" => (
            &model["limit"]["context"],
            &model["limit"]["output"],
            &model["modalities"]["input"],
        ),
        "kimi" => (
            &model["max_context_size"],
            &model["max_output_tokens"],
            &model["capabilities"],
        ),
        _ => return None,
    };
    let mut modalities = Vec::new();
    for input in inputs
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .take(16)
    {
        if matches!(input, "text" | "image" | "audio" | "video" | "pdf")
            && !modalities.iter().any(|value| value == input)
        {
            modalities.push(input.to_owned());
        }
    }
    let metadata = NativeModelMetadata {
        source,
        context_tokens: count(context),
        output_tokens: count(output),
        inputs: modalities,
        tool_call: model["tool_call"].as_bool(),
        reasoning: model["reasoning"].as_bool().or_else(|| {
            (runtime == "codex"
                && codex_reasoning_options(model, "").is_some_and(|options| options.selectable))
            .then_some(true)
        }),
    };
    (metadata.context_tokens.is_some()
        || metadata.output_tokens.is_some()
        || !metadata.inputs.is_empty()
        || metadata.tool_call.is_some()
        || metadata.reasoning.is_some())
    .then_some(metadata)
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|value| {
            !value.trim().is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
        })
        .map(str::to_owned)
}

impl Inventory {
    fn add(
        &mut self,
        id: Option<String>,
        label: Option<String>,
        source: &'static str,
        detail: &str,
    ) {
        if let Some(id) =
            id.filter(|id| !id.is_empty() && id.len() <= 512 && !id.chars().any(char::is_control))
            && self.items.len() < MAX_NATIVE_MODEL_CHOICES
        {
            let wire_model = self.items.get(&id).and_then(|item| item.wire_model.clone());
            let thinking = self.items.get(&id).and_then(|item| item.thinking.clone());
            let metadata = self.items.get(&id).and_then(|item| item.metadata.clone());
            let controls = self.items.get(&id).and_then(|item| item.controls.clone());
            self.items.insert(
                id.clone(),
                NativeModelChoice {
                    label: label
                        .or_else(|| self.items.get(&id).map(|item| item.label.clone()))
                        .unwrap_or_else(|| id.clone()),
                    id,
                    source,
                    detail: detail.into(),
                    wire_model,
                    thinking,
                    metadata,
                    controls,
                },
            );
        }
    }
    fn read(&mut self, path: &Path) -> Option<Value> {
        self.read_format(path, false)
    }
    fn read_with_limit(&mut self, path: &Path, max_bytes: u64) -> Option<Value> {
        self.read_bytes(path, false, io::read_with_limit(path, max_bytes))
    }
    fn read_format(&mut self, path: &Path, strict: bool) -> Option<Value> {
        self.read_bytes(path, strict, io::read(path))
    }
    fn read_bytes(
        &mut self,
        path: &Path,
        strict: bool,
        bytes: Result<Option<Vec<u8>>, AgentConfigError>,
    ) -> Option<Value> {
        let bytes = match bytes {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return None,
            Err(_) => {
                self.failed = true;
                return None;
            }
        };
        let parsed = std::str::from_utf8(&bytes).ok().and_then(|body| {
            if strict {
                serde_json::from_str(body).ok()
            } else if path.extension().is_some_and(|ext| ext == "toml") {
                toml::from_str::<toml::Value>(body)
                    .ok()
                    .and_then(|value| serde_json::to_value(value).ok())
            } else if path
                .extension()
                .is_some_and(|ext| ext == "yml" || ext == "yaml")
            {
                omp_yaml::parse(body)
            } else {
                CstRootNode::parse(
                    body.trim_start_matches('\u{feff}'),
                    &ParseOptions::default(),
                )
                .ok()
                .and_then(|root| root.to_serde_value())
            }
        });
        if parsed.is_none() {
            self.failed = true;
        }
        parsed
    }
    fn selected(&mut self, value: Option<&Value>) {
        if let Some(model) = text(value) {
            if !self.items.contains_key(&model) {
                self.add(Some(model.clone()), None, "native_config", "当前原生配置");
            }
            self.default = Some(model);
        }
    }
    /// A level outside the runtime's own vocabulary is left unreported.
    fn configured_thinking(&mut self, runtime: &str, value: Option<&Value>) {
        self.thinking = text(value).and_then(|level| {
            if runtime == "codex" {
                prismlab_runtime::reasoning::canonical_codex_effort(&level)
            } else {
                prismlab_runtime::reasoning::valid_reasoning_effort(runtime, Some(&level))
                    .then_some(level)
            }
        });
    }
}

fn antigravity_custom_models(out: &mut Inventory, doc: &Value) {
    let Some(custom_models) = doc.pointer("/customModelsConfig/customModels") else {
        return;
    };
    let entries = match custom_models {
        Value::Object(models) => models
            .iter()
            .take(MAX_NATIVE_MODEL_CHOICES)
            .map(|(id, model)| (id.clone(), model.clone()))
            .collect::<Vec<_>>(),
        Value::Array(models) => models
            .iter()
            .take(MAX_NATIVE_MODEL_CHOICES)
            .filter_map(|model| {
                let id = text(model.get("modelName"))
                    .or_else(|| text(model.get("id")))
                    .or_else(|| text(model.get("name")))?;
                Some((id, model.clone()))
            })
            .collect::<Vec<_>>(),
        _ => return,
    };
    if entries.is_empty() {
        return;
    }

    let ids = entries
        .iter()
        .map(|(id, _)| id.as_str())
        .collect::<BTreeSet<_>>();
    let mut variants = BTreeMap::<String, BTreeSet<String>>::new();
    let mut folded = BTreeSet::<String>::new();
    for (id, _) in &entries {
        if let Some((base, level)) = antigravity_thinking_variant(id)
            && ids.contains(base.as_str())
        {
            variants
                .entry(base.clone())
                .or_default()
                .insert(level.into());
            folded.insert(id.clone());
        }
    }

    for (id, model) in &entries {
        if folded.contains(id) {
            continue;
        }
        let model_name = text(model.get("modelName"));
        let label = text(model.get("name")).or_else(|| model_name.clone());
        out.add(
            Some(id.clone()),
            label,
            "native_config",
            "Antigravity 本机配置",
        );
        if let Some(item) = out.items.get_mut(id)
            && model_name.as_deref().is_some_and(|name| name != id)
        {
            item.wire_model = model_name;
        }
        if let Some(level) = text(model.get("thinkingLevel"))
            && let Some(item) = out.items.get_mut(id)
        {
            item.thinking = Some(crate::NativeReasoningOptions {
                model: Some(id.clone()),
                current: Some(level),
                selectable: false,
                options: Vec::new(),
            });
        }
    }

    for (id, mut available) in variants {
        let Some(item) = out.items.get_mut(&id) else {
            continue;
        };
        let current = item
            .thinking
            .as_ref()
            .and_then(|thinking| thinking.current.clone());
        if let Some(level) = current.as_deref().and_then(antigravity_thinking_level) {
            available.insert(level.into());
        }
        let options = ["low", "medium", "high", "xhigh", "max"]
            .into_iter()
            .filter(|level| available.contains(*level))
            .map(|level| crate::NativeReasoningChoice {
                value: level.into(),
                label: level.into(),
            })
            .collect::<Vec<_>>();
        item.thinking = Some(crate::NativeReasoningOptions {
            model: Some(id.clone()),
            current: current.filter(|level| available.contains(level)),
            selectable: !options.is_empty(),
            options,
        });
    }
}

pub(super) fn antigravity_custom_model_count(doc: &Value) -> usize {
    let mut out = Inventory {
        items: BTreeMap::new(),
        default: None,
        thinking: None,
        controls: None,
        failed: false,
    };
    out.selected(doc.get("model"));
    antigravity_custom_models(&mut out, doc);
    out.items.len()
}

fn antigravity_thinking_variant(id: &str) -> Option<(String, &'static str)> {
    let (base, level) = id.rsplit_once(':')?;
    if base.is_empty() {
        return None;
    }
    let level = antigravity_thinking_level(level)?;
    Some((base.to_owned(), level))
}

fn antigravity_thinking_level(level: &str) -> Option<&'static str> {
    match level {
        "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "xhigh" => Some("xhigh"),
        "max" => Some("max"),
        _ => None,
    }
}

/// Paths are supplied by the trusted launcher; the HTTP request names only a runtime.
pub fn native_model_choices(
    entry: &AgentEntry,
    environment: &DiscoveryEnvironment,
    workspace: Option<&Path>,
    model_environment: &BTreeMap<String, String>,
) -> NativeModelChoices {
    let mut out = Inventory {
        items: BTreeMap::new(),
        default: None,
        thinking: None,
        controls: None,
        failed: false,
    };
    let roots = entry
        .config_paths
        .iter()
        .filter_map(|rule| resolve_catalog_path(rule, environment))
        .collect::<Vec<_>>();
    let root = match entry.id.as_str() {
        "kimi" => {
            let mut candidates = Vec::new();
            if let Some(path) = environment
                .variables
                .get("KIMI_CODE_HOME")
                .filter(|path| path.is_absolute())
            {
                candidates.push(path.clone());
            }
            if let Some(first) = roots.first()
                && !candidates.contains(first)
            {
                candidates.push(first.clone());
            }
            if let Some(path) = environment
                .variables
                .get("KIMI_SHARE_DIR")
                .filter(|path| path.is_absolute())
                && !candidates.contains(path)
            {
                candidates.push(path.clone());
            }
            for candidate in roots.iter().skip(1) {
                if !candidates.contains(candidate) {
                    candidates.push(candidate.clone());
                }
            }
            candidates
                .iter()
                .find(|root| root.join("config.toml").is_file())
                .or_else(|| candidates.iter().find(|root| root.is_dir()))
                .or_else(|| candidates.first())
                .cloned()
        }
        "qwen" => environment
            .variables
            .get("QWEN_HOME")
            .cloned()
            .or_else(|| roots.first().cloned()),
        "copilot" | "codebuddy" => None,
        _ => roots.first().cloned(),
    };
    match entry.id.as_str() {
        "claude" => {
            // Version belongs to the first discovered executable, not another
            // npm installation that happens to coexist with a native binary.
            // Discovery already reads the PE version when package metadata
            // is absent; a missing version must not read the same image again.
            let installed_version = super::discover_agent(entry, environment)
                .executables
                .first()
                .and_then(|executable| executable.package_version.clone());
            let mut docs = Vec::new();
            if let Some(root) = &root
                && let Some(doc) = out.read(&root.join("settings.json"))
            {
                docs.push(doc);
            }
            if let Some(workspace) = workspace {
                for file in [".claude/settings.json", ".claude/settings.local.json"] {
                    if let Some(doc) = out.read(&workspace.join(file)) {
                        docs.push(doc);
                    }
                }
            }
            let mut env = model_environment.clone();
            let mut allowed: Option<Vec<String>> = None;
            let mut replace = false;
            for doc in &docs {
                if let Some(values) = doc.get("env").and_then(Value::as_object) {
                    for name in [
                        "ANTHROPIC_MODEL",
                        "ANTHROPIC_DEFAULT_SONNET_MODEL",
                        "ANTHROPIC_DEFAULT_OPUS_MODEL",
                        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
                        "ANTHROPIC_CUSTOM_MODEL_OPTION",
                        "ANTHROPIC_CUSTOM_MODEL_OPTION_NAME",
                        "CLAUDE_CODE_MODEL_CAPABILITIES",
                        "CLAUDE_CODE_EFFORT_LEVEL",
                    ] {
                        let value = if name == "CLAUDE_CODE_MODEL_CAPABILITIES" {
                            values
                                .get(name)
                                .and_then(Value::as_str)
                                .filter(|value| {
                                    value.len() <= 8000 && !value.chars().any(char::is_control)
                                })
                                .map(str::to_owned)
                        } else {
                            text(values.get(name))
                        };
                        if let Some(value) = value {
                            env.insert(name.into(), value);
                        }
                    }
                }
                let configured_model = doc.get("model").and_then(|value| text(Some(value)));
                let selected_model = env.get("ANTHROPIC_MODEL").cloned().or_else(|| {
                    configured_model.clone().map(|model| match model.as_str() {
                        "sonnet" => env
                            .get("ANTHROPIC_DEFAULT_SONNET_MODEL")
                            .cloned()
                            .unwrap_or(model),
                        "opus" => env
                            .get("ANTHROPIC_DEFAULT_OPUS_MODEL")
                            .cloned()
                            .unwrap_or(model),
                        "haiku" => env
                            .get("ANTHROPIC_DEFAULT_HAIKU_MODEL")
                            .cloned()
                            .unwrap_or(model),
                        _ => model,
                    })
                });
                out.selected(
                    selected_model
                        .as_ref()
                        .map(|model| Value::String(model.clone()))
                        .as_ref(),
                );
                let effort = configured_model
                    .as_ref()
                    .and_then(|model| {
                        doc.get("modelSettings")
                            .and_then(|settings| settings.get(model))
                    })
                    .or_else(|| {
                        selected_model.as_ref().and_then(|model| {
                            doc.get("modelSettings")
                                .and_then(|settings| settings.get(model))
                        })
                    })
                    .and_then(|settings| settings.get("effortLevel"))
                    .or_else(|| doc.get("effortLevel"));
                out.configured_thinking("claude", effort);
                if let Some(values) = doc.get("availableModels").and_then(Value::as_array) {
                    allowed = Some(
                        values
                            .iter()
                            .filter_map(|value| text(Some(value)))
                            .collect(),
                    );
                }
                if let Some(picker) = doc.get("modelPicker") {
                    if let Some(value) =
                        picker.get("replaceBuiltInOptions").and_then(Value::as_bool)
                    {
                        replace = value;
                    }
                    if let Some(options) = picker.get("options").and_then(Value::as_array) {
                        for option in options {
                            out.add(
                                text(option.get("model")),
                                text(option.get("label")),
                                "native_config",
                                "Claude 模型菜单",
                            );
                        }
                    }
                }
            }
            let catalog_models = root
                .as_deref()
                .map(read_claude_model_catalog)
                .unwrap_or_default();
            if !replace {
                // Stable native CLI aliases; the installed Claude resolves their actual model versions.
                for (id, label, variable) in [
                    ("sonnet", "Sonnet", "ANTHROPIC_DEFAULT_SONNET_MODEL"),
                    ("opus", "Opus", "ANTHROPIC_DEFAULT_OPUS_MODEL"),
                    ("haiku", "Haiku", "ANTHROPIC_DEFAULT_HAIKU_MODEL"),
                ] {
                    out.add(
                        Some(id.into()),
                        Some(label.into()),
                        "native_alias",
                        "Claude 原生模型",
                    );
                    if let Some(mapped) = env.get(variable) {
                        out.add(
                            Some(mapped.clone()),
                            None,
                            "native_config",
                            "Claude 原生配置",
                        );
                    }
                }
                for entry in catalog_models.values() {
                    if !out.items.contains_key(&entry.id) {
                        out.add(
                            Some(entry.id.clone()),
                            entry.name.clone(),
                            "native_cache",
                            "Claude 模型目录",
                        );
                    }
                    if let Some(item) = out.items.get_mut(&entry.id)
                        && item.metadata.is_none()
                    {
                        item.metadata = entry.metadata();
                    }
                }
            }
            out.add(
                env.get("ANTHROPIC_CUSTOM_MODEL_OPTION").cloned(),
                env.get("ANTHROPIC_CUSTOM_MODEL_OPTION_NAME").cloned(),
                "native_config",
                "Claude 自定义模型",
            );
            if let Some(model) = env.get("ANTHROPIC_MODEL") {
                out.selected(Some(&Value::String(model.clone())));
            }
            if let Some(allowed) = allowed {
                for id in &allowed {
                    if !out.items.contains_key(id) {
                        out.add(Some(id.clone()), None, "native_config", "Claude 可选模型");
                    }
                }
                out.items.retain(|id, _| allowed.contains(id));
            }
            let modern = claude_is_modern(installed_version.as_deref());
            let top_flag = |key: &str| {
                docs.iter()
                    .rev()
                    .find_map(|doc| doc.get(key).and_then(Value::as_bool))
                    .unwrap_or(false)
            };
            for (id, item) in &mut out.items {
                let resolved = match id.as_str() {
                    "opus" => env.get("ANTHROPIC_DEFAULT_OPUS_MODEL"),
                    "sonnet" => env.get("ANTHROPIC_DEFAULT_SONNET_MODEL"),
                    "haiku" => env.get("ANTHROPIC_DEFAULT_HAIKU_MODEL"),
                    _ => Some(id),
                };
                item.thinking = resolved.and_then(|model| {
                    claude_reasoning_options(
                        model,
                        id,
                        &env,
                        installed_version.as_deref(),
                        &catalog_models,
                    )
                });
                let configured = docs.iter().rev().find_map(|doc| {
                    resolved
                        .and_then(|model| doc.get("modelSettings")?.get(model)?.get("effortLevel"))
                });
                if let Some(options) = &mut item.thinking {
                    let current = env
                        .get("CLAUDE_CODE_EFFORT_LEVEL")
                        .cloned()
                        .or_else(|| text(configured))
                        .or_else(|| {
                            (out.default.as_ref() == Some(id))
                                .then(|| out.thinking.clone())
                                .flatten()
                        })
                        .or_else(|| options.current.clone());
                    options.current = current.filter(|level| {
                        options.options.iter().any(|choice| choice.value == *level)
                    });
                }
                // Native 2.1.329 exposes these as separate boolean flag settings.
                let flag = |key: &str| {
                    docs.iter()
                        .rev()
                        .find_map(|doc| {
                            doc.get("modelSettings")
                                .and_then(|settings| {
                                    settings
                                        .get(id)
                                        .or_else(|| resolved.and_then(|model| settings.get(model)))
                                })
                                .and_then(|settings| settings.get(key))
                                .and_then(Value::as_bool)
                                .or_else(|| doc.get(key).and_then(Value::as_bool))
                        })
                        .unwrap_or(false)
                };
                let normalized = resolved.and_then(|model| claude_normalized_model(model));
                let catalog_entry = normalized.as_ref().and_then(|(dotted, dashed)| {
                    lookup_claude_catalog(&catalog_models, dotted, dashed)
                });
                if item.metadata.is_none()
                    && let Some(entry) = catalog_entry
                {
                    item.metadata = entry.metadata();
                }
                let caps_match = normalized
                    .as_ref()
                    .and_then(|(dotted, dashed)| claude_capability_match(&env, dotted, dashed));
                let explicitly_disabled = caps_match.as_ref().is_some_and(Vec::is_empty);
                let fast_supported = normalized.as_ref().is_some_and(|(dotted, dashed)| {
                    modern
                        && [
                            "claude-opus-4-8",
                            "claude-opus-5",
                            "claude-opus-5-5",
                            "claude-fable-5-2",
                            "claude-mythos-5-2",
                        ]
                        .iter()
                        .any(|name| dashed.ends_with(name))
                        || installed_version.as_deref() == Some("2.1.87")
                            && dashed.contains("opus-4-6")
                        || modern
                            && claude_capability_match(&env, dotted, dashed)
                                .is_some_and(|caps| caps.contains(&"fast_mode"))
                        || modern && catalog_entry.is_some_and(|entry| entry.fast_mode)
                });
                // Per product requirement: ALL models on modern Claude Code (>= 2.1.284)
                // support Ultracode (not only Claude's own models), unless explicitly
                // marked reasoning-disabled.
                item.controls = Some(NativeModelControls {
                    fast_mode_supported: Some(fast_supported),
                    default_fast_mode: (!out.failed)
                        .then(|| flag("fastMode") && !flag("fastModePerSessionOptIn")),
                    ultracode_supported: Some(modern && !explicitly_disabled),
                    default_ultracode: (modern && !out.failed).then(|| flag("ultracode")),
                    ..Default::default()
                });
            }
            out.controls = out
                .default
                .as_ref()
                .and_then(|id| out.items.get(id))
                .and_then(|item| item.controls.clone());
            if out.controls.is_none() {
                out.controls = out.items.values().find_map(|item| item.controls.clone());
            }
            if out.controls.is_none() {
                out.controls = Some(NativeModelControls {
                    fast_mode_supported: Some(false),
                    default_fast_mode: (!out.failed)
                        .then(|| top_flag("fastMode") && !top_flag("fastModePerSessionOptIn")),
                    ultracode_supported: Some(modern),
                    default_ultracode: (modern && !out.failed).then(|| top_flag("ultracode")),
                    ..Default::default()
                });
            }
        }
        "codex" => {
            if let Some(root) = &root {
                if let Some(cache) = out.read(&root.join("models_cache.json")) {
                    codex_catalog(&mut out, &cache, "native_cache");
                }
                if let Some(doc) = out.read(&root.join("config.toml")) {
                    let active_profile =
                        doc.get("profile").and_then(Value::as_str).and_then(|name| {
                            doc.get("profiles").and_then(|profiles| profiles.get(name))
                        });
                    if let Some(path) = text(
                        active_profile
                            .and_then(|profile| profile.get("model_catalog_json"))
                            .or_else(|| doc.get("model_catalog_json")),
                    ) {
                        let path = expand_home(Path::new(&path), environment);
                        let path = if path.is_absolute() {
                            path
                        } else {
                            root.join(path)
                        };
                        // An explicit catalog replaces the native cache, including its effort menus.
                        out.items.clear();
                        if let Some(catalog) =
                            out.read_with_limit(&path, CODEX_MODEL_CATALOG_MAX_BYTES)
                        {
                            codex_catalog(&mut out, &catalog, "native_config");
                        } else {
                            out.failed = true;
                        }
                    }
                    out.selected(
                        active_profile
                            .and_then(|profile| profile.get("model"))
                            .or_else(|| doc.get("model")),
                    );
                    out.configured_thinking(
                        "codex",
                        active_profile
                            .and_then(|profile| profile.get("model_reasoning_effort"))
                            .or_else(|| doc.get("model_reasoning_effort")),
                    );
                    let default_tier = text(
                        active_profile
                            .and_then(|profile| profile.get("service_tier"))
                            .or_else(|| doc.get("service_tier")),
                    )
                    .and_then(|tier| codex_service_tier(&tier).map(str::to_owned));
                    if let Some(tier) = default_tier {
                        for item in out.items.values_mut() {
                            item.controls
                                .get_or_insert_with(Default::default)
                                .default_service_tier = Some(tier.clone());
                        }
                        out.controls = Some(NativeModelControls {
                            default_service_tier: Some(tier),
                            ..Default::default()
                        });
                    }
                    if let (Some(model), Some(thinking)) = (&out.default, &out.thinking)
                        && let Some(options) = out
                            .items
                            .get_mut(model)
                            .and_then(|item| item.thinking.as_mut())
                        && options
                            .options
                            .iter()
                            .any(|choice| choice.value == *thinking)
                    {
                        options.current = Some(thinking.clone());
                    }
                    if let Some(profiles) = doc.get("profiles").and_then(Value::as_object) {
                        for profile in profiles.values() {
                            out.add(
                                text(profile.get("model")),
                                None,
                                "native_config",
                                "Codex 配置档案",
                            );
                        }
                    }
                }
                if let Some(controls) = out
                    .default
                    .as_ref()
                    .and_then(|id| out.items.get(id))
                    .and_then(|item| item.controls.clone())
                {
                    out.controls = Some(controls);
                }
            }
        }
        "opencode" => {
            let configured = environment.variables.get("OPENCODE_CONFIG").cloned();
            let mut files = roots
                .iter()
                .flat_map(|root| {
                    ["config.json", "opencode.json", "opencode.jsonc"].map(|name| root.join(name))
                })
                .collect::<Vec<_>>();
            if let Some(file) = configured {
                files.push(file);
            }
            if let Some(workspace) = workspace {
                files.extend([
                    workspace.join("opencode.json"),
                    workspace.join("opencode.jsonc"),
                ]);
            }
            opencode_like_models(&mut out, &files, "OpenCode 原生配置");
        }
        "gemini" => {
            if let Some(root) = &root
                && let Some(doc) = out.read(&root.join("settings.json"))
            {
                // Gemini CLI's settings file uses model.name for its configured default.
                out.selected(doc.pointer("/model/name"));
            }
        }
        "antigravity" => {
            if let Some(root) = &root {
                for (name, max_bytes) in [
                    ("settings.json", 4 * 1024 * 1024),
                    (
                        "magpie-settings.json",
                        ANTIGRAVITY_MAGPIE_SETTINGS_MAX_BYTES,
                    ),
                ] {
                    if let Some(doc) = out.read_with_limit(&root.join(name), max_bytes) {
                        out.selected(doc.get("model"));
                        antigravity_custom_models(&mut out, &doc);
                    }
                }
            }
        }
        "pi" => {
            let pi_root = environment
                .variables
                .get("PI_CODING_AGENT_DIR")
                .map(|path| expand_home(path, environment))
                .or(root);
            if let Some(root) = pi_root {
                if let Some(doc) = out.read(&root.join("models.json"))
                    && let Some(providers) = doc.get("providers").and_then(Value::as_object)
                {
                    for (provider, value) in providers {
                        if let Some(models) = value.get("models").and_then(Value::as_array) {
                            for model in models {
                                if let Some(id) = text(model.get("id")) {
                                    let id = format!("{provider}/{id}");
                                    out.add(
                                        Some(id.clone()),
                                        text(model.get("name")),
                                        "native_config",
                                        "Pi 原生配置",
                                    );
                                    if let Some(item) = out.items.get_mut(&id) {
                                        item.metadata =
                                            model_metadata(model, "pi", "native_config");
                                        item.thinking =
                                            pi_reasoning_choices(model).map(|options| {
                                                crate::NativeReasoningOptions {
                                                    model: Some(id),
                                                    current: None,
                                                    selectable: model["reasoning"] == true
                                                        && !options.is_empty(),
                                                    options,
                                                }
                                            });
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(doc) = out.read(&root.join("settings.json")) {
                    if let (Some(provider), Some(model)) = (
                        text(doc.get("defaultProvider")),
                        text(doc.get("defaultModel")),
                    ) {
                        out.selected(Some(&Value::String(format!("{provider}/{model}"))));
                    }
                    out.configured_thinking("pi", doc.get("defaultThinkingLevel"));
                    for (id, item) in &mut out.items {
                        if let Some(options) = &mut item.thinking {
                            let configured = text(
                                doc.get("modelThinkingLevels")
                                    .and_then(|levels| levels.get(id)),
                            )
                            .or_else(|| out.thinking.clone());
                            options.current = configured.filter(|level| {
                                options.options.iter().any(|choice| choice.value == *level)
                            });
                        }
                    }
                    if let Some(model) = &out.default
                        && let Some(level) = text(
                            doc.get("modelThinkingLevels")
                                .and_then(|levels| levels.get(model)),
                        )
                    {
                        out.configured_thinking("pi", Some(&Value::String(level)));
                    }
                    if let (Some(model), Some(thinking)) = (&out.default, &out.thinking)
                        && let Some(options) = out
                            .items
                            .get_mut(model)
                            .and_then(|item| item.thinking.as_mut())
                        && options
                            .options
                            .iter()
                            .any(|choice| choice.value == *thinking)
                    {
                        options.current = Some(thinking.clone());
                    }
                }
            }
        }
        "omp" => {
            if let Some(root) = &root {
                if let Some(doc) = out.read(&root.join("models.yml")) {
                    omp_catalog(&mut out, &doc);
                }
                if let Some(doc) = out.read(&root.join("config.yml")) {
                    out.selected(doc.pointer("/modelRoles/default"));
                    out.thinking = text(doc.get("defaultThinkingLevel")).filter(|level| {
                        level == "auto"
                            || prismlab_runtime::reasoning::PI_REASONING_EFFORTS
                                .contains(&level.as_str())
                    });
                }
                if let Ok(Some(bytes)) = io::read(&root.join("config.yml"))
                    && let Ok(body) = std::str::from_utf8(&bytes)
                    && let Some(model) = omp_yaml_default_model(body)
                {
                    out.add(Some(model.clone()), None, "native_config", "OMP 原生配置");
                    out.selected(Some(&Value::String(model)));
                }
                if out.default.is_none()
                    && let Some(doc) = out.read(&root.join("settings.json"))
                {
                    if let (Some(provider), Some(model)) = (
                        text(doc.get("defaultProvider")),
                        text(doc.get("defaultModel")),
                    ) {
                        let full = format!("{provider}/{model}");
                        out.add(Some(full.clone()), None, "native_config", "OMP 原生配置");
                        out.selected(Some(&Value::String(full)));
                    }
                    if out.thinking.is_none() {
                        out.thinking = text(doc.get("defaultThinkingLevel")).filter(|level| {
                            level == "auto"
                                || prismlab_runtime::reasoning::PI_REASONING_EFFORTS
                                    .contains(&level.as_str())
                        });
                    }
                }
                for item in out.items.values_mut() {
                    if let Some(thinking) = &mut item.thinking
                        && let Some(level) = &out.thinking
                    {
                        thinking.current = Some(level.clone()).filter(|level| {
                            thinking.options.iter().any(|option| option.value == *level)
                        });
                    }
                }
            }
        }
        "kimi" => {
            if let Some(root) = &root
                && let Some(doc) = out.read(&root.join("config.toml"))
            {
                let global_thinking = text(
                    doc.pointer("/thinking/effort")
                        .or_else(|| doc.pointer("/thinking/default_effort")),
                );
                if let Some(models) = doc.get("models").and_then(Value::as_object) {
                    for (id, model) in models {
                        let wire_model = text(model.get("model"));
                        out.add(
                            Some(id.clone()),
                            wire_model.clone(),
                            "native_config",
                            "Kimi 原生模型",
                        );
                        if let Some(item) = out.items.get_mut(id) {
                            item.wire_model = wire_model.filter(|wire| wire != id);
                            let mut meta = model_metadata(model, "kimi", "native_config");
                            let efforts = effort_choices_from_array(model.get("support_efforts"));
                            let has_thinking_cap = model
                                .get("capabilities")
                                .and_then(Value::as_array)
                                .is_some_and(|caps| {
                                    caps.iter().any(|c| {
                                        matches!(c.as_str(), Some("thinking" | "always_thinking"))
                                    })
                                });
                            if !efforts.is_empty() {
                                let current = text(model.get("default_effort"))
                                    .or_else(|| global_thinking.clone())
                                    .filter(|lvl| efforts.iter().any(|c| c.value == *lvl));
                                item.thinking = Some(crate::NativeReasoningOptions {
                                    model: Some(id.clone()),
                                    current,
                                    selectable: true,
                                    options: efforts,
                                });
                            }
                            if has_thinking_cap || item.thinking.is_some() {
                                if let Some(meta) = &mut meta {
                                    meta.reasoning = Some(true);
                                } else {
                                    meta = Some(NativeModelMetadata {
                                        source: "native_config",
                                        context_tokens: None,
                                        output_tokens: None,
                                        inputs: Vec::new(),
                                        tool_call: None,
                                        reasoning: Some(true),
                                    });
                                }
                            }
                            item.metadata = meta;
                        }
                    }
                }
                out.selected(doc.get("default_model"));
                out.thinking = out
                    .default
                    .as_ref()
                    .and_then(|id| out.items.get(id))
                    .and_then(|item| item.thinking.as_ref())
                    .and_then(|t| t.current.clone())
                    .or(global_thinking);
            }
        }
        "qwen" => {
            if let Some(root) = &root
                && let Some(doc) = out.read(&root.join("settings.json"))
            {
                let global_effort = text(
                    doc.pointer("/model/thinking/effort")
                        .or_else(|| doc.pointer("/thinking/effort")),
                );
                if let Some(providers) = doc.get("providers").and_then(Value::as_object) {
                    for (prov_id, provider) in providers {
                        if let Some(models) = provider.get("models").and_then(Value::as_array) {
                            for model in models {
                                if let Some(raw_id) = text(model.get("id")) {
                                    let full_id = if raw_id.contains('/') {
                                        raw_id.clone()
                                    } else {
                                        format!("{prov_id}/{raw_id}")
                                    };
                                    out.add(
                                        Some(full_id.clone()),
                                        text(model.get("name")),
                                        "native_config",
                                        "Qwen 原生模型",
                                    );
                                    apply_qwen_model_thinking(
                                        &mut out,
                                        &full_id,
                                        model,
                                        global_effort.as_deref(),
                                    );
                                }
                            }
                        }
                    }
                }
                if let Some(providers) = doc.get("modelProviders").and_then(Value::as_object) {
                    for value in providers.values() {
                        if let Some(models) = value.as_array() {
                            for model in models {
                                if let Some(id) = text(model.get("id")) {
                                    out.add(
                                        Some(id.clone()),
                                        text(model.get("name")),
                                        "native_config",
                                        "Qwen 原生模型",
                                    );
                                    apply_qwen_model_thinking(
                                        &mut out,
                                        &id,
                                        model,
                                        global_effort.as_deref(),
                                    );
                                }
                            }
                        }
                    }
                }
                out.selected(doc.get("model").and_then(|value| value.get("name")));
                out.thinking = out
                    .default
                    .as_ref()
                    .and_then(|id| out.items.get(id))
                    .and_then(|item| item.thinking.as_ref())
                    .and_then(|t| t.current.clone())
                    .or(global_effort);
            }
        }
        "codebuddy" => codebuddy_models(&mut out, environment, workspace),
        "copilot" => copilot_models(&mut out, environment, workspace),
        "droid" => droid_models(&mut out, environment, workspace),
        "grok-build" => grok_models(&mut out, environment),
        "dsh" => dsh_models(&mut out, environment),
        "hermes" => hermes_models(&mut out, root.as_deref(), environment),
        "mistral" => mistral_models(&mut out, root.as_deref()),
        "mimocode" => mimocode_models(&mut out, &roots, workspace),
        "minimax-code" => minimax_models(&mut out, root.as_deref()),
        "cline" => cline_models(&mut out, root.as_deref(), environment),
        "commandcode" => commandcode_models(&mut out, root.as_deref()),
        "snow" => snow_models(&mut out, root.as_deref()),
        _ => {}
    }
    let mut notices = if out.failed {
        vec!["部分原生模型配置暂不可读"]
    } else {
        Vec::new()
    };
    if entry.id == "droid" {
        notices
            .push("Droid 模型来自可读取的本地设置；组织策略和会话中的实际选择仍以原生确认为准。");
    }
    NativeModelChoices {
        items: out.items.into_values().collect(),
        default_model: out.default,
        default_thinking: out.thinking,
        notices,
        controls: out.controls,
    }
}

/// Native Pi model schema, shared by local discovery and the RPC handshake.
/// An unfamiliar mapping is unknown, not evidence that a level is unavailable.
pub(crate) fn pi_reasoning_choices(model: &Value) -> Option<Vec<crate::NativeReasoningChoice>> {
    let reasoning = model.get("reasoning")?.as_bool()?;
    let mapping = if reasoning {
        match model.get("thinkingLevelMap") {
            Some(value) => Some(value.as_object()?),
            None => None,
        }
    } else {
        None
    };
    if mapping.is_some_and(|mapping| {
        mapping
            .values()
            .any(|value| !value.is_null() && !value.is_string())
    }) {
        return None;
    }
    Some(
        prismlab_runtime::reasoning::PI_REASONING_EFFORTS
            .iter()
            .filter(|level| {
                if !reasoning {
                    return **level == "off";
                }
                match mapping.and_then(|mapping| mapping.get(**level)) {
                    Some(Value::Null) => false,
                    Some(_) => true,
                    None => !matches!(**level, "xhigh" | "max"),
                }
            })
            .map(|value| crate::NativeReasoningChoice {
                value: (*value).into(),
                label: (*value).into(),
            })
            .collect(),
    )
}

fn codex_reasoning_options(model: &Value, id: &str) -> Option<crate::NativeReasoningOptions> {
    let levels = model
        .get("supported_reasoning_levels")
        .and_then(Value::as_array)
        .or_else(|| {
            model
                .get("supportedReasoningEfforts")
                .and_then(Value::as_array)
        })?;
    let mut options = Vec::new();
    for level in levels.iter().take(128) {
        let Some(value) = level
            .as_str()
            .or_else(|| level.get("effort").and_then(Value::as_str))
            .and_then(prismlab_runtime::reasoning::canonical_codex_effort)
        else {
            continue;
        };
        if !options
            .iter()
            .any(|choice: &crate::NativeReasoningChoice| choice.value == value)
        {
            options.push(crate::NativeReasoningChoice {
                label: value.clone(),
                value,
            });
        }
    }
    let current = model
        .get("default_reasoning_level")
        .or_else(|| model.get("defaultReasoningEffort"))
        .and_then(Value::as_str)
        .and_then(prismlab_runtime::reasoning::canonical_codex_effort)
        .filter(|level| options.iter().any(|choice| choice.value == *level));
    Some(crate::NativeReasoningOptions {
        model: Some(id.into()),
        current,
        selectable: !options.is_empty(),
        options,
    })
}

fn codex_catalog(out: &mut Inventory, catalog: &Value, source: &'static str) {
    let Some(models) = catalog.as_array().or_else(|| {
        catalog
            .get("models")
            .or_else(|| catalog.get("data"))
            .and_then(Value::as_array)
    }) else {
        out.failed = true;
        return;
    };
    for model in models {
        if model.get("visibility").and_then(Value::as_str) == Some("hide") {
            continue;
        }
        let Some(id) = text(
            model
                .get("slug")
                .or_else(|| model.get("id"))
                .or_else(|| model.get("model")),
        ) else {
            continue;
        };
        out.add(
            Some(id.clone()),
            text(
                model
                    .get("display_name")
                    .or_else(|| model.get("displayName")),
            ),
            source,
            if source == "native_cache" {
                "Codex 原生缓存"
            } else {
                "Codex 配置模型目录"
            },
        );
        if let Some(item) = out.items.get_mut(&id) {
            item.thinking = codex_reasoning_options(model, &id);
            item.metadata = model_metadata(model, "codex", source);
            let mut tiers = Vec::new();
            for tier in model
                .get("service_tiers")
                .or_else(|| model.get("serviceTiers"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(32)
            {
                let Some(value) = tier
                    .as_str()
                    .or_else(|| tier.get("id").and_then(Value::as_str))
                    .and_then(codex_service_tier)
                else {
                    continue;
                };
                if value == "default"
                    || tiers
                        .iter()
                        .any(|tier: &NativeServiceTier| tier.value == value)
                {
                    continue;
                }
                let (label, description) = match value {
                    "priority" => ("快速", "优先响应通道"),
                    "ultrafast" => ("极速", "超快响应通道"),
                    "flex" => ("弹性", "弹性服务档位"),
                    _ => continue,
                };
                tiers.push(NativeServiceTier {
                    value: value.into(),
                    label: label.into(),
                    description: text(tier.get("description"))
                        .unwrap_or_else(|| description.into()),
                });
            }
            if !tiers.is_empty() {
                tiers.insert(
                    0,
                    NativeServiceTier {
                        value: "default".into(),
                        label: "标准".into(),
                        description: "默认服务档位".into(),
                    },
                );
            }
            let default = text(
                model
                    .get("default_service_tier")
                    .or_else(|| model.get("defaultServiceTier")),
            )
            .and_then(|tier| codex_service_tier(&tier).map(str::to_owned));
            if !tiers.is_empty() || default.is_some() {
                item.controls = Some(NativeModelControls {
                    service_tiers: tiers,
                    default_service_tier: default,
                    ..Default::default()
                });
            }
        }
    }
}

fn opencode_default(model: Option<&Value>) -> Option<Value> {
    let model = model?;
    if model.is_string() {
        return Some(model.clone());
    }
    let provider = text(model.get("providerID"))?;
    let id = text(model.get("model").or_else(|| model.get("modelID")))?;
    Some(Value::String(format!("{provider}/{id}")))
}

fn opencode_reasoning_options(model: &Value, id: &str) -> Option<crate::NativeReasoningOptions> {
    let variants = model.get("variants")?;
    let entries: Vec<_> = if let Some(values) = variants.as_object() {
        values
            .iter()
            .map(|(id, value)| (id.as_str(), value))
            .collect()
    } else {
        variants
            .as_array()?
            .iter()
            .map(|value| Some((value.get("id")?.as_str()?, value)))
            .collect::<Option<Vec<_>>>()?
    };
    if entries.len() > 128 {
        return None;
    }
    let mut options = Vec::new();
    for (value, settings) in entries {
        if settings["disabled"] == true {
            continue;
        }
        if !prismlab_runtime::reasoning::valid_dynamic_effort(value) || value.is_empty() {
            return None;
        }
        if !options
            .iter()
            .any(|choice: &crate::NativeReasoningChoice| choice.value == value)
        {
            options.push(crate::NativeReasoningChoice {
                value: value.into(),
                label: value.into(),
            });
        }
    }
    Some(crate::NativeReasoningOptions {
        model: Some(id.into()),
        current: None,
        selectable: !options.is_empty(),
        options,
    })
}

// Native Claude 2.1.329 embedded model records: each has effort/xhigh_effort/max_effort.
const CLAUDE_EXTENDED_EFFORT_MODELS: &[(&str, &str)] = &[
    ("claude-haiku-5-5", "medium"),
    ("claude-sonnet-5-5", "medium"),
    ("claude-sonnet-5", "high"),
    ("claude-opus-4-7", "xhigh"),
    ("claude-opus-4-8", "high"),
    ("claude-opus-5-5", "medium"),
    ("claude-opus-5", "high"),
    ("claude-fable-5-2", "medium"),
    ("claude-fable-5-1", "high"),
    ("claude-fable-5", "high"),
    ("claude-mythos-5-2", "medium"),
    ("claude-mythos-5-1", "high"),
];

pub(crate) fn claude_is_modern(installed_version: Option<&str>) -> bool {
    match installed_version {
        None => true,
        Some(version) => {
            let numeric = version
                .split(|c: char| !c.is_ascii_digit() && c != '.')
                .find(|part| part.contains('.'))
                .unwrap_or(version);
            let parts = numeric
                .split('.')
                .filter_map(|part| part.parse::<u32>().ok())
                .collect::<Vec<_>>();
            parts.is_empty() || parts.as_slice() >= [2, 1, 284].as_slice()
        }
    }
}

fn claude_normalized_model(model: &str) -> Option<(String, String)> {
    let raw = model.to_lowercase();
    let raw = raw.split('[').next()?.trim();
    if raw.is_empty() {
        return None;
    }
    Some((raw.to_owned(), raw.replace('.', "-")))
}

fn claude_capability_match<'a>(
    env: &'a BTreeMap<String, String>,
    dotted: &str,
    dashed: &str,
) -> Option<Vec<&'a str>> {
    env.get("CLAUDE_CODE_MODEL_CAPABILITIES").and_then(|caps| {
        caps.split(';').find_map(|entry| {
            let (pattern, values) = entry.split_once('=')?;
            let pattern = pattern.trim().to_ascii_lowercase();
            if pattern.is_empty() {
                return None;
            }
            let matches = |candidate: &str| {
                pattern
                    .strip_suffix('*')
                    .map_or(candidate == pattern, |prefix| candidate.starts_with(prefix))
            };
            (matches(dotted) || matches(dashed)).then(|| {
                values
                    .split(',')
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .collect::<Vec<_>>()
            })
        })
    })
}

#[derive(Clone)]
struct ClaudeCatalogEntry {
    id: String,
    name: Option<String>,
    max_input_tokens: Option<u64>,
    max_output_tokens: Option<u64>,
    effort_levels: Vec<String>,
    fast_mode: bool,
    images: bool,
}

impl ClaudeCatalogEntry {
    fn metadata(&self) -> Option<NativeModelMetadata> {
        let mut inputs = Vec::new();
        if self.images {
            inputs.push("text".into());
            inputs.push("image".into());
        }
        let reasoning = (!self.effort_levels.is_empty()).then_some(true);
        (self.max_input_tokens.is_some()
            || self.max_output_tokens.is_some()
            || !inputs.is_empty()
            || reasoning.is_some())
        .then_some(NativeModelMetadata {
            source: "native_cache",
            context_tokens: self.max_input_tokens,
            output_tokens: self.max_output_tokens,
            inputs,
            tool_call: None,
            reasoning,
        })
    }
}

/// Reads Claude Code 2.1.323+ `<root>/cache/model-catalog/*-cc.json` (version-2
/// files) with strict bounds. Malformed or half-written cache files are ignored.
fn read_claude_model_catalog(root: &Path) -> BTreeMap<String, ClaudeCatalogEntry> {
    const MAX_FILES: usize = 16;
    const MAX_BYTES: u64 = 2 * 1024 * 1024;
    let dir = root.join("cache").join("model-catalog");
    let Ok(read_dir) = std::fs::read_dir(&dir) else {
        return BTreeMap::new();
    };
    let mut parsed: Vec<(f64, Vec<ClaudeCatalogEntry>)> = Vec::new();
    for entry in read_dir.flatten().take(64) {
        if parsed.len() >= MAX_FILES {
            break;
        }
        let path = entry.path();
        if !path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with("-cc.json"))
        {
            continue;
        }
        let Ok(Some(bytes)) = io::read_with_limit(&path, MAX_BYTES) else {
            continue;
        };
        let Ok(doc) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        if doc.get("version").and_then(Value::as_u64) != Some(2)
            || doc.pointer("/catalog/surface").and_then(Value::as_str) != Some("cc")
        {
            continue;
        }
        let Some(models) = doc
            .pointer("/catalog/config/models")
            .and_then(Value::as_array)
        else {
            continue;
        };
        let fetched_at = doc.get("fetchedAt").and_then(Value::as_f64).unwrap_or(0.0);
        let mut entries = Vec::new();
        for model in models.iter().take(MAX_NATIVE_MODEL_CHOICES) {
            let Some(id) = text(model.get("id")) else {
                continue;
            };
            let runtime = model.get("runtime");
            let efforts: Vec<String> = runtime
                .and_then(|r| r.get("effort_levels"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|lvl| prismlab_runtime::reasoning::CLAUDE_REASONING_EFFORTS.contains(lvl))
                .map(str::to_owned)
                .collect();
            let caps: Vec<&str> = runtime
                .and_then(|r| r.get("capabilities"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let fast_mode = runtime
                .and_then(|r| r.get("fast_mode"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || caps.iter().any(|c| matches!(*c, "fast_mode" | "fastMode"));
            let images = caps.contains(&"mm_images");
            let count = |val: Option<&Value>| {
                val.and_then(Value::as_u64)
                    .filter(|v| (1..=9_007_199_254_740_991).contains(v))
            };
            entries.push(ClaudeCatalogEntry {
                id,
                name: text(model.get("name")),
                max_input_tokens: count(runtime.and_then(|r| r.get("max_input_tokens"))),
                max_output_tokens: count(runtime.and_then(|r| r.get("max_output_tokens"))),
                effort_levels: efforts,
                fast_mode,
                images,
            });
        }
        parsed.push((fetched_at, entries));
    }
    parsed.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut result = BTreeMap::new();
    for (_, entries) in parsed {
        for entry in entries {
            if let Some((dotted, _)) = claude_normalized_model(&entry.id) {
                result.insert(dotted, entry);
            }
        }
    }
    result
}

fn lookup_claude_catalog<'a>(
    catalog: &'a BTreeMap<String, ClaudeCatalogEntry>,
    dotted: &str,
    dashed: &str,
) -> Option<&'a ClaudeCatalogEntry> {
    catalog
        .get(dotted)
        .or_else(|| catalog.get(dashed))
        .or_else(|| {
            catalog.values().find(|entry| {
                claude_normalized_model(&entry.id)
                    .is_some_and(|(d, da)| d == dotted || da == dashed)
            })
        })
}

fn claude_reasoning_options(
    model: &str,
    id: &str,
    env: &BTreeMap<String, String>,
    installed_version: Option<&str>,
    catalog: &BTreeMap<String, ClaudeCatalogEntry>,
) -> Option<crate::NativeReasoningOptions> {
    let (dotted, dashed) = claude_normalized_model(model)?;
    let native_default = CLAUDE_EXTENDED_EFFORT_MODELS
        .iter()
        .find_map(|(name, default)| dashed.ends_with(name).then_some(*default));
    // Magpie's native capability grammar advertises standard effort plus optional xhigh/max.
    let declared = claude_capability_match(env, &dotted, &dashed);
    let catalog_efforts = lookup_claude_catalog(catalog, &dotted, &dashed)
        .filter(|entry| !entry.effort_levels.is_empty())
        .map(|entry| entry.effort_levels.clone());
    let levels: Vec<String> = if installed_version == Some("2.1.87") {
        // Inspected CLI 2.1.87 has no xhigh. Only Opus 4.6 enables max by name.
        if let Some(caps) = declared {
            if !caps.contains(&"effort") {
                Vec::new()
            } else {
                let mut levels = vec!["low".into(), "medium".into(), "high".into()];
                if caps.contains(&"max_effort") {
                    levels.push("max".into());
                }
                levels
            }
        } else if dashed.contains("opus-4-6") {
            vec!["low".into(), "medium".into(), "high".into(), "max".into()]
        } else if dashed.contains("sonnet-4-6") {
            vec!["low".into(), "medium".into(), "high".into()]
        } else if dashed.contains("claude-") {
            Vec::new()
        } else {
            return None;
        }
    } else if let Some(caps) = declared {
        if !caps.contains(&"effort") {
            Vec::new()
        } else {
            prismlab_runtime::reasoning::CLAUDE_REASONING_EFFORTS
                .iter()
                .copied()
                .filter(|level| match *level {
                    "xhigh" => caps.contains(&"xhigh_effort"),
                    "max" => caps.contains(&"max_effort"),
                    _ => true,
                })
                .map(str::to_owned)
                .collect()
        }
    } else if let Some(levels) = catalog_efforts {
        levels
    } else if native_default.is_some() {
        // Model records inspected in native Claude 2.1.329's embedded source.
        prismlab_runtime::reasoning::CLAUDE_REASONING_EFFORTS
            .iter()
            .map(|s| (*s).to_owned())
            .collect()
    } else if dashed.contains("claude-opus-4-5") {
        // Magpie records this for 2.1.285; the inspected native 2.1.329
        // model record no longer declares effort for Opus 4.5.
        if installed_version == Some("2.1.285") {
            vec!["low".into(), "medium".into(), "high".into()]
        } else {
            Vec::new()
        }
    } else if dashed.contains("claude-opus-4-6") || dashed.contains("claude-sonnet-4-6") {
        vec!["low".into(), "medium".into(), "high".into(), "max".into()]
    } else if dashed.contains("claude-haiku-4-5")
        || dashed.contains("claude-sonnet-4-5")
        || dashed.contains("claude-3-")
        || dashed.ends_with("claude-opus-4-0")
        || dashed.ends_with("claude-opus-4-1")
        || dashed.ends_with("claude-sonnet-4-0")
    {
        Vec::new()
    } else {
        // Unknown models/aliases need native or configured capability evidence.
        return None;
    };
    Some(crate::NativeReasoningOptions {
        model: Some(id.into()),
        current: native_default
            .map(str::to_owned)
            .filter(|level| levels.iter().any(|l| l == level)),
        selectable: !levels.is_empty(),
        options: levels
            .into_iter()
            .map(|value| crate::NativeReasoningChoice {
                label: value.clone(),
                value,
            })
            .collect(),
    })
}

fn droid_models(out: &mut Inventory, environment: &DiscoveryEnvironment, workspace: Option<&Path>) {
    let layers = match super::droid::settings_layers(environment, workspace) {
        Ok(layers) => layers,
        Err(_) => {
            out.failed = true;
            return;
        }
    };
    // Normalize identities in each file before merging. Later local layers
    // replace lower definitions as whole entries; absent fields do not inherit
    // credentials or connection data from another definition of the same ID.
    for path in layers {
        let bytes = match io::read(&path) {
            Ok(None) => continue,
            Ok(Some(bytes)) => bytes,
            Err(_) => {
                out.failed = true;
                continue;
            }
        };
        let data =
            super::native_edit::NativeDocument::parse(super::ConfigRuntime::Droid, Some(&bytes))
                .and_then(|doc| {
                    Ok((
                        super::droid::models(&doc)?,
                        super::droid::default_model(&doc)?,
                    ))
                });
        let (models, default) = match data {
            Ok(data) => data,
            Err(_) => {
                out.failed = true;
                continue;
            }
        };
        let mut seen = std::collections::BTreeSet::new();
        for model in models {
            if seen.insert(model.id.clone()) {
                let model_id = model.id.clone();
                out.add(
                    Some(model_id.clone()),
                    text(model.value.get("displayName")).or_else(|| text(model.value.get("model"))),
                    "native_config",
                    "Droid 本地自定义模型",
                );
                if let Some(item) = out.items.get_mut(&model_id) {
                    let configured = text(model.value.get("reasoningEffort"));
                    let mut options = effort_choices_from_array(
                        model
                            .value
                            .get("supportedReasoningEfforts")
                            .or_else(|| model.value.get("reasoningEfforts")),
                    );
                    if options.is_empty()
                        && let Some(ref effort) = configured
                        && !matches!(effort.as_str(), "none" | "off")
                    {
                        for lvl in ["off", "low", "medium", "high"] {
                            options.push(crate::NativeReasoningChoice {
                                value: lvl.into(),
                                label: lvl.into(),
                            });
                        }
                        if !options.iter().any(|c| c.value == *effort) {
                            options.push(crate::NativeReasoningChoice {
                                value: effort.clone(),
                                label: effort.clone(),
                            });
                        }
                    }
                    if !options.is_empty() {
                        let current =
                            configured.filter(|lvl| options.iter().any(|c| c.value == *lvl));
                        item.thinking = Some(crate::NativeReasoningOptions {
                            model: Some(model_id.clone()),
                            current,
                            selectable: true,
                            options,
                        });
                    }
                }
            }
        }
        out.selected(
            default
                .as_ref()
                .map(|model| Value::String(model.clone()))
                .as_ref(),
        );
        if let Some(doc) = out.read(&path)
            && let Some(effort) = text(doc.pointer("/sessionDefaultSettings/reasoningEffort"))
        {
            out.thinking = Some(effort);
        }
    }
    if let Some(default_id) = &out.default
        && out.thinking.is_none()
        && let Some(current) = out
            .items
            .get(default_id)
            .and_then(|i| i.thinking.as_ref())
            .and_then(|t| t.current.clone())
    {
        out.thinking = Some(current);
    }
    if out.failed {
        out.default = None;
    }
}

fn codebuddy_models(
    out: &mut Inventory,
    environment: &DiscoveryEnvironment,
    workspace: Option<&Path>,
) {
    let Some((settings, models)) =
        super::paired_config_paths(super::ConfigRuntime::Codebuddy, environment)
    else {
        return;
    };
    let disabled = environment
        .variables
        .get("CODEBUDDY_DISABLE_CUSTOM_MODELS_FILE")
        .is_some_and(|value| value == Path::new("1"));
    let mut available = None;
    if !disabled {
        for path in std::iter::once(models)
            .chain(workspace.map(|workspace| workspace.join(".codebuddy/models.json")))
        {
            if let Some(doc) = out.read_format(&path, true) {
                if let Some(models) = doc
                    .as_array()
                    .or_else(|| doc.get("models").and_then(Value::as_array))
                {
                    for model in models {
                        out.add(
                            text(model.get("id")),
                            text(model.get("name")),
                            "native_config",
                            "CodeBuddy 自定义模型",
                        );
                    }
                }
                if let Some(values) = doc.get("availableModels").and_then(Value::as_array) {
                    available = Some(
                        values
                            .iter()
                            .filter_map(|value| text(Some(value)))
                            .collect::<Vec<_>>(),
                    );
                }
            }
        }
    }
    for path in std::iter::once(settings).chain(workspace.into_iter().flat_map(|workspace| {
        let project = super::paired_targets::codebuddy_project_settings(environment, workspace);
        [
            project.join("settings.json"),
            project.join("settings.local.json"),
        ]
    })) {
        if let Some(doc) = out.read(&path) {
            out.selected(doc.get("model"));
        }
    }
    if let Some(model) = environment
        .variables
        .get("CODEBUDDY_MODEL")
        .and_then(|value| value.to_str())
        .filter(|value| !value.trim().is_empty())
    {
        out.selected(Some(&Value::String(model.into())));
    }
    if let Some(available) = available.filter(|values| !values.is_empty()) {
        out.items.retain(|id, _| {
            available
                .iter()
                .any(|allowed| allowed == id || allowed == id.trim_start_matches("custom-local:"))
        });
    }
}

fn copilot_models(
    out: &mut Inventory,
    environment: &DiscoveryEnvironment,
    workspace: Option<&Path>,
) {
    let Some((settings, providers)) =
        super::paired_config_paths(super::ConfigRuntime::Copilot, environment)
    else {
        return;
    };
    if let Some(doc) = out.read_format(&providers, true)
        && let Some(models) = doc.get("models").and_then(Value::as_array)
    {
        for model in models {
            if let (Some(id), Some(provider)) = (text(model.get("id")), text(model.get("provider")))
            {
                let full_id = format!("{provider}/{id}");
                out.add(
                    Some(full_id.clone()),
                    text(model.get("name")),
                    "native_config",
                    "Copilot 自定义模型",
                );
                if let Some(item) = out.items.get_mut(&full_id) {
                    let supports = model.pointer("/capabilities/supports");
                    let effort_field = supports.and_then(|s| s.get("reasoning_effort"));
                    let efforts = effort_choices_from_array(effort_field)
                        .into_iter()
                        .collect::<Vec<_>>();
                    let efforts = if efforts.is_empty() {
                        effort_choices_from_array(
                            supports.and_then(|s| s.get("reasoning_effort_levels")),
                        )
                    } else {
                        efforts
                    };
                    let has_reasoning =
                        !efforts.is_empty() || effort_field.and_then(Value::as_bool) == Some(true);
                    if !efforts.is_empty() {
                        item.thinking = Some(crate::NativeReasoningOptions {
                            model: Some(full_id.clone()),
                            current: None,
                            selectable: true,
                            options: efforts,
                        });
                    }
                    let context_tokens = model
                        .get("maxContextWindowTokens")
                        .or_else(|| model.pointer("/capabilities/limits/max_context_window_tokens"))
                        .and_then(Value::as_u64)
                        .filter(|v| (1..=9_007_199_254_740_991).contains(v));
                    let output_tokens = model
                        .get("maxOutputTokens")
                        .or_else(|| model.pointer("/capabilities/limits/max_output_tokens"))
                        .and_then(Value::as_u64)
                        .filter(|v| (1..=9_007_199_254_740_991).contains(v));
                    if context_tokens.is_some() || output_tokens.is_some() || has_reasoning {
                        item.metadata = Some(NativeModelMetadata {
                            source: "native_config",
                            context_tokens,
                            output_tokens,
                            inputs: Vec::new(),
                            tool_call: None,
                            reasoning: has_reasoning.then_some(true),
                        });
                    }
                }
            }
        }
    }
    if let Some(doc) = out.read(&settings) {
        out.selected(doc.get("model"));
    }
    if let Some(workspace) = workspace {
        // Copilot loads these only in a trusted repository. List the explicit
        // choices, but let its handshake establish the effective default.
        for file in [
            ".github/copilot/settings.json",
            ".github/copilot/settings.local.json",
        ] {
            if let Some(doc) = out.read(&workspace.join(file)) {
                out.add(
                    text(doc.get("model")),
                    None,
                    "native_config",
                    "项目模型（由 Copilot 确认信任后使用）",
                );
            }
        }
    }
}

fn grok_models(out: &mut Inventory, environment: &DiscoveryEnvironment) {
    let dir = environment
        .variables
        .get("GROK_HOME")
        .filter(|path| path.is_absolute())
        .cloned()
        .or_else(|| environment.home.as_ref().map(|home| home.join(".grok")));
    let Some(dir) = dir else {
        return;
    };
    let Some(doc) = out.read(&dir.join("config.toml")) else {
        return;
    };
    if let Some(models) = doc.get("model").and_then(Value::as_object) {
        for (id, model) in models {
            if model.get("hidden").and_then(Value::as_bool) == Some(true)
                || model.get("user_selectable").and_then(Value::as_bool) == Some(false)
            {
                continue;
            }
            let wire_model = text(model.get("model"));
            let label = text(model.get("name")).or_else(|| wire_model.clone());
            out.add(
                Some(id.clone()),
                label,
                "native_config",
                "Grok Build 本机配置",
            );
            if let Some(item) = out.items.get_mut(id) {
                item.wire_model = wire_model.filter(|wire| wire != id);
                let context_tokens = model
                    .get("context_window")
                    .and_then(Value::as_u64)
                    .filter(|v| (1..=9_007_199_254_740_991).contains(v));
                let output_tokens = model
                    .get("max_output_tokens")
                    .and_then(Value::as_u64)
                    .filter(|v| (1..=9_007_199_254_740_991).contains(v));
                let efforts: Vec<crate::NativeReasoningChoice> = model
                    .get("reasoning_efforts")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .filter(|v| !v.trim().is_empty() && v.len() <= 64)
                    .map(|v| crate::NativeReasoningChoice {
                        value: v.to_owned(),
                        label: v.to_owned(),
                    })
                    .collect();
                let has_reasoning = !efforts.is_empty()
                    || model
                        .get("supports_reasoning_effort")
                        .and_then(Value::as_bool)
                        == Some(true);
                if !efforts.is_empty() {
                    let current = text(model.get("default_reasoning_effort"))
                        .filter(|level| efforts.iter().any(|c| c.value == *level));
                    item.thinking = Some(crate::NativeReasoningOptions {
                        model: Some(id.clone()),
                        current,
                        selectable: true,
                        options: efforts,
                    });
                }
                if context_tokens.is_some() || output_tokens.is_some() || has_reasoning {
                    item.metadata = Some(NativeModelMetadata {
                        source: "native_config",
                        context_tokens,
                        output_tokens,
                        inputs: Vec::new(),
                        tool_call: None,
                        reasoning: has_reasoning.then_some(true),
                    });
                }
            }
        }
    }
    out.selected(doc.pointer("/models/default"));
}

fn dsh_models(out: &mut Inventory, environment: &DiscoveryEnvironment) {
    let dir = environment
        .variables
        .get("DSH_HOME")
        .filter(|path| path.is_absolute())
        .cloned()
        .or_else(|| environment.home.as_ref().map(|home| home.join(".dsh")));
    let Some(dir) = dir else {
        return;
    };
    let candidates = [
        dir.join("profiles").join("acp").join("cordis.patch.yml"),
        dir.join("profiles")
            .join("desktop")
            .join("cordis.patch.yml"),
        dir.join("profiles").join("web").join("cordis.patch.yml"),
        dir.join("cordis.patch.yml"),
    ];
    let mut parsed_candidate = None;
    for candidate in candidates {
        match io::read(&candidate) {
            Ok(Some(bytes)) => match String::from_utf8(bytes) {
                Ok(text) => match super::dsh_yaml::parse_cordis_providers(&text) {
                    Some(parsed) => {
                        let has_content = !parsed.2.is_empty() || parsed.0.is_some();
                        if parsed_candidate.is_none() || has_content {
                            parsed_candidate = Some(parsed);
                        }
                        if has_content {
                            break;
                        }
                    }
                    None => {
                        out.failed = true;
                        continue;
                    }
                },
                Err(_) => {
                    out.failed = true;
                    continue;
                }
            },
            Ok(None) => continue,
            Err(_) => {
                out.failed = true;
                continue;
            }
        }
    }
    let Some((default_selection, default_effort, providers)) = parsed_candidate else {
        return;
    };
    const EFFORT_ORDER: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh", "max"];
    for (route, provider) in providers {
        let route_label = text(provider.get("displayName")).unwrap_or_else(|| route.clone());
        let detail = format!("DSH 配置（{route_label}）");
        let Some(models) = provider.get("models").and_then(Value::as_array) else {
            continue;
        };
        for model in models {
            let Some(wire_id) = text(model.get("id")) else {
                continue;
            };
            let full_id = format!("{route}/{wire_id}");
            let label = text(model.get("name")).unwrap_or_else(|| wire_id.clone());
            out.add(Some(full_id.clone()), Some(label), "native_config", &detail);
            if let Some(item) = out.items.get_mut(&full_id) {
                item.wire_model = Some(wire_id);
                let context_tokens = model
                    .get("contextWindow")
                    .and_then(Value::as_u64)
                    .filter(|v| (1..=9_007_199_254_740_991).contains(v));
                let output_tokens = model
                    .get("maxTokens")
                    .and_then(Value::as_u64)
                    .filter(|v| (1..=9_007_199_254_740_991).contains(v));
                let mut inputs = Vec::new();
                for input in model
                    .get("input")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .take(16)
                {
                    if matches!(input, "text" | "image" | "audio" | "video" | "pdf")
                        && !inputs.iter().any(|existing| existing == input)
                    {
                        inputs.push(input.to_owned());
                    }
                }
                let mut raw_efforts: Vec<String> = Vec::new();
                if let Some(efforts_map) = model.get("reasoningEfforts").and_then(Value::as_object)
                {
                    for (key, val) in efforts_map {
                        if val.is_null() || val == &Value::Bool(false) {
                            continue;
                        }
                        if !key.trim().is_empty()
                            && key.len() <= 64
                            && !raw_efforts.iter().any(|e| e == key)
                        {
                            raw_efforts.push(key.clone());
                        }
                    }
                } else if let Some(efforts_arr) =
                    model.get("reasoningEfforts").and_then(Value::as_array)
                {
                    for value in efforts_arr.iter().filter_map(Value::as_str) {
                        if !value.trim().is_empty()
                            && value.len() <= 64
                            && !raw_efforts.iter().any(|e| e == value)
                        {
                            raw_efforts.push(value.to_owned());
                        }
                    }
                }
                raw_efforts.sort_by_key(|level| {
                    EFFORT_ORDER
                        .iter()
                        .position(|known| *known == level.as_str())
                        .unwrap_or(EFFORT_ORDER.len())
                });
                let has_reasoning = !raw_efforts.is_empty();
                if has_reasoning {
                    let options = raw_efforts
                        .into_iter()
                        .map(|value| crate::NativeReasoningChoice {
                            label: value.clone(),
                            value,
                        })
                        .collect();
                    item.thinking = Some(crate::NativeReasoningOptions {
                        model: Some(full_id.clone()),
                        current: None,
                        selectable: true,
                        options,
                    });
                }
                if context_tokens.is_some()
                    || output_tokens.is_some()
                    || !inputs.is_empty()
                    || has_reasoning
                {
                    item.metadata = Some(NativeModelMetadata {
                        source: "native_config",
                        context_tokens,
                        output_tokens,
                        inputs,
                        tool_call: None,
                        reasoning: has_reasoning.then_some(true),
                    });
                }
            }
        }
    }
    if let Some((provider, model)) = default_selection {
        out.selected(Some(&Value::String(format!("{provider}/{model}"))));
    }
    if let Some(effort) = default_effort.filter(|e| !e.trim().is_empty() && e.len() <= 64) {
        out.thinking = Some(effort.clone());
        if let Some(default_id) = &out.default
            && let Some(thinking) = out
                .items
                .get_mut(default_id)
                .and_then(|item| item.thinking.as_mut())
            && thinking.options.iter().any(|choice| choice.value == effort)
        {
            thinking.current = Some(effort);
        }
    }
}

fn omp_yaml_default_model(body: &str) -> Option<String> {
    let mut in_roles = false;
    for raw_line in body.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = raw_line
            .bytes()
            .take_while(|b| *b == b' ' || *b == b'\t')
            .count();
        if indent == 0 {
            in_roles = trimmed == "modelRoles:"
                || trimmed
                    .strip_prefix("modelRoles:")
                    .is_some_and(|rest| rest.trim().is_empty() || rest.trim().starts_with('#'));
            continue;
        }
        if !in_roles {
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("default:") else {
            continue;
        };
        let value = rest.trim();
        let unquoted = if let Some(inner) =
            value.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
        {
            inner
        } else if let Some(inner) = value.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
            inner
        } else {
            value.split(" #").next().unwrap_or(value).trim()
        };
        if !unquoted.is_empty() && unquoted.len() <= 512 && !unquoted.chars().any(char::is_control)
        {
            return Some(unquoted.to_owned());
        }
    }
    None
}

fn omp_catalog(out: &mut Inventory, doc: &Value) {
    let Some(providers) = doc.get("providers").and_then(Value::as_object) else {
        out.failed = true;
        return;
    };
    for (provider, settings) in providers {
        let Some(models) = settings.get("models") else {
            continue;
        };
        let entries: Vec<_> = if let Some(models) = models.as_array() {
            models
                .iter()
                .filter_map(|model| text(model.get("id")).map(|id| (id, model)))
                .collect()
        } else if let Some(models) = models.as_object() {
            models
                .iter()
                .map(|(id, model)| (text(model.get("id")).unwrap_or_else(|| id.clone()), model))
                .collect()
        } else {
            out.failed = true;
            continue;
        };
        for (model_id, model) in entries {
            let id = format!("{provider}/{model_id}");
            out.add(
                Some(id.clone()),
                text(model.get("name")),
                "native_config",
                "OMP 原生 YAML 模型",
            );
            if let Some(item) = out.items.get_mut(&id) {
                item.metadata = model_metadata(model, "pi", "native_config");
                let disabled = model.get("reasoning").and_then(Value::as_bool) == Some(false);
                let mode = model.pointer("/thinking/mode").and_then(Value::as_str);
                let levels = model
                    .pointer("/thinking/efforts")
                    .or_else(|| model.pointer("/thinking/levels"))
                    .and_then(Value::as_array);
                let known_mode = mode.is_some_and(|mode| {
                    matches!(
                        mode,
                        "effort"
                            | "budget"
                            | "google-level"
                            | "anthropic-adaptive"
                            | "anthropic-budget-effort"
                    )
                });
                let mut options = Vec::new();
                if !disabled
                    && known_mode
                    && let Some(levels) = levels
                {
                    // OMP's auto is a native per-turn strategy; off disables thinking.
                    options.push(crate::NativeReasoningChoice {
                        value: "auto".into(),
                        label: "auto".into(),
                    });
                    options.push(crate::NativeReasoningChoice {
                        value: "off".into(),
                        label: "off".into(),
                    });
                    for level in levels.iter().filter_map(Value::as_str).take(32) {
                        if ["off", "minimal", "low", "medium", "high", "xhigh", "max"]
                            .contains(&level)
                            && !options.iter().any(|choice| choice.value == level)
                        {
                            options.push(crate::NativeReasoningChoice {
                                value: level.into(),
                                label: level.into(),
                            });
                        }
                    }
                }
                if disabled || levels.is_some() {
                    let current = text(model.pointer("/thinking/defaultLevel"))
                        .filter(|level| options.iter().any(|option| option.value == *level));
                    item.thinking = Some(crate::NativeReasoningOptions {
                        model: Some(id),
                        current,
                        selectable: !options.is_empty(),
                        options,
                    });
                }
            }
        }
    }
}

fn effort_choices_from_array(value: Option<&Value>) -> Vec<crate::NativeReasoningChoice> {
    let mut options = Vec::new();
    for entry in value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(32)
    {
        let Some(raw) = entry
            .as_str()
            .or_else(|| entry.get("effort").and_then(Value::as_str))
            .or_else(|| entry.get("value").and_then(Value::as_str))
            .map(str::trim)
            .filter(|v| !v.is_empty() && v.len() <= 64 && !v.chars().any(char::is_control))
        else {
            continue;
        };
        if !options
            .iter()
            .any(|choice: &crate::NativeReasoningChoice| choice.value == raw)
        {
            options.push(crate::NativeReasoningChoice {
                value: raw.to_owned(),
                label: raw.to_owned(),
            });
        }
    }
    options
}

fn apply_qwen_model_thinking(
    out: &mut Inventory,
    id: &str,
    model: &Value,
    global_effort: Option<&str>,
) {
    let Some(item) = out.items.get_mut(id) else {
        return;
    };
    let options = effort_choices_from_array(
        model
            .pointer("/thinking/supportedEffortLevels")
            .or_else(|| model.get("supportedEffortLevels"))
            .or_else(|| model.get("reasoningEfforts")),
    );
    if !options.is_empty() {
        let current = text(
            model
                .pointer("/thinking/defaultEffortLevel")
                .or_else(|| model.pointer("/thinking/effort")),
        )
        .or_else(|| global_effort.map(str::to_owned))
        .filter(|lvl| options.iter().any(|c| c.value == *lvl));
        item.thinking = Some(crate::NativeReasoningOptions {
            model: Some(id.to_owned()),
            current,
            selectable: true,
            options,
        });
    }
}

fn opencode_like_models(out: &mut Inventory, files: &[PathBuf], detail: &str) {
    for file in files {
        if let Some(doc) = out.read(file) {
            for key in ["provider", "providers"] {
                if let Some(providers) = doc.get(key).and_then(Value::as_object) {
                    for (provider, value) in providers {
                        if let Some(models) = value.get("models").and_then(Value::as_object) {
                            for (id, model) in models {
                                let full_id = format!("{provider}/{id}");
                                out.add(
                                    Some(full_id.clone()),
                                    text(model.get("name")),
                                    "native_config",
                                    detail,
                                );
                                if let Some(item) = out.items.get_mut(&full_id) {
                                    item.metadata =
                                        model_metadata(model, "opencode", "native_config");
                                    if model.get("variants").is_some() {
                                        item.thinking = opencode_reasoning_options(model, &full_id);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let selected = opencode_default(doc.get("model"));
            out.selected(selected.as_ref());
            if let Some(variant) = doc
                .pointer("/model/variant")
                .and_then(Value::as_str)
                .or_else(|| doc.get("variant").and_then(Value::as_str))
                && let Some(options) = out
                    .default
                    .as_ref()
                    .and_then(|id| out.items.get_mut(id))
                    .and_then(|item| item.thinking.as_mut())
                && options.options.iter().any(|choice| choice.value == variant)
            {
                options.current = Some(variant.to_owned());
                out.thinking = Some(variant.to_owned());
            }
        }
    }
}

fn mimocode_models(out: &mut Inventory, roots: &[PathBuf], workspace: Option<&Path>) {
    let mut files = roots
        .iter()
        .flat_map(|root| {
            ["config.json", "mimocode.json", "mimocode.jsonc"].map(|name| root.join(name))
        })
        .collect::<Vec<_>>();
    if let Some(workspace) = workspace {
        files.extend([
            workspace.join("mimocode.json"),
            workspace.join("mimocode.jsonc"),
        ]);
    }
    opencode_like_models(out, &files, "MiMo Code 原生配置");
}

fn hermes_models(out: &mut Inventory, root: Option<&Path>, environment: &DiscoveryEnvironment) {
    let mut candidates = Vec::new();
    if let Some(root) = root {
        candidates.push(root.join("config.yaml"));
    }
    if let Some(home) = &environment.home {
        let fallback = home.join(".hermes").join("config.yaml");
        if !candidates.contains(&fallback) {
            candidates.push(fallback);
        }
    }
    let Some(doc) = candidates.iter().find_map(|path| out.read(path)) else {
        return;
    };
    let global_effort = text(
        doc.pointer("/model/reasoning_effort")
            .or_else(|| doc.get("reasoning_effort"))
            .or_else(|| doc.pointer("/reasoning/effort")),
    );
    if let Some(providers) = doc.get("providers").and_then(Value::as_object) {
        for (prov_id, prov) in providers {
            if let Some(models) = prov.get("models") {
                let entries: Vec<(String, Option<&Value>)> = if let Some(arr) = models.as_array() {
                    arr.iter()
                        .filter_map(|m| {
                            if let Some(s) = text(Some(m)) {
                                Some((s, None))
                            } else {
                                text(m.get("id").or_else(|| m.get("name"))).map(|id| (id, Some(m)))
                            }
                        })
                        .collect()
                } else if let Some(obj) = models.as_object() {
                    obj.iter()
                        .map(|(k, v)| (text(v.get("id")).unwrap_or_else(|| k.clone()), Some(v)))
                        .collect()
                } else {
                    Vec::new()
                };
                for (model_id, meta) in entries {
                    let full_id = if model_id.starts_with(&format!("{prov_id}/")) {
                        model_id.clone()
                    } else {
                        format!("{prov_id}/{model_id}")
                    };
                    let label = meta.and_then(|m| text(m.get("name")));
                    out.add(
                        Some(full_id.clone()),
                        label,
                        "native_config",
                        "Hermes 本机配置",
                    );
                    if let Some(meta) = meta
                        && let Some(item) = out.items.get_mut(&full_id)
                    {
                        let options = effort_choices_from_array(
                            meta.get("reasoning_efforts")
                                .or_else(|| meta.get("efforts"))
                                .or_else(|| meta.get("thinking_levels")),
                        );
                        if !options.is_empty() {
                            let current = text(meta.get("default_effort"))
                                .or_else(|| global_effort.clone())
                                .filter(|lvl| options.iter().any(|c| c.value == *lvl));
                            item.thinking = Some(crate::NativeReasoningOptions {
                                model: Some(full_id.clone()),
                                current,
                                selectable: true,
                                options,
                            });
                        }
                    }
                }
            }
        }
    }
    if let Some(default_model) = text(doc.pointer("/model/default").or_else(|| doc.get("model"))) {
        let provider = text(doc.pointer("/model/provider"));
        let selected = match provider {
            Some(prov)
                if !default_model.starts_with(&format!("{prov}/"))
                    && out.items.contains_key(&format!("{prov}/{default_model}")) =>
            {
                format!("{prov}/{default_model}")
            }
            _ => default_model,
        };
        out.selected(Some(&Value::String(selected)));
    }
    if let Some(effort) = global_effort {
        out.thinking = Some(effort);
    }
}

fn mistral_models(out: &mut Inventory, root: Option<&Path>) {
    let Some(root) = root else {
        return;
    };
    let Some(doc) = out.read(&root.join("config.toml")) else {
        return;
    };
    if let Some(models) = doc.get("models").and_then(Value::as_array) {
        for model in models {
            let wire_name = text(model.get("name"));
            let alias = text(model.get("alias"));
            let Some(id) = alias.clone().or_else(|| wire_name.clone()) else {
                continue;
            };
            out.add(
                Some(id.clone()),
                wire_name.clone(),
                "native_config",
                "Mistral Vibe 本机配置",
            );
            if let Some(item) = out.items.get_mut(&id) {
                item.wire_model = wire_name.filter(|w| w != &id);
                let options = effort_choices_from_array(model.get("thinking_levels"));
                let current_thinking = text(model.get("thinking"));
                if !options.is_empty() {
                    let current =
                        current_thinking.filter(|lvl| options.iter().any(|c| c.value == *lvl));
                    item.thinking = Some(crate::NativeReasoningOptions {
                        model: Some(id.clone()),
                        current,
                        selectable: true,
                        options,
                    });
                }
                let context_tokens = model
                    .get("max_context_length")
                    .and_then(Value::as_u64)
                    .filter(|v| (1..=9_007_199_254_740_991).contains(v));
                let mut inputs = Vec::new();
                if model.get("supports_images").and_then(Value::as_bool) == Some(true) {
                    inputs.push("text".into());
                    inputs.push("image".into());
                }
                let has_reasoning = item.thinking.is_some();
                if context_tokens.is_some() || !inputs.is_empty() || has_reasoning {
                    item.metadata = Some(NativeModelMetadata {
                        source: "native_config",
                        context_tokens,
                        output_tokens: None,
                        inputs,
                        tool_call: None,
                        reasoning: has_reasoning.then_some(true),
                    });
                }
            }
        }
    }
    out.selected(doc.get("active_model"));
    out.thinking = out
        .default
        .as_ref()
        .and_then(|id| out.items.get(id))
        .and_then(|item| item.thinking.as_ref())
        .and_then(|t| t.current.clone())
        .or_else(|| text(doc.get("thinking")));
}

fn minimax_models(out: &mut Inventory, root: Option<&Path>) {
    let Some(root) = root else {
        return;
    };
    let Some(doc) = out.read(&root.join("config.yaml")) else {
        return;
    };
    let default_variant = text(doc.get("defaultModelVariant"));
    if let Some(providers) = doc.get("custom_provider").and_then(Value::as_object) {
        for (prov_key, prov) in providers {
            if let Some(models) = prov.get("models").and_then(Value::as_object) {
                for (model_key, model) in models {
                    let full_id = format!("custom_provider:{prov_key}/{model_key}");
                    out.add(
                        Some(full_id.clone()),
                        text(model.get("name")),
                        "native_config",
                        "MiniMax Code 本机配置",
                    );
                    if let Some(item) = out.items.get_mut(&full_id) {
                        if model.get("variants").is_some() {
                            item.thinking = opencode_reasoning_options(model, &full_id);
                        } else {
                            let options = effort_choices_from_array(
                                model
                                    .get("reasoningEfforts")
                                    .or_else(|| model.get("effortLevels")),
                            );
                            if !options.is_empty() {
                                item.thinking = Some(crate::NativeReasoningOptions {
                                    model: Some(full_id.clone()),
                                    current: None,
                                    selectable: true,
                                    options,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(light) = text(doc.get("defaultLightModel")) {
        out.add(Some(light), None, "native_config", "MiniMax Code 本机配置");
    }
    out.selected(doc.get("defaultModel"));
    if let Some(variant) = default_variant {
        out.thinking = Some(variant.clone());
        if let Some(default_id) = &out.default
            && let Some(thinking) = out
                .items
                .get_mut(default_id)
                .and_then(|i| i.thinking.as_mut())
            && thinking.options.iter().any(|c| c.value == variant)
        {
            thinking.current = Some(variant);
        }
    }
}

fn cline_models(out: &mut Inventory, root: Option<&Path>, environment: &DiscoveryEnvironment) {
    let data_dir = environment
        .variables
        .get("CLINE_DATA_DIR")
        .filter(|p| p.is_absolute())
        .cloned()
        .or_else(|| root.map(|r| r.join("data")));
    let Some(data_dir) = data_dir else {
        return;
    };
    let settings_dir = data_dir.join("settings");
    if let Some(doc) = out.read(&settings_dir.join("models.json"))
        && let Some(models) = doc.get("models").and_then(Value::as_object)
    {
        for (id, model) in models {
            out.add(
                Some(id.clone()),
                text(model.get("name")),
                "native_config",
                "Cline 本机配置",
            );
            if let Some(item) = out.items.get_mut(id) {
                let options = effort_choices_from_array(
                    model
                        .get("reasoningEfforts")
                        .or_else(|| model.get("supportedEffortLevels")),
                );
                if !options.is_empty() {
                    item.thinking = Some(crate::NativeReasoningOptions {
                        model: Some(id.clone()),
                        current: None,
                        selectable: true,
                        options,
                    });
                }
            }
        }
    }
    if let Some(doc) = out.read(&settings_dir.join("providers.json")) {
        let last_used = text(doc.get("lastUsedProvider"));
        if let Some(providers) = doc.get("providers").and_then(Value::as_object) {
            for (prov_id, entry) in providers {
                let Some(settings) = entry.get("settings") else {
                    continue;
                };
                let model_id = text(settings.get("model"));
                if let Some(ref model_id) = model_id {
                    out.add(
                        Some(model_id.clone()),
                        None,
                        "native_config",
                        "Cline 本机配置",
                    );
                }
                if last_used.as_deref() == Some(prov_id.as_str()) {
                    if let Some(model_id) = model_id {
                        out.selected(Some(&Value::String(model_id)));
                    }
                    if let Some(effort) = text(settings.pointer("/reasoning/effort")) {
                        out.thinking = Some(effort);
                    }
                }
            }
        }
    }
}

fn commandcode_models(out: &mut Inventory, root: Option<&Path>) {
    let Some(root) = root else {
        return;
    };
    if let Some(doc) = out.read(&root.join("providers.json")) {
        for key in ["provider", "providers"] {
            if let Some(providers) = doc.get(key).and_then(Value::as_object) {
                for (prov_id, prov) in providers {
                    if let Some(models) = prov.get("models") {
                        let entries: Vec<(String, &Value)> = if let Some(obj) = models.as_object() {
                            obj.iter().map(|(k, v)| (k.clone(), v)).collect()
                        } else if let Some(arr) = models.as_array() {
                            arr.iter()
                                .filter_map(|v| text(v.get("id")).map(|id| (id, v)))
                                .collect()
                        } else {
                            Vec::new()
                        };
                        for (model_id, model) in entries {
                            let full_id = format!("{prov_id}/{model_id}");
                            out.add(
                                Some(full_id.clone()),
                                text(model.get("name")),
                                "native_config",
                                "Command Code 本机配置",
                            );
                            if let Some(item) = out.items.get_mut(&full_id) {
                                let options = effort_choices_from_array(
                                    model
                                        .get("reasoningEfforts")
                                        .or_else(|| model.get("efforts")),
                                );
                                if !options.is_empty() {
                                    item.thinking = Some(crate::NativeReasoningOptions {
                                        model: Some(full_id.clone()),
                                        current: None,
                                        selectable: true,
                                        options,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(doc) = out.read(&root.join("settings.json")) {
        out.selected(doc.get("model"));
        match doc.get("reasoningEffort") {
            Some(Value::String(effort)) if !effort.trim().is_empty() && effort.len() <= 64 => {
                out.thinking = Some(effort.clone());
            }
            Some(Value::Object(map)) => {
                for (model_id, val) in map {
                    if let Some(effort) = text(Some(val)) {
                        if let Some(item) = out.items.get_mut(model_id)
                            && let Some(thinking) = &mut item.thinking
                            && thinking.options.iter().any(|c| c.value == effort)
                        {
                            thinking.current = Some(effort.clone());
                        }
                        if out.default.as_deref() == Some(model_id.as_str()) {
                            out.thinking = Some(effort);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn snow_models(out: &mut Inventory, root: Option<&Path>) {
    let Some(root) = root else {
        return;
    };
    let active_profile = out
        .read(&root.join("active-profile.json"))
        .and_then(|doc| text(doc.get("activeProfile")))
        .filter(|name| !name.is_empty() && !name.contains(['/', '\\', '.']) && name.len() <= 96)
        .unwrap_or_else(|| "default".into());
    let profile_path = root.join("profiles").join(format!("{active_profile}.json"));
    let doc = out
        .read(&profile_path)
        .or_else(|| out.read(&root.join("config.json")));
    let Some(doc) = doc else {
        return;
    };
    let Some(cfg) = doc.get("snowcfg") else {
        return;
    };
    let context_tokens = cfg
        .get("maxContextTokens")
        .and_then(Value::as_u64)
        .filter(|v| (1..=9_007_199_254_740_991).contains(v));
    let output_tokens = cfg
        .get("maxTokens")
        .and_then(Value::as_u64)
        .filter(|v| (1..=9_007_199_254_740_991).contains(v));
    let options = effort_choices_from_array(cfg.get("reasoningEfforts"));
    let default_effort = text(
        cfg.get("reasoningEffort")
            .or_else(|| cfg.get("thinkingLevel")),
    );
    for (field, is_default) in [("advancedModel", true), ("basicModel", false)] {
        if let Some(model_id) = text(cfg.get(field)) {
            out.add(
                Some(model_id.clone()),
                None,
                "native_config",
                "Snow CLI 本机配置",
            );
            if let Some(item) = out.items.get_mut(&model_id) {
                if !options.is_empty() {
                    let current = default_effort
                        .clone()
                        .filter(|lvl| options.iter().any(|c| c.value == *lvl));
                    item.thinking = Some(crate::NativeReasoningOptions {
                        model: Some(model_id.clone()),
                        current,
                        selectable: true,
                        options: options.clone(),
                    });
                }
                if context_tokens.is_some() || output_tokens.is_some() {
                    item.metadata = Some(NativeModelMetadata {
                        source: "native_config",
                        context_tokens,
                        output_tokens,
                        inputs: Vec::new(),
                        tool_call: None,
                        reasoning: (!options.is_empty()).then_some(true),
                    });
                }
            }
            if is_default {
                out.selected(Some(&Value::String(model_id)));
            }
        }
    }
    if let Some(effort) = default_effort {
        out.thinking = Some(effort);
    }
}

fn expand_home(path: &Path, environment: &DiscoveryEnvironment) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(home) = &environment.home {
        if text == "~" {
            return home.clone();
        }
        if let Some(relative) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\")) {
            return home.join(relative);
        }
    }
    path.to_owned()
}

#[cfg(test)]
mod codex_reasoning_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn malformed_duplicate_and_custom_reasoning_levels_are_filtered_in_order() {
        let model = json!({
            "supported_reasoning_levels": [
                "high", "HIGH", null, 7, {"effort": "custom-v1"},
                {"effort": 4}, "", "two words", {"unknown": "low"}, "persistent"
            ],
            "default_reasoning_level": " HIGH "
        });
        let options = codex_reasoning_options(&model, "gpt-test").unwrap();
        assert_eq!(options.current.as_deref(), Some("high"));
        assert!(options.selectable);
        assert_eq!(
            options
                .options
                .iter()
                .map(|option| option.value.as_str())
                .collect::<Vec<_>>(),
            ["high", "custom-v1", "persistent"]
        );
    }

    #[test]
    fn malformed_model_efforts_do_not_reject_the_codex_catalog() {
        let mut inventory = Inventory {
            items: BTreeMap::new(),
            default: None,
            thinking: None,
            controls: None,
            failed: false,
        };
        codex_catalog(
            &mut inventory,
            &json!([
                {"slug":"model-a", "supported_reasoning_levels":[null, {}, "\n"]},
                {"slug":"model-b", "supported_reasoning_levels":["low", {"effort":"xhigh"}]}
            ]),
            "native_cache",
        );
        assert!(!inventory.failed);
        assert_eq!(inventory.items.len(), 2);
        assert!(
            !inventory.items["model-a"]
                .thinking
                .as_ref()
                .unwrap()
                .selectable
        );
        assert_eq!(
            inventory.items["model-b"]
                .thinking
                .as_ref()
                .unwrap()
                .options
                .iter()
                .map(|option| option.value.as_str())
                .collect::<Vec<_>>(),
            ["low", "xhigh"]
        );
    }

    #[test]
    fn configured_codex_effort_is_canonicalized() {
        let mut inventory = Inventory {
            items: BTreeMap::new(),
            default: None,
            thinking: None,
            controls: None,
            failed: false,
        };

        inventory.configured_thinking("codex", Some(&json!(" HIGH ")));

        assert_eq!(inventory.thinking.as_deref(), Some("high"));
    }

    #[test]
    fn malformed_primary_reasoning_levels_fall_back_to_supported_efforts() {
        let model = json!({
            "supported_reasoning_levels": "bad",
            "supportedReasoningEfforts": ["low", "high"],
            "defaultReasoningEffort": "high"
        });

        let options = codex_reasoning_options(&model, "gpt-test").unwrap();

        assert_eq!(options.current.as_deref(), Some("high"));
        assert!(options.selectable);
        assert_eq!(
            options
                .options
                .iter()
                .map(|option| option.value.as_str())
                .collect::<Vec<_>>(),
            ["low", "high"]
        );
    }

    #[test]
    fn grok_models_discovers_visible_entries_default_and_efforts() {
        let dir = std::env::temp_dir().join(format!("prismlab-grok-models-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let grok_home = dir.join("grok");
        std::fs::create_dir_all(&grok_home).unwrap();
        std::fs::write(
            grok_home.join("config.toml"),
            r#"
[models]
default = "prismlab/deepseek-chat"

[model."prismlab/deepseek-chat"]
model = "deepseek-chat"
name = "DeepSeek Chat"
base_url = "https://api.example.com/v1"
api_backend = "chat_completions"
context_window = 131072
reasoning_efforts = ["low", "high"]
default_reasoning_effort = "high"

[model."hidden-model"]
model = "hidden-wire"
hidden = true
"#,
        )
        .unwrap();
        let mut env = DiscoveryEnvironment::default();
        env.variables.insert("GROK_HOME".into(), grok_home);
        let entry = super::super::builtin_catalog()
            .unwrap()
            .get("grok-build")
            .unwrap()
            .clone();
        let choices = native_model_choices(&entry, &env, None, &BTreeMap::new());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            choices.default_model.as_deref(),
            Some("prismlab/deepseek-chat")
        );
        assert_eq!(choices.items.len(), 1);
        let item = &choices.items[0];
        assert_eq!(item.id, "prismlab/deepseek-chat");
        assert_eq!(item.label, "DeepSeek Chat");
        assert_eq!(item.wire_model.as_deref(), Some("deepseek-chat"));
        assert_eq!(
            item.metadata.as_ref().and_then(|m| m.context_tokens),
            Some(131072)
        );
        assert_eq!(
            item.thinking.as_ref().and_then(|t| t.current.as_deref()),
            Some("high")
        );
    }

    #[test]
    fn dsh_models_discovers_providers_default_and_efforts_from_cordis_patch() {
        let dir = std::env::temp_dir().join(format!("prismlab-dsh-models-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let acp_dir = dir.join("dsh").join("profiles").join("acp");
        std::fs::create_dir_all(&acp_dir).unwrap();
        std::fs::write(
            acp_dir.join("cordis.patch.yml"),
            concat!(
                "- id: llm-pi-ai # magpie\n",
                "  name: \"@deepseek-ai/dsh-llm-pi-ai\"\n",
                "  config:\n",
                "    providers:\n",
                "      prismlab:\n",
                "        displayName: PrismLab\n",
                "        apiKeyEnv: PRISMLAB_API_KEY\n",
                "        api: openai-completions\n",
                "        baseURL: https://api.example.com/v1\n",
                "        models:\n",
                "          - id: deepseek-v4\n",
                "            name: DeepSeek V4\n",
                "            contextWindow: 1048576\n",
                "            input: [text, image]\n",
                "            reasoningEfforts:\n",
                "              max: max\n",
                "              low: low\n",
                "- id: agent-default-model\n",
                "  config:\n",
                "    provider: prismlab\n",
                "    model: deepseek-v4\n",
            ),
        )
        .unwrap();
        let mut env = DiscoveryEnvironment::default();
        env.variables.insert("DSH_HOME".into(), dir.join("dsh"));
        let entry = super::super::builtin_catalog()
            .unwrap()
            .get("dsh")
            .unwrap()
            .clone();
        let choices = native_model_choices(&entry, &env, None, &BTreeMap::new());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            choices.default_model.as_deref(),
            Some("prismlab/deepseek-v4")
        );
        assert_eq!(choices.items.len(), 1);
        let item = &choices.items[0];
        assert_eq!(item.id, "prismlab/deepseek-v4");
        assert_eq!(item.label, "DeepSeek V4");
        assert_eq!(item.wire_model.as_deref(), Some("deepseek-v4"));
        assert_eq!(
            item.metadata.as_ref().and_then(|m| m.context_tokens),
            Some(1_048_576)
        );
        assert_eq!(
            item.thinking
                .as_ref()
                .unwrap()
                .options
                .iter()
                .map(|o| o.value.as_str())
                .collect::<Vec<_>>(),
            ["low", "max"]
        );
    }

    #[test]
    fn claude_dotted_capabilities_catalog_and_universal_ultracode() {
        let dir = std::env::temp_dir().join(format!("prismlab-claude-caps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let catalog_dir = dir.join("cache").join("model-catalog");
        std::fs::create_dir_all(&catalog_dir).unwrap();
        std::fs::write(
            dir.join("settings.json"),
            r#"{
                "model": "auto/deepseek-v4.1-flash[1m]",
                "availableModels": ["auto/deepseek-v4.1-flash[1m]", "custom/llama-4", "claude-opus-4-8[1m]"],
                "env": {
                    "CLAUDE_CODE_MODEL_CAPABILITIES": "auto/deepseek-v4.1-flash=effort,xhigh_effort,max_effort,fast_mode"
                }
            }"#,
        )
        .unwrap();
        std::fs::write(
            catalog_dir.join("live-cc.json"),
            r#"{
                "version": 2,
                "fetchedAt": 1765000000000,
                "catalog": {
                    "surface": "cc",
                    "config": {
                        "models": [
                            {
                                "id": "custom/llama-4",
                                "name": "Llama 4",
                                "runtime": {
                                    "max_input_tokens": 512000,
                                    "max_output_tokens": 16384,
                                    "effort_levels": ["low", "high", "max"],
                                    "fast_mode": true,
                                    "capabilities": ["mm_images"]
                                }
                            }
                        ]
                    }
                }
            }"#,
        )
        .unwrap();

        let mut env = DiscoveryEnvironment::default();
        env.variables
            .insert("CLAUDE_CONFIG_DIR".into(), dir.clone());
        let entry = super::super::builtin_catalog()
            .unwrap()
            .get("claude")
            .unwrap()
            .clone();
        assert!(claude_is_modern(None));
        assert!(claude_is_modern(Some("2.1.284")));
        assert!(claude_is_modern(Some("2.1.329 (Claude Code)")));
        assert!(!claude_is_modern(Some("2.1.87 (Claude Code)")));

        let choices = native_model_choices(&entry, &env, None, &BTreeMap::new());
        let deepseek = choices
            .items
            .iter()
            .find(|item| item.id == "auto/deepseek-v4.1-flash[1m]")
            .expect("deepseek item");
        assert_eq!(
            deepseek
                .controls
                .as_ref()
                .and_then(|c| c.fast_mode_supported),
            Some(true)
        );
        assert_eq!(
            deepseek
                .controls
                .as_ref()
                .and_then(|c| c.ultracode_supported),
            Some(true)
        );
        assert!(
            deepseek
                .thinking
                .as_ref()
                .unwrap()
                .options
                .iter()
                .any(|opt| opt.value == "max")
        );
        let llama = choices
            .items
            .iter()
            .find(|item| item.id == "custom/llama-4")
            .expect("llama item");
        assert_eq!(
            llama.controls.as_ref().and_then(|c| c.ultracode_supported),
            Some(true)
        );
        assert_eq!(
            llama.controls.as_ref().and_then(|c| c.fast_mode_supported),
            Some(true)
        );
        assert_eq!(
            llama
                .thinking
                .as_ref()
                .unwrap()
                .options
                .iter()
                .map(|o| o.value.as_str())
                .collect::<Vec<_>>(),
            ["low", "high", "max"]
        );
        let opus_1m = choices
            .items
            .iter()
            .find(|item| item.id == "claude-opus-4-8[1m]")
            .expect("opus item");
        assert_eq!(
            opus_1m
                .controls
                .as_ref()
                .and_then(|c| c.fast_mode_supported),
            Some(true)
        );
        assert_eq!(
            opus_1m
                .controls
                .as_ref()
                .and_then(|c| c.ultracode_supported),
            Some(true)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn antigravity_omp_and_local_config_readers_surface_models_and_efforts() {
        let dir =
            std::env::temp_dir().join(format!("prismlab-local-readers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".hermes")).unwrap();
        std::fs::write(
            dir.join(".hermes/config.yaml"),
            "model:\n  default: deepseek/deepseek-v4\n  provider: relay\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join(".vibe")).unwrap();
        std::fs::write(
            dir.join(".vibe/config.toml"),
            "active_model = \"devstral-2\"\n[[models]]\nname = \"devstral-2\"\nalias = \"Devstral 2\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join(".config/mimocode")).unwrap();
        std::fs::write(
            dir.join(".config/mimocode/mimocode.json"),
            r#"{"model":"p/mimo-v2","provider":{"p":{"models":{"mimo-v2":{"name":"MiMo V2","variants":{"low":{},"high":{}}}}}}}"#,
        )
        .unwrap();
        std::fs::create_dir_all(dir.join(".omp/agent")).unwrap();
        std::fs::write(
            dir.join(".omp/agent/models.yml"),
            "providers:\n  p:\n    models:\n      - id: m1\n        name: M1\n        thinking:\n          mode: effort\n          efforts: [low, high, max]\n",
        )
        .unwrap();
        std::fs::write(
            dir.join(".omp/agent/config.yml"),
            "defaultThinkingLevel: off\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join(".gemini/antigravity-cli")).unwrap();
        std::fs::write(
            dir.join(".gemini/antigravity-cli/settings.json"),
            r#"{"customModelsConfig":{"customModels":[{"modelName":"gemini-3-pro","displayName":"Gemini 3 Pro"}]}}"#,
        )
        .unwrap();

        let env = DiscoveryEnvironment {
            home: Some(dir.clone()),
            ..DiscoveryEnvironment::default()
        };
        let catalog = super::super::builtin_catalog().unwrap();

        let hermes =
            native_model_choices(catalog.get("hermes").unwrap(), &env, None, &BTreeMap::new());
        assert_eq!(
            hermes.default_model.as_deref(),
            Some("deepseek/deepseek-v4")
        );

        let mistral = native_model_choices(
            catalog.get("mistral").unwrap(),
            &env,
            None,
            &BTreeMap::new(),
        );
        assert_eq!(mistral.default_model.as_deref(), Some("devstral-2"));

        let mimocode = native_model_choices(
            catalog.get("mimocode").unwrap(),
            &env,
            None,
            &BTreeMap::new(),
        );
        assert_eq!(mimocode.default_model.as_deref(), Some("p/mimo-v2"));
        let mut mimo_efforts = mimocode.items[0]
            .thinking
            .as_ref()
            .unwrap()
            .options
            .iter()
            .map(|o| o.value.as_str())
            .collect::<Vec<_>>();
        mimo_efforts.sort();
        assert_eq!(mimo_efforts, ["high", "low"]);

        let omp = native_model_choices(catalog.get("omp").unwrap(), &env, None, &BTreeMap::new());
        let omp_options = omp.items[0].thinking.as_ref().unwrap();
        assert_eq!(omp_options.current.as_deref(), Some("off"));
        assert!(omp_options.options.iter().any(|o| o.value == "off"));
        assert!(omp_options.options.iter().any(|o| o.value == "auto"));
        assert!(omp_options.options.iter().any(|o| o.value == "max"));

        let agy = native_model_choices(
            catalog.get("antigravity").unwrap(),
            &env,
            None,
            &BTreeMap::new(),
        );
        if let Some(agy_thinking) = agy.items.first().and_then(|i| i.thinking.as_ref()) {
            assert_eq!(
                agy_thinking
                    .options
                    .iter()
                    .map(|o| o.value.as_str())
                    .collect::<Vec<_>>(),
                ["low", "medium", "high", "xhigh", "max"]
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
