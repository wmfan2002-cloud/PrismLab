//! Process-only overlays after launch authorization. Inherited configuration
//! never becomes part of a launch plan, confirmation snapshot or diagnostic.

use std::{
    ffi::{OsStr, OsString},
    io::Read,
    path::PathBuf,
    time::Duration,
};

use jsonc_parser::{ParseOptions, cst::CstRootNode};
use serde_json::{Map, Value};

use crate::{ChannelError, ChannelRuntime, agent_config::AntigravityAuthMode};

const OPENCODE_CONFIG: &str = "OPENCODE_CONFIG_CONTENT";
const MAGPIE_SETTINGS_MAX_BYTES: u64 = 2 * 1024 * 1024;
const MAGPIE_ENV_TIMEOUT: Duration = Duration::from_secs(8);

pub(super) fn prepare(
    runtime: &ChannelRuntime,
    overrides: &[(OsString, OsString)],
    mut inherited: impl FnMut(&OsStr) -> Option<OsString>,
) -> Result<Vec<(OsString, OsString)>, ChannelError> {
    let mut prepared: Vec<_> = overrides
        .iter()
        .map(|(name, value)| {
            let value = match runtime {
                ChannelRuntime::Acp(acp)
                    if acp.opencode_permission_overlay && name == OPENCODE_CONFIG =>
                {
                    opencode_permissions(value, inherited(name).as_deref(), &acp.disabled_mcp)?
                }
                _ => value.clone(),
            };
            Ok((name.clone(), value))
        })
        .collect::<Result<_, ChannelError>>()?;
    if matches!(runtime, ChannelRuntime::Acp(acp) if acp.agent == "amp" || acp.amp_session_options)
    {
        // amp-acp 0.13.0 only resolves its bundled @ampcode/cli binary in
        // the SDK entry path. Preserve an explicit CLI path / native PATH
        // installation; otherwise let that native resolver find the bundle.
        let transport = amp_transport(&prepared, &mut inherited);
        // amp-acp 0.12.0 treats *any* nonempty value, including "0", as
        // permission to continue a terminal's latest thread. Empty must win
        // over inherited values and caller-supplied overrides for this adapter.
        for (name, value) in [
            ("AMP_ACP_CONTINUE_LATEST", ""),
            ("AMP_ACP_TRANSPORT", transport),
        ] {
            prepared.retain(|(key, _)| !environment_name_eq(key, name));
            prepared.push((name.into(), value.into()));
        }
    }
    if matches!(runtime, ChannelRuntime::Acp(acp) if acp.agent == "droid") {
        // Gugu's Droid ACP launcher uses these native process-only switches
        // to keep an update from replacing the protocol process mid-startup.
        for (name, value) in [
            ("DROID_DISABLE_AUTO_UPDATE", "true"),
            ("FACTORY_DROID_AUTO_UPDATE_ENABLED", "false"),
        ] {
            prepared.retain(|(key, _)| !environment_name_eq(key, name));
            prepared.push((name.into(), value.into()));
        }
    }
    if let ChannelRuntime::Acp(acp) = runtime
        && acp.agent == "grok-build"
    {
        // Grok Build's harness compatibility layer auto-imports Claude/Cursor
        // hooks (which run synchronously without `async` support and wait on
        // folder trust) and polls remote model catalogs for ~75s when running
        // BYOK custom models without `auth.json`. Disable both process-locally,
        // and opt out of foreign Claude/Cursor/Codex MCP auto-import when Lab
        // on-demand MCP loading is active so broken external MCP servers cannot
        // starve `prismlab-bridge` or stall `search_tool`.
        for (name, value) in [
            ("GROK_CLAUDE_HOOKS_ENABLED", "0"),
            ("GROK_CURSOR_HOOKS_ENABLED", "0"),
            ("GROK_CODEX_HOOKS_ENABLED", "0"),
            ("GROK_MODEL_LIST_REFRESH", "0"),
        ] {
            if !prepared
                .iter()
                .any(|(key, _)| environment_name_eq(key, name))
            {
                prepared.push((name.into(), value.into()));
            }
        }
        if acp.grok_disable_foreign_mcp {
            for (name, value) in [
                ("GROK_CLAUDE_MCPS_ENABLED", "0"),
                ("GROK_CURSOR_MCPS_ENABLED", "0"),
                ("GROK_CODEX_MCPS_ENABLED", "0"),
            ] {
                if !prepared
                    .iter()
                    .any(|(key, _)| environment_name_eq(key, name))
                {
                    prepared.push((name.into(), value.into()));
                }
            }
        }
    }
    if matches!(runtime, ChannelRuntime::Acp(acp) if acp.agent == "antigravity") {
        let google_account = matches!(
            runtime,
            ChannelRuntime::Acp(acp)
                if acp.antigravity_auth == Some(AntigravityAuthMode::GoogleAccount)
        );
        if google_account {
            prepared.retain(|(name, _)| {
                !environment_name_eq(name, "GEMINI_API_KEY")
                    && !environment_name_eq(name, "GOOGLE_GEMINI_BASE_URL")
            });
        } else {
            antigravity_magpie(&mut prepared, &mut inherited);
        }
        merge_loopback_no_proxy(&mut prepared, overrides, &mut inherited);
        // Prevent agy's PyInstaller binary from self-updating mid-session,
        // matching t3code's Antigravity CLI process environment.
        if !prepared
            .iter()
            .any(|(key, _)| environment_name_eq(key, "AGY_CLI_DISABLE_AUTO_UPDATE"))
        {
            prepared.push(("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "true".into()));
        }
        if !prepared
            .iter()
            .any(|(key, _)| key == OsStr::new("PYTHONUNBUFFERED"))
        {
            prepared.push(("PYTHONUNBUFFERED".into(), "1".into()));
        }
    }
    Ok(prepared)
}

fn amp_transport(
    prepared: &[(OsString, OsString)],
    inherited: &mut impl FnMut(&OsStr) -> Option<OsString>,
) -> &'static str {
    let mut effective = |name: &str| {
        prepared
            .iter()
            .rev()
            .find(|(key, _)| environment_name_eq(key, name))
            .map(|(_, value)| value.clone())
            .or_else(|| inherited(OsStr::new(name)))
    };
    if effective("AMP_CLI_PATH").is_some_and(|value| !value.is_empty()) {
        return "cli";
    }
    let available = effective("PATH").is_some_and(|path| {
        std::env::split_paths(&path)
            .filter(|directory| directory.is_absolute())
            .map(|directory| directory.join(if cfg!(windows) { "amp.exe" } else { "amp" }))
            .any(|path| {
                let Ok(metadata) = path.metadata() else {
                    return false;
                };
                if !metadata.is_file() {
                    return false;
                }
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    metadata.permissions().mode() & 0o111 != 0
                }
                #[cfg(not(unix))]
                {
                    true
                }
            })
    });
    if available { "cli" } else { "sdk" }
}

