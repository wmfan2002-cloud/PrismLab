//! Public project selection for a model-readiness check in an isolated cwd.
//! Only model/thought/provider choices and public endpoints are projected.
//! Credentials, helpers, headers and account stores are never extracted.

use super::{NativeLaunchParts, NativeProfileError, NativeRuntime, login};
use serde_json::Value;
use std::{collections::BTreeMap, ffi::OsString, fmt, path::Path};

pub struct ReadinessProjectConfiguration {
    pub runtime: &'static str,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub model_provider: Option<String>,
    /// False means the scratch check cannot reproduce project selection;
    /// the caller returns Unknown instead of recording a model failure.
    pub complete: bool,
    pub project_overrides: bool,
    pub notices: Vec<&'static str>,
    environment: BTreeMap<String, String>,
}

impl fmt::Debug for ReadinessProjectConfiguration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadinessProjectConfiguration")
            .field("runtime", &self.runtime)
            .field("complete", &self.complete)
            .field("project_overrides", &self.project_overrides)
            .field("notices", &self.notices)
            .finish_non_exhaustive()
    }
}

impl ReadinessProjectConfiguration {
    fn empty(runtime: &'static str) -> Self {
        Self {
            runtime,
            model: None,
            reasoning_effort: None,
            model_provider: None,
            complete: true,
            project_overrides: false,
            notices: Vec::new(),
            environment: BTreeMap::new(),
        }
    }

    fn unavailable(&mut self, code: &'static str) {
        self.complete = false;
        if !self.notices.contains(&code) {
            self.notices.push(code);
        }
    }

    /// Run-scoped native arguments/environment only; no file is written.
    /// Pi callers use model/reasoning_effort on their existing catalog launch
    /// request. Catalog ACP overlays without a safe native carrier stay Unknown.
    pub fn apply_native_parts(
        &self,
        parts: &mut NativeLaunchParts,
    ) -> Result<(), NativeProfileError> {
        if !self.complete
            || (self.runtime == "claude") != (parts.runtime == NativeRuntime::Claude)
            || !matches!(self.runtime, "claude" | "codex")
        {
            return Err(NativeProfileError::InvalidConfiguration);
        }
        match parts.runtime {
            NativeRuntime::Claude => {
                for (flag, value) in [
                    ("--model", &self.model),
                    ("--effort", &self.reasoning_effort),
                ] {
                    if let Some(value) = value {
                        set_flag(&mut parts.args, flag, value);
                    }
                }
                for (name, value) in &self.environment {
                    parts.env.retain(|(key, _)| key != name.as_str());
                    parts.env.push((name.into(), value.into()));
                }
            }
            NativeRuntime::Codex => {
                if parts.args.last().is_none_or(|arg| arg != "app-server") {
                    return Err(NativeProfileError::InvalidConfiguration);
                }
                for (key, value) in [
                    ("model", &self.model),
                    ("effort", &self.reasoning_effort),
                    ("modelProvider", &self.model_provider),
                ] {
                    if let Some(value) = value {
                        parts
                            .codex_thread_options
                            .insert(key.into(), Value::String(value.clone()));
                    }
                }
            }
        }
        Ok(())
    }
}

fn set_flag(args: &mut Vec<OsString>, flag: &str, value: &str) {
    let prefix = format!("{flag}=");
    let mut replacement = Vec::with_capacity(args.len() + 2);
    let mut previous = std::mem::take(args).into_iter();
    while let Some(arg) = previous.next() {
        if arg == flag {
            previous.next();
        } else if !arg.to_str().is_some_and(|arg| arg.starts_with(&prefix)) {
            replacement.push(arg);
        }
    }
    replacement.extend([flag.into(), value.into()]);
    *args = replacement;
}

fn text(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|text| {
            crate::valid_model(text)
                && !text.contains('@')
                && !["sk-", "ghp_", "github_pat_", "xoxb-"]
                    .iter()
                    .any(|prefix| text.contains(prefix))
        })
        .map(str::to_owned)
}

