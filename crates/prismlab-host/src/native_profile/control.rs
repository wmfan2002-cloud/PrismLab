//! Native approval arguments and the tool-free Claude fork configuration.
use super::*;
#[cfg(test)]
use prismlab_runtime::process::{CaptureError, CapturedOutput};
use prismlab_runtime::process::{ProcessSpec, capture_output};
use std::time::Duration;

/// The registry lookup's exit 0 alone verifies that no policy key exists.
/// Exit 42 (a key exists), 43 (the lookup itself failed) and any capture
/// failure is retained as historical test coverage for the superseded Fine
/// profile gate.
#[cfg(test)]
pub(super) fn policy_lookup_verdict(
    lookup: Result<CapturedOutput, CaptureError>,
) -> Result<(), NativeProfileError> {
    match lookup {
        Ok(output) if output.exit.success => Ok(()),
        Err(CaptureError::TimedOut) => Err(NativeProfileError::ControlPolicyCheckTimedOut),
        Err(error) => Err(error.startup_closure_id().map_or(
            NativeProfileError::ControlPolicyNotSupported,
            NativeProfileError::StartupClosureUnconfirmed,
        )),
        Ok(_) => Err(NativeProfileError::ControlPolicyNotSupported),
    }
}

#[cfg(test)]
pub(super) fn verified_claude_version(version: Option<&str>) -> bool {
    version
        .and_then(|value| value.strip_suffix(" (Claude Code)"))
        .and_then(version_number)
        .is_some_and(|version| version >= (2, 1, 296))
}

fn version_number(value: &str) -> Option<(u64, u64, u64)> {
    if value
        .split('.')
        .any(|part| part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return None;
    }
    let parts: Vec<_> = value.split('.').map(str::parse::<u64>).collect();
    match parts.as_slice() {
        [Ok(major), Ok(minor), Ok(patch)] => Some((*major, *minor, *patch)),
        _ => None,
    }
}

#[cfg(test)]
fn nonempty(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|value| !value.trim().is_empty())
}

#[cfg(test)]
pub(super) fn has_authentication(
    env: &Map<String, Value>,
    helper: Option<&Value>,
    inherited: impl Fn(&str) -> bool,
) -> bool {
    let present = |name: &str| match env.get(name) {
        Some(value) => nonempty(Some(value)),
        None => inherited(name),
    };
    present("ANTHROPIC_API_KEY")
        || present("ANTHROPIC_AUTH_TOKEN")
        || nonempty(helper)
        || [
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "CLAUDE_CODE_USE_FOUNDRY",
        ]
        .iter()
        .any(|name| match env.get(*name) {
            Some(value) => value == "1" || value == "true",
            None => inherited(name),
        })
}

#[cfg(test)]
fn effective_env(settings: &Value, name: &str) -> Option<String> {
    match settings["env"].get(name) {
        Some(value) => value.as_str().map(str::to_owned),
        None => std::env::var(name).ok(),
    }
}

#[cfg(test)]
pub(super) fn permits_remote_managed_settings(settings: &Value) -> bool {
    if [
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
    ]
    .iter()
    .any(|name| effective_env(settings, name).is_some_and(|value| value == "1" || value == "true"))
    {
        return false;
    }
    let Some(base) = effective_env(settings, "ANTHROPIC_BASE_URL") else {
        return true;
    };
    !unmanaged_custom_endpoint(&base)
}

/// This is a deliberately narrow base-endpoint allowlist, not a permissive URL
/// parser. Unknown spellings require policy verification rather than being
/// reinterpreted differently by this host and the native runtime's URL parser.
#[cfg(test)]
fn unmanaged_custom_endpoint(base: &str) -> bool {
    let Some(rest) = base
        .strip_prefix("https://")
        .or_else(|| base.strip_prefix("http://"))
    else {
        return false;
    };
    if !rest.is_ascii()
        || rest
            .bytes()
            .any(|byte| byte.is_ascii_control() || byte.is_ascii_whitespace())
        || rest.contains(['@', '\\', '%', '?', '#'])
    {
        return false;
    }
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if !path
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte))
    {
        return false;
    }
    let (host, port) = if let Some(ipv6) = authority.strip_prefix('[') {
        let Some((host, suffix)) = ipv6.split_once(']') else {
            return false;
        };
        if host.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        let port = if suffix.is_empty() {
            None
        } else if let Some(port) = suffix.strip_prefix(':') {
            Some(port)
        } else {
            return false;
        };
        (host, port)
    } else {
        let (host, port) = authority
            .split_once(':')
            .map_or((authority, None), |(host, port)| (host, Some(port)));
        let dns = host.strip_suffix('.').unwrap_or(host);
        if dns.is_empty()
            || dns.len() > 253
            || !dns.split('.').all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && label.as_bytes()[0].is_ascii_alphanumeric()
                    && label.as_bytes()[label.len() - 1].is_ascii_alphanumeric()
                    && label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            })
        {
            return false;
        }
        // WHATWG URLs reinterpret numeric final labels as IPv4. Accept only
        // Rust's unambiguous dotted-quad form, not octal/hex/integer aliases.
        if dns.rsplit('.').next().is_some_and(|label| {
            label.bytes().all(|byte| byte.is_ascii_digit())
                || label.strip_prefix("0x").is_some_and(|hex| {
                    !hex.is_empty() && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
        }) && dns.parse::<std::net::Ipv4Addr>().is_err()
        {
            return false;
        }
        (dns, port)
    };
    if port.is_some_and(|port| {
        port.is_empty()
            || !port.bytes().all(|byte| byte.is_ascii_digit())
            || port.parse::<u16>().ok().is_none_or(|port| port == 0)
    }) {
        return false;
    }
    !host.eq_ignore_ascii_case("anthropic.com")
        && !host.to_ascii_lowercase().ends_with(".anthropic.com")
}