/// Resolve the user's selected local gateway only at process launch. The two
/// resulting variables stay in memory and never enter a configuration receipt.
fn antigravity_magpie(
    prepared: &mut Vec<(OsString, OsString)>,
    inherited: &mut impl FnMut(&OsStr) -> Option<OsString>,
) {
    if prepared
        .iter()
        .any(|(key, _)| environment_name_eq(key, "GEMINI_API_KEY"))
    {
        return;
    }
    if ["HOME", "USERPROFILE", "GEMINI_CLI_HOME", "AGY_HOME"]
        .iter()
        .any(|name| {
            prepared
                .iter()
                .any(|(key, _)| environment_name_eq(key, name))
        })
    {
        return;
    }
    if let Some(key) = inherited(OsStr::new("GEMINI_API_KEY")).filter(|value| !value.is_empty()) {
        prepared.push(("GEMINI_API_KEY".into(), key));
        return;
    }
    let home_name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let home = inherited(OsStr::new(home_name)).map(PathBuf::from);
    let Some(home) = home.filter(|home| home.is_absolute()) else {
        return;
    };
    let Ok(file) = std::fs::File::open(home.join(".gemini/antigravity-cli/magpie-settings.json"))
    else {
        return;
    };
    let mut bytes = Vec::new();
    if file
        .take(MAGPIE_SETTINGS_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAGPIE_SETTINGS_MAX_BYTES
    {
        return;
    }
    let Ok(settings) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    if settings["modelProvider"] != "gemini" {
        return;
    }
    let mut directories = inherited(OsStr::new("PATH"))
        .map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    if let Some(local) = inherited(OsStr::new("LOCALAPPDATA")) {
        directories.push(PathBuf::from(local).join("Programs/magpie"));
    }
    let names: &[&str] = if cfg!(windows) {
        // `prismlab_runtime::process::validate_spec` requires `.exe` on Windows.
        &["magpie.exe"]
    } else {
        &["magpie"]
    };
    let program = directories
        .into_iter()
        .filter(|path| path.is_absolute())
        .flat_map(|path| names.iter().map(move |name| path.join(name)))
        .find(|path| path.is_file());
    let Some(program) = program else {
        return;
    };
    let spec = prismlab_runtime::process::ProcessSpec::new(program, &home)
        .arg("agy")
        .arg("env");
    let Ok(output) = prismlab_runtime::process::capture_output(spec, MAGPIE_ENV_TIMEOUT, 16 * 1024)
    else {
        return;
    };
    if !output.exit.success {
        return;
    }
    let Ok(text) = std::str::from_utf8(&output.stdout) else {
        return;
    };
    for name in ["GEMINI_API_KEY", "GOOGLE_GEMINI_BASE_URL"] {
        if prepared
            .iter()
            .any(|(key, _)| environment_name_eq(key, name))
        {
            continue;
        }
        if let Some(value) = text
            .lines()
            .filter_map(|line| line.trim().split_once('='))
            .find_map(|(key, value)| {
                let value = value.trim();
                (key.trim() == name && !value.is_empty() && !value.chars().any(char::is_control))
                    .then_some(value)
            })
        {
            prepared.push((name.into(), value.into()));
        }
    }
}

/// Windows environment names are case-insensitive; Unix names are not.
pub(super) fn environment_name_eq(name: &OsStr, expected: &str) -> bool {
    #[cfg(windows)]
    {
        name.to_string_lossy().eq_ignore_ascii_case(expected)
    }
    #[cfg(not(windows))]
    {
        name == OsStr::new(expected)
    }
}

/// Inherited process variables that must be stripped before launching a peer.
/// Antigravity ACP child processes must not inherit Chromium/Electron host
/// crashpad or run-as-node variables (matching t3code's Antigravity driver).
pub(super) fn removals(runtime: &ChannelRuntime) -> &'static [&'static str] {
    match runtime {
        ChannelRuntime::Acp(acp)
            if acp.agent == "antigravity"
                && acp.antigravity_auth == Some(AntigravityAuthMode::GoogleAccount) =>
        {
            &[
                "CHROME_CRASHPAD_PIPE_NAME",
                "ELECTRON_RUN_AS_NODE",
                "GEMINI_API_KEY",
                "GOOGLE_GEMINI_BASE_URL",
            ]
        }
        ChannelRuntime::Acp(acp) if acp.agent == "antigravity" => {
            &["CHROME_CRASHPAD_PIPE_NAME", "ELECTRON_RUN_AS_NODE"]
        }
        _ => &[],
    }
}