fn public_endpoint(value: &Value) -> Option<String> {
    let endpoint = value.as_str()?;
    let validation = endpoint
        .strip_prefix("http://")
        .map(|rest| format!("https://{rest}"));
    crate::agent_config::validation::endpoint_host(
        validation.as_deref().unwrap_or(endpoint),
        false,
    )
    .ok()?;
    if ["sk-", "ghp_", "github_pat_", "xoxb-"]
        .iter()
        .any(|prefix| endpoint.contains(prefix))
    {
        return None;
    }
    Some(endpoint.to_owned())
}

fn project_json(out: &mut ReadinessProjectConfiguration, path: &Path) -> Option<Value> {
    match login::try_read_settings_json(path) {
        Ok(Some(value)) => {
            out.project_overrides = true;
            Some(value)
        }
        Ok(None) => None,
        Err(()) => {
            out.unavailable("project_configuration_unreadable");
            None
        }
    }
}

fn codex_trust_keys(path: &Path) -> Vec<String> {
    let normalize = |path: &Path| {
        let text = path.to_string_lossy();
        #[cfg(windows)]
        {
            let text = if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
                format!(r"\\{unc}")
            } else {
                text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
            };
            text.to_ascii_lowercase()
        }
        #[cfg(not(windows))]
        text.into_owned()
    };
    let mut keys = path
        .canonicalize()
        .ok()
        .as_deref()
        .map(normalize)
        .into_iter()
        .collect::<Vec<_>>();
    let original = normalize(path);
    if !keys.contains(&original) {
        keys.push(original);
    }
    keys
}

fn codex_project_trusted(global: Option<&toml::Value>, folder: &Path, root: &Path) -> bool {
    let Some(projects) = global
        .and_then(|global| global.get("projects"))
        .and_then(toml::Value::as_table)
    else {
        return false;
    };
    for key in codex_trust_keys(folder)
        .into_iter()
        .chain(codex_trust_keys(root))
    {
        let project = projects.get(&key).or_else(|| {
            #[cfg(windows)]
            {
                projects
                    .iter()
                    .find(|(path, _)| path.eq_ignore_ascii_case(&key))
                    .map(|(_, project)| project)
            }
            #[cfg(not(windows))]
            {
                None
            }
        });
        if let Some(level) = project
            .and_then(|project| project.get("trust_level"))
            .and_then(toml::Value::as_str)
        {
            return level == "trusted";
        }
    }
    false
}

pub(super) fn codex_system_selection_requires_native_confirmation() -> bool {
    // System/managed layers can alter root markers and project trust. Their
    // effective merge belongs to Codex, not this public user-file projection.
    #[cfg(windows)]
    let root = std::env::var_os("ProgramData")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| r"C:\ProgramData".into())
        .join("OpenAI/Codex");
    #[cfg(not(windows))]
    let root = std::path::PathBuf::from("/etc/codex");
    ["config.toml", "managed_config.toml"].iter().any(|file| {
        match std::fs::metadata(root.join(file)) {
            Ok(_) => true,
            Err(error) => error.kind() != std::io::ErrorKind::NotFound,
        }
    })
}

