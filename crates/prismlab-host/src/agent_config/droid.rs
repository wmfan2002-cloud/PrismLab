//! Droid's native selection identities are distinct from upstream model IDs.
//! Format evidence: installed Droid 0.245.0 and CFG4's official/source contracts.

use super::{
    AgentConfigError, ConfigRuntime, DiscoveryEnvironment, io, native_edit::NativeDocument,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

pub fn droid_config_path(environment: &DiscoveryEnvironment) -> Option<PathBuf> {
    let root = environment
        .variables
        .get("FACTORY_HOME_OVERRIDE")
        .filter(|path| !path.as_os_str().is_empty())
        .or(environment.home.as_ref())?;
    // Preserve relative overrides: the trusted writer rejects them instead of
    // silently writing to a different home than the native launcher would use.
    Some(root.join(".factory/settings.json"))
}

pub(super) struct DroidModel {
    pub id: String,
    pub provider: String,
    pub value: Value,
}

fn js_whitespace(value: char) -> bool {
    matches!(value, '\u{0009}'..='\u{000d}' | ' ' | '\u{00a0}' | '\u{1680}'
        | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}'
        | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

/// The native compatibility reader filters before counting. Every accepted
/// entry contributes, even with an explicit ID or partially invalid metadata.
pub(super) fn models(doc: &NativeDocument) -> Result<Vec<DroidModel>, AgentConfigError> {
    let Some(field) = doc.field(&["customModels".into()])? else {
        return Ok(Vec::new());
    };
    let entries = field
        .value
        .as_array()
        .ok_or(AgentConfigError::InvalidNativeConfiguration)?;
    let mut counts = BTreeMap::<String, usize>::new();
    let mut models = Vec::new();
    for value in entries {
        let (Some(model), Some(provider)) = (
            value.get("model").and_then(Value::as_str),
            value.get("provider").and_then(Value::as_str),
        ) else {
            continue;
        };
        let provider = provider.to_lowercase().replace('_', "-");
        if !matches!(
            provider.as_str(),
            "anthropic" | "openai" | "generic-chat-completion-api" | "bedrock-converse"
        ) || (!value.get("baseUrl").is_some_and(Value::is_string)
            && !value.get("bedrock").is_some_and(Value::is_object))
            || matches!(
                value.get("apiKey").and_then(Value::as_str),
                Some("YOUR_OPENAI_API_KEY" | "YOUR_API_KEY")
            )
        {
            continue;
        }
        let label = value
            .get("displayName")
            .and_then(Value::as_str)
            .unwrap_or(model);
        let slug = label
            .trim_matches(js_whitespace)
            .split(js_whitespace)
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("-");
        let count = counts.entry(slug.clone()).or_default();
        let id = match value.get("id") {
            Some(Value::String(id)) => id.clone(),
            _ => format!("custom:{slug}-{count}"),
        };
        *count += 1;
        models.push(DroidModel {
            id,
            provider,
            value: value.clone(),
        });
    }
    Ok(models)
}

pub(super) fn default_model(doc: &NativeDocument) -> Result<Option<String>, AgentConfigError> {
    let nested = doc.field(&["sessionDefaultSettings".into()])?;
    if let Some(value) = nested.as_ref().and_then(|field| field.value.get("model")) {
        return value
            .as_str()
            .map(|model| Some(model.to_owned()))
            .ok_or(AgentConfigError::InvalidNativeConfiguration);
    }
    let old = doc.field(&["model".into()])?;
    Ok(old.and_then(|field| field.value.as_str().map(str::to_owned)))
}

/// Readable local layers, from lowest to highest session-default precedence.
/// Remote organization/plugin/dynamic definitions are deliberately not guessed.
pub(super) fn settings_layers(
    environment: &DiscoveryEnvironment,
    workspace: Option<&Path>,
) -> Result<Vec<PathBuf>, AgentConfigError> {
    let mut roots = Vec::new();
    if let Some(user) =
        droid_config_path(environment).and_then(|path| path.parent().map(Path::to_owned))
    {
        roots.push(user);
    }
    if let Some(workspace) = workspace {
        let mut ancestors = Vec::new();
        let mut git_root = None;
        for directory in workspace.ancestors() {
            ancestors.push(directory);
            if directory.join(".git").try_exists()? {
                git_root = Some(directory);
                break;
            }
        }
        if git_root.is_some() {
            roots.extend(
                ancestors
                    .into_iter()
                    .rev()
                    .map(|directory| directory.join(".factory")),
            );
        } else {
            roots.push(workspace.join(".factory"));
        }
    }
    let mut paths = Vec::new();
    for root in roots {
        for name in ["settings.json", "settings.local.json"] {
            let path = root.join(name);
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    if let Some(runtime) = environment
        .variables
        .get("FACTORY_RUNTIME_SETTINGS_PATH")
        .filter(|path| !path.as_os_str().is_empty())
    {
        let path = if runtime.is_absolute() {
            runtime.clone()
        } else {
            workspace.ok_or(AgentConfigError::UnsafePath)?.join(runtime)
        };
        paths.push(path);
    }
    Ok(paths)
}

/// A visible higher layer may replace the default, the selected custom model,
/// or its environment/policy. Unknown/unreadable layers cannot prove adoption.
pub fn droid_project_override(environment: &DiscoveryEnvironment, workspace: &Path) -> bool {
    let Ok(layers) = settings_layers(environment, Some(workspace)) else {
        return true;
    };
    let target = droid_config_path(environment);
    layers
        .into_iter()
        .filter(|path| Some(path) != target.as_ref())
        .any(|path| {
            let bytes = match io::read(&path) {
                Ok(None) => return false,
                Ok(Some(bytes)) => bytes,
                Err(_) => return true,
            };
            let Ok(doc) = NativeDocument::parse(ConfigRuntime::Droid, Some(&bytes)) else {
                return true;
            };
            if default_model(&doc).map_or(true, |model| model.is_some()) {
                return true;
            }
            ["customModels", "env", "modelPolicy"].iter().any(|name| {
                doc.field(&[(*name).into()]).map_or(true, |field| {
                    field.is_some_and(|field| match &field.value {
                        Value::Null => false,
                        Value::Array(items) => !items.is_empty(),
                        Value::Object(items) => !items.is_empty(),
                        _ => true,
                    })
                })
            })
        })
}

pub(super) fn key_expression(value: &str) -> bool {
    value.split("${").skip(1).any(|part| {
        let Some((name, _)) = part.split_once('}') else {
            return false;
        };
        let mut bytes = name.bytes();
        bytes
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    })
}