/// Antigravity's ACP bridge is a local connection. Keep loopback traffic out
/// of configured HTTP proxies while retaining both inherited proxy bypass lists.
fn merge_loopback_no_proxy(
    prepared: &mut Vec<(OsString, OsString)>,
    overrides: &[(OsString, OsString)],
    inherited: &mut impl FnMut(&OsStr) -> Option<OsString>,
) {
    let names = ["NO_PROXY", "no_proxy"];
    let mut value = OsString::new();
    for name in names {
        let name_os = OsStr::new(name);
        let current = overrides
            .iter()
            .rev()
            .find(|(key, _)| key == name_os)
            .map(|(_, value)| value.clone())
            .or_else(|| inherited(name_os));
        if let Some(current) = current.filter(|value| !value.is_empty()) {
            if !value.is_empty() {
                value.push(",");
            }
            value.push(current);
        }
    }
    let mut exclusions = value.to_string_lossy().into_owned();
    for host in ["localhost", "127.0.0.1", "::1"] {
        if !exclusions
            .split(',')
            .any(|entry| entry.trim().eq_ignore_ascii_case(host))
        {
            if !value.is_empty() {
                value.push(",");
            }
            value.push(host);
            if !exclusions.is_empty() {
                exclusions.push(',');
            }
            exclusions.push_str(host);
        }
    }
    prepared.retain(|(name, _)| !names.iter().any(|candidate| name == OsStr::new(candidate)));
    for name in names {
        prepared.push((name.into(), value.clone()));
    }
}

