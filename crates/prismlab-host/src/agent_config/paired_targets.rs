//! Ordinary native target paths shared by writes, model discovery and attribution.

use super::{ConfigRuntime, DiscoveryEnvironment, io};
use serde_json::Value;
use std::path::{Path, PathBuf};

fn variable(environment: &DiscoveryEnvironment, name: &str, trim: bool) -> Option<PathBuf> {
    let value = environment.variables.get(name)?;
    let text = value.to_str()?;
    if text.trim().is_empty() {
        None
    } else {
        Some(if trim {
            PathBuf::from(text.trim())
        } else {
            value.clone()
        })
    }
}

/// Relative overrides stay relative and will be refused by the trusted file
/// boundary instead of quietly targeting the default directory.
pub fn paired_config_paths(
    runtime: ConfigRuntime,
    environment: &DiscoveryEnvironment,
) -> Option<(PathBuf, PathBuf)> {
    let home = environment.home.as_ref()?;
    match runtime {
        ConfigRuntime::Codebuddy => {
            let primary = variable(environment, "CODEBUDDY_CONFIG_DIR", false)
                .unwrap_or_else(|| home.join(".codebuddy"));
            let secondary = variable(environment, "WORKBUDDY_CONFIG_DIR", true)
                .or_else(|| variable(environment, "CODEBUDDY_CONFIG_DIR", true))
                .unwrap_or_else(|| home.join(".codebuddy"));
            Some((primary.join("settings.json"), secondary.join("models.json")))
        }
        ConfigRuntime::Copilot => {
            let primary = variable(environment, "COPILOT_HOME", false)
                .unwrap_or_else(|| home.join(".copilot"));
            let secondary = variable(environment, "COPILOT_PROVIDERS_CONFIG", true)
                .unwrap_or_else(|| primary.join("providers.json"));
            Some((primary.join("settings.json"), secondary))
        }
        ConfigRuntime::Dsh => {
            let dsh_home =
                variable(environment, "DSH_HOME", false).unwrap_or_else(|| home.join(".dsh"));
            Some((
                dsh_home
                    .join("profiles")
                    .join("acp")
                    .join("cordis.patch.yml"),
                dsh_home.join(".credentials.yaml"),
            ))
        }
        _ => None,
    }
}

pub fn codebuddy_project_settings(environment: &DiscoveryEnvironment, workspace: &Path) -> PathBuf {
    variable(environment, "CODEBUDDY_PROJECT_CONFIG_DIR", true)
        .map(|path| {
            if path.is_absolute() {
                path
            } else {
                workspace.join(path)
            }
        })
        .unwrap_or_else(|| workspace.join(".codebuddy"))
}

/// Repackaged CodeBuddy products may redirect configuration through their
/// customization. Until that contract is known, do not attribute ordinary paths.
pub fn codebuddy_custom_layout(executable: &Path) -> bool {
    executable.ancestors().skip(1).take(3).any(|directory| {
        match io::read(&directory.join("customization.json")) {
            Ok(None) => false,
            Ok(Some(_)) | Err(_) => true,
        }
    })
}

fn has_override(path: &Path, fields: &[&str], strict: bool) -> bool {
    match io::read(path) {
        Ok(None) => false,
        Ok(Some(bytes)) => {
            let value = if strict {
                serde_json::from_slice::<Value>(&bytes).ok()
            } else {
                std::str::from_utf8(&bytes)
                    .ok()
                    .and_then(|text| {
                        jsonc_parser::cst::CstRootNode::parse(
                            text.trim_start_matches('\u{feff}'),
                            &jsonc_parser::ParseOptions::default(),
                        )
                        .ok()
                    })
                    .and_then(|root| root.to_serde_value())
            };
            value.is_none_or(|value| {
                value.is_array() && value.as_array().is_some_and(|items| !items.is_empty())
                    || !value.is_object() && !value.is_array()
                    || fields
                        .iter()
                        .any(|field| value.get(field).is_some_and(|value| !value.is_null()))
            })
        }
        Err(_) => true,
    }
}

/// Conservative attribution: project overrides remain the Agent's own source,
/// and unreadable files never turn into proof of using the user-level channel.
pub fn paired_project_override(
    runtime: ConfigRuntime,
    environment: &DiscoveryEnvironment,
    workspace: &Path,
) -> bool {
    match runtime {
        ConfigRuntime::Codebuddy => {
            if variable(environment, "CODEBUDDY_MODEL", false).is_some()
                || variable(environment, "CODEBUDDY_DISABLE_CUSTOM_MODELS_FILE", false)
                    .is_some_and(|value| value == Path::new("1"))
            {
                return true;
            }
            let project = codebuddy_project_settings(environment, workspace);
            ["settings.json", "settings.local.json"]
                .iter()
                .any(|name| has_override(&project.join(name), &["model", "env"], false))
                || has_override(
                    &workspace.join(".codebuddy/models.json"),
                    &["models", "availableModels"],
                    true,
                )
        }
        ConfigRuntime::Copilot => ["settings.json", "settings.local.json"].iter().any(|name| {
            has_override(
                &workspace.join(".github/copilot").join(name),
                &["model"],
                false,
            )
        }),
        _ => false,
    }
}