pub(super) fn validate_fork_control(
    runtime: NativeRuntime,
    request: &NativeLaunchRequest,
) -> Result<(), NativeProfileError> {
    match (&request.session, request.control) {
        (_, NativeControlMode::SummaryOnly) if runtime == NativeRuntime::Claude => Ok(()),
        (_, NativeControlMode::SummaryOnly) => Err(NativeProfileError::ControlNotSupported),
        (NativeSessionMode::Fork { .. }, _) => Err(NativeProfileError::ControlNotSupported),
        _ => Ok(()),
    }
}

pub(super) fn validate_builtin_selection(
    runtime: NativeRuntime,
    request: &NativeLaunchRequest,
) -> Result<(), NativeProfileError> {
    let Some(tools) = &request.restricted_builtin_tools else {
        return Ok(());
    };
    if runtime != NativeRuntime::Claude
        || request.control != NativeControlMode::Fine
        || tools.iter().enumerate().any(|(index, tool)| {
            !matches!(tool.as_str(), "Read" | "Edit" | "Bash" | "PowerShell")
                || tools[..index].contains(tool)
        })
    {
        return Err(NativeProfileError::RestrictedToolsNotSupported);
    }
    Ok(())
}

/// Keeps a Claude fork on the selected native auth/configuration root while
/// disabling hooks, slash commands, built-in tools and MCP execution.
pub(super) fn apply_summary_only(
    root: &Path,
    parts: &mut NativeLaunchParts,
) -> Result<(), NativeProfileError> {
    let settings = files::write_control_config(root, &json!({"disableAllHooks": true}))?;
    parts.args.extend(
        [
            "--disable-slash-commands",
            "--strict-mcp-config",
            "--settings",
        ]
        .into_iter()
        .map(OsString::from),
    );
    parts.args.push(native_cli_path(&settings).into_os_string());
    parts.args.extend(
        [
            "--disallowedTools",
            "*",
            "--tools",
            "",
            "--mcp-config",
            "{\"mcpServers\":{}}",
        ]
        .into_iter()
        .map(OsString::from),
    );
    parts.control_config_file = Some(settings);
    parts.tool_projection.lab_bridge = Some(crate::LabBridgeProjection::Disabled);
    parts.tool_projection.external_mcp = Some(crate::NativeToolProjection::Disabled);
    parts.tool_projection.skills = Some(crate::NativeToolProjection::Disabled);
    Ok(())
}

/// An explicitly authorized executable probe, not discovery or login. No model
/// request occurs. Metadata strings are never promoted to observed versions.
pub fn probe_native_version(executable: &NativeExecutable) -> Result<String, NativeProfileError> {
    let mut paths = vec![executable.executable.as_path()];
    if let Some(node) = &executable.node_executable {
        paths.push(node.as_path());
    }
    crate::version_cache::probe("native", &paths, || observe_native_version(executable))
}

fn observe_native_version(executable: &NativeExecutable) -> Result<String, NativeProfileError> {
    let (program, arguments) = executable.parts()?;
    let cwd = executable
        .executable
        .parent()
        .ok_or(NativeProfileError::VersionProbeFailed)?;
    let mut spec = ProcessSpec::new(program, cwd);
    for argument in arguments {
        spec = spec.arg(argument);
    }
    let output =
        capture_output(spec.arg("--version"), Duration::from_secs(5), 4096).map_err(|error| {
            error.startup_closure_id().map_or(
                NativeProfileError::VersionProbeFailed,
                NativeProfileError::StartupClosureUnconfirmed,
            )
        })?;
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| NativeProfileError::VersionProbeFailed)?
        .trim();
    let recognized = text
        .strip_suffix(" (Claude Code)")
        .or_else(|| text.strip_prefix("codex-cli "))
        .and_then(version_number)
        .is_some();
    if !output.exit.success || !recognized {
        return Err(NativeProfileError::VersionProbeFailed);
    }
    Ok(text.into())
}