/// The catalog supplies only a permissions patch. Replace those permissions
/// wholesale: merging their entries would retain specific `ask`/`deny` rules
/// ahead of the Automatic-mode wildcard. All other native settings survive.
///
/// `disabled_mcp` names servers of OpenCode's own configuration to start
/// without: each gets `enabled: false` here, which OpenCode merges over its
/// files and leaves the rest of the entry alone (observed with 1.19.3). When
/// any is named, the servers of the inherited value are turned off as well.
fn opencode_permissions(
    patch: &OsStr,
    inherited: Option<&OsStr>,
    disabled_mcp: &[String],
) -> Result<OsString, ChannelError> {
    let patch: Value = serde_json::from_str(patch.to_str().ok_or(ChannelError::InvalidLaunch)?)
        .map_err(|_| ChannelError::InvalidLaunch)?;
    let permissions = patch.get("permission").ok_or(ChannelError::InvalidLaunch)?;
    let agents = patch["agent"]
        .as_object()
        .ok_or(ChannelError::InvalidLaunch)?;
    if patch.as_object().is_none_or(|object| object.len() != 2)
        || agents.len() != 2
        || ["build", "plan"].iter().any(|name| {
            agents
                .get(*name)
                .and_then(Value::as_object)
                .is_none_or(|agent| agent.len() != 1 || !agent.contains_key("permission"))
        })
    {
        return Err(ChannelError::InvalidLaunch);
    }

    let mut config = match inherited {
        None => Map::new(),
        Some(value) => {
            // Match the native JSONC format, not the parser's broader JSON5 defaults.
            let options = ParseOptions {
                allow_comments: true,
                allow_trailing_commas: true,
                allow_loose_object_property_names: false,
                allow_missing_commas: false,
                allow_single_quoted_strings: false,
                allow_hexadecimal_numbers: false,
                allow_unary_plus_numbers: false,
                allow_bare_decimal_point_numbers: false,
                allow_non_finite_numbers: false,
                allow_extended_string_escapes: false,
            };
            let value = CstRootNode::parse(
                value
                    .to_str()
                    .ok_or(ChannelError::OpenCodeConfigurationInvalid)?,
                &options,
            )
            .map_err(|_| ChannelError::OpenCodeConfigurationInvalid)?
            .to_serde_value()
            .ok_or(ChannelError::OpenCodeConfigurationInvalid)?;
            match value {
                Value::Object(object) => object,
                _ => return Err(ChannelError::OpenCodeConfigurationInvalid),
            }
        }
    };
    config.insert("permission".into(), permissions.clone());
    let configured_agents = config
        .entry("agent")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or(ChannelError::OpenCodeConfigurationInvalid)?;
    for name in ["build", "plan"] {
        configured_agents
            .entry(name)
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or(ChannelError::OpenCodeConfigurationInvalid)?
            .insert("permission".into(), agents[name]["permission"].clone());
    }
    if !disabled_mcp.is_empty() {
        let servers = config
            .entry("mcp")
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
            .ok_or(ChannelError::OpenCodeConfigurationInvalid)?;
        let named: Vec<String> = servers.keys().chain(disabled_mcp).cloned().collect();
        for name in named {
            servers
                .entry(name)
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .ok_or(ChannelError::OpenCodeConfigurationInvalid)?
                .insert("enabled".into(), Value::Bool(false));
        }
    }
    serde_json::to_string(&config)
        .map(OsString::from)
        .map_err(|_| ChannelError::OpenCodeConfigurationInvalid)
}

#[cfg(test)]
#[path = "../tests/channel_environment.rs"]
mod tests;