/// `native_config_root` is the same ordinary/private root this instance reads,
/// supplied by the trusted factory. Explicit instance selections win over
/// project defaults. This function starts no process and reads no auth store.
pub fn readiness_project_configuration(
    runtime: &str,
    workspace: &Path,
    native_config_root: Option<&Path>,
    explicit_model: Option<&str>,
    explicit_effort: Option<&str>,
) -> ReadinessProjectConfiguration {
    let runtime = match runtime {
        "claude" => "claude",
        "codex" => "codex",
        "pi" => "pi",
        "opencode" => "opencode",
        "qwen" => "qwen",
        "codebuddy" => "codebuddy",
        "copilot" => "copilot",
        "droid" => "droid",
        "kimi" => "kimi",
        _ => "catalog",
    };
    let mut out = ReadinessProjectConfiguration::empty(runtime);
    if !workspace.is_absolute() {
        out.unavailable("project_configuration_unreadable");
        return out;
    }
    match runtime {
        "claude" => {
            for path in [
                workspace.join(".claude/settings.json"),
                workspace.join(".claude/settings.local.json"),
            ] {
                let Some(settings) = project_json(&mut out, &path) else {
                    continue;
                };
                if settings.get("apiKeyHelper").is_some() {
                    out.unavailable("project_credentials_not_projected");
                }
                if explicit_model.is_none() && settings.get("model").is_some() {
                    out.model = text(&settings["model"]);
                    if out.model.is_none() {
                        out.unavailable("project_model_selection_not_projected");
                    }
                }
                if explicit_effort.is_none() && settings.get("effortLevel").is_some() {
                    out.reasoning_effort = text(&settings["effortLevel"]).filter(|effort| {
                        prismlab_runtime::reasoning::valid_reasoning_effort("claude", Some(effort))
                    });
                    if out.reasoning_effort.is_none() {
                        out.unavailable("project_thinking_selection_not_projected");
                    }
                }
                for (name, value) in settings["env"].as_object().into_iter().flatten() {
                    if matches!(
                        name.as_str(),
                        "ANTHROPIC_API_KEY"
                            | "ANTHROPIC_AUTH_TOKEN"
                            | "CLAUDE_CODE_USE_BEDROCK"
                            | "CLAUDE_CODE_USE_VERTEX"
                            | "CLAUDE_CODE_USE_FOUNDRY"
                    ) || name.starts_with("AWS_")
                        || name.starts_with("GOOGLE_")
                    {
                        out.unavailable("project_credentials_not_projected");
                    }
                    let public = match name.as_str() {
                        "ANTHROPIC_BASE_URL" => public_endpoint(value),
                        "ANTHROPIC_MODEL"
                        | "ANTHROPIC_DEFAULT_SONNET_MODEL"
                        | "ANTHROPIC_DEFAULT_OPUS_MODEL"
                        | "ANTHROPIC_DEFAULT_HAIKU_MODEL" => text(value),
                        _ => continue,
                    };
                    match public {
                        Some(value) => {
                            out.environment.insert(name.clone(), value);
                        }
                        None => out.unavailable("project_selection_not_projected"),
                    }
                }
                if explicit_effort.is_none() && settings.get("modelSettings").is_some() {
                    out.unavailable("project_thinking_selection_not_projected");
                }
            }
        }
        "codex" => {
            let global = native_config_root.and_then(|root| {
                match login::project_toml(&root.join("config.toml")) {
                    Ok(value) => value,
                    Err(()) => {
                        out.unavailable("native_configuration_unreadable");
                        None
                    }
                }
            });
            let markers = global
                .as_ref()
                .and_then(|value| value.get("project_root_markers"))
                .and_then(toml::Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(toml::Value::as_str)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_else(|| vec![".git"]);
            let root = workspace
                .ancestors()
                .take(64)
                .find(|folder| {
                    markers.iter().any(|marker| {
                        !marker.is_empty()
                            && folder.join(marker).exists()
                            && (*marker != ".git"
                                || !folder.join(marker).is_dir()
                                || folder.join(".git/HEAD").exists())
                    })
                })
                .unwrap_or(workspace);
            let folders = workspace
                .ancestors()
                .take_while(|folder| folder.starts_with(root))
                .collect::<Vec<_>>();
            let trust_uncertain = codex_system_selection_requires_native_confirmation()
                || root.join(".git").is_file();
            for folder in folders.into_iter().rev() {
                if native_config_root.is_some_and(|native_root| {
                    folder
                        .join(".codex")
                        .canonicalize()
                        .ok()
                        .zip(native_root.canonicalize().ok())
                        .is_some_and(|(left, right)| left == right)
                }) {
                    continue;
                }
                let trusted =
                    !trust_uncertain && codex_project_trusted(global.as_ref(), folder, root);
                let doc = match login::project_toml(&folder.join(".codex/config.toml")) {
                    Ok(Some(doc)) => doc,
                    Ok(None) => continue,
                    Err(()) => {
                        out.unavailable(if trusted {
                            "project_configuration_unreadable"
                        } else {
                            "project_trust_requires_native_confirmation"
                        });
                        continue;
                    }
                };
                out.project_overrides = true;
                let doc = serde_json::to_value(doc).unwrap_or(Value::Null);
                // The audited native loader drops project provider/profile
                // routing. This function has no native version/layer receipt,
                // so these declarations require native confirmation rather
                // than being promoted to process-level CLI overrides.
                if [
                    "model_provider",
                    "model_providers",
                    "profile",
                    "profiles",
                    "openai_base_url",
                    "chatgpt_base_url",
                ]
                .iter()
                .any(|key| doc.get(*key).is_some())
                {
                    out.unavailable("project_connection_requires_native_confirmation");
                }
                let selection = explicit_model.is_none() && doc.get("model").is_some()
                    || explicit_effort.is_none() && doc.get("model_reasoning_effort").is_some();
                if !trusted {
                    if selection {
                        out.unavailable("project_trust_requires_native_confirmation");
                    }
                    continue;
                }
                // A user-file trust entry cannot establish this installed
                // version's effective managed/remote project layer. Explicit
                // instance choices remain testable; inherited project choices
                // wait for a native effective-configuration receipt.
                if selection {
                    out.unavailable("project_selection_requires_native_confirmation");
                }
            }
        }
        "pi" => {
            if let Some(settings) = project_json(&mut out, &workspace.join(".pi/settings.json")) {
                if explicit_model.is_none()
                    && (settings.get("defaultModel").is_some()
                        || settings.get("defaultProvider").is_some())
                {
                    let global = native_config_root.and_then(|root| {
                        login::try_read_settings_json(&root.join("settings.json"))
                            .ok()
                            .flatten()
                    });
                    let provider = text(
                        settings
                            .get("defaultProvider")
                            .or_else(|| global.as_ref().and_then(|doc| doc.get("defaultProvider")))
                            .unwrap_or(&Value::Null),
                    );
                    let model = text(
                        settings
                            .get("defaultModel")
                            .or_else(|| global.as_ref().and_then(|doc| doc.get("defaultModel")))
                            .unwrap_or(&Value::Null),
                    );
                    out.model = provider
                        .zip(model)
                        .map(|(provider, model)| format!("{provider}/{model}"));
                    if out.model.is_none() {
                        out.unavailable("project_model_selection_not_projected");
                    }
                }
                if explicit_effort.is_none() && settings.get("defaultThinkingLevel").is_some() {
                    out.reasoning_effort =
                        text(&settings["defaultThinkingLevel"]).filter(|effort| {
                            prismlab_runtime::reasoning::valid_reasoning_effort("pi", Some(effort))
                        });
                    if out.reasoning_effort.is_none() {
                        out.unavailable("project_thinking_selection_not_projected");
                    }
                }
                if ["env", "apiKey", "providers", "apiKeyHelper"]
                    .iter()
                    .any(|key| settings.get(*key).is_some())
                {
                    out.unavailable("project_credentials_not_projected");
                }
            }
        }
        _ => {
            // No public, reviewed project-config carrier exists for these ACP
            // recipes. If a conventional project layer exists, do not test a
            // different setup and report it healthy or broken.
            let files: &[&str] = match runtime {
                "opencode" => &[
                    "opencode.json",
                    "opencode.jsonc",
                    ".opencode/opencode.json",
                    ".opencode/opencode.jsonc",
                ],
                "qwen" => &[".qwen/settings.json"],
                "codebuddy" => &[".codebuddy/settings.json"],
                "copilot" => &[".copilot/settings.json", ".copilot/providers.json"],
                "droid" => &[".factory/settings.json", ".factory/settings.local.json"],
                _ => &[],
            };
            for file in files {
                if workspace.join(file).exists() {
                    out.project_overrides = true;
                    out.unavailable("project_configuration_not_projected");
                }
            }
        }
    }
    out
}
