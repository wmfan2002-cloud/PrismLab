//! Whether an Agent is logged in, from its own CLI's status command, without a
//! model request and without a terminal.
//!
//! Only runtimes whose CLI offers such a command are asked: Claude Code
//! (`claude auth status --json`), Codex (`codex login status`) and Pi
//! (`pi auth check --provider <id> --json --no-refresh`). OpenCode and Kimi
//! Code offer none that answers for the model a run uses, so they are
//! `NotOffered`; their only check stays a real turn. The command runs on the
//! same program, environment and configuration root a launch of the instance
//! uses, with no stdin, a short time limit and a small output bound.
//!
//! Only the state and the kind of login are kept. The output is parsed in
//! memory and dropped: account names, organisations, masked keys and
//! credentials are never deserialized, logged, traced or returned.
//!
//! Mechanism references (independent implementation): gugu's
//! `impl/claude/auth.ts` (exit 1 with JSON when logged out; a third-party
//! provider or key source is not "logged out"), Paperclip's
//! `claude-local/src/server/quota.ts`, Codex `cli/src/login.rs`
//! `run_login_status` (messages on stderr, exit codes), Pi
//! `cli/auth-check.ts` and `main.ts` (JSON shape, exit codes, read-only
//! storage with `--no-refresh`). Source-visible; not yet run against the
//! installed CLIs.

use std::{
    ffi::OsString,
    fmt,
    path::{Path, PathBuf},
    time::Duration,
};

use prismlab_runtime::process::{ProcessSpec, StartupClosureId, capture_output_and_errors};
use serde::{Deserialize, Serialize};

use crate::{
    agent_config::{DiscoveredExecutable, DiscoveryEnvironment},
    native_profile::{native_cli_path, read_settings_json, try_read_settings_json},
};

pub mod antigravity_oauth;
mod terminal;
pub use terminal::{
    LoginConfigurationSource, LoginTerminalPlanError, NativeLoginTerminalPlan,
    catalog_login_terminal_plan,
};
pub(crate) use terminal::{terminal_path_environment, terminal_program};

/// Node start-up on Windows can take several seconds on a cold cache.
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const PROBE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginState {
    LoggedIn,
    LoggedOut,
    /// The command ran or could not run, and gave no clear answer.
    Unknown,
    /// The CLI has no status command that answers without a model request.
    NotOffered,
}

/// The kind of login, never whose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginMethod {
    /// A subscription or account login (OAuth).
    Account,
    /// An API key or token.
    Key,
    /// Cloud provider credentials (Bedrock, Vertex, workload identity).
    Cloud,
}

/// Holds no text, so no account identifier can be kept in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginStatus {
    pub state: LoginState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<LoginMethod>,
}

impl LoginStatus {
    pub const UNKNOWN: Self = Self {
        state: LoginState::Unknown,
        method: None,
    };
    pub const NOT_OFFERED: Self = Self {
        state: LoginState::NotOffered,
        method: None,
    };

    const fn logged_in(method: Option<LoginMethod>) -> Self {
        Self {
            state: LoginState::LoggedIn,
            method,
        }
    }

    const LOGGED_OUT: Self = Self {
        state: LoginState::LoggedOut,
        method: None,
    };
}

/// How to read the output of one status command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProbeKind {
    /// `credentials_elsewhere`: whether a key, token, key helper or cloud
    /// provider is configured outside the login the command reports, so
    /// that `loggedIn: false` would not mean a run fails. `None`: unknown.
    Claude {
        credentials_elsewhere: Option<bool>,
    },
    Codex,
    Pi,
}

/// One status command, ready to run.
pub struct LoginProbe {
    pub(crate) program: PathBuf,
    pub(crate) args: Vec<OsString>,
    pub(crate) env: Vec<(OsString, OsString)>,
    pub(crate) cwd: PathBuf,
    pub(crate) kind: ProbeKind,
}

impl fmt::Debug for LoginProbe {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LoginProbe")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// Either a command to run, or the answer already known without one.
#[derive(Debug)]
pub enum LoginPlan {
    Run(LoginProbe),
    Known(LoginStatus),
}

/// Runs the command and keeps only the state and kind of login. Any failure
/// to run it, a timeout or an oversized output is `Unknown`. Call the checked
/// entry point when its helper must retain a launch or readiness admission.
pub fn run_login_probe(probe: LoginProbe) -> LoginStatus {
    run_login_probe_checked(probe).unwrap_or(LoginStatus::UNKNOWN)
}

/// Ordinary probe failures remain `Ok(Unknown)`. An unconfirmed helper closure
/// returns its retained owner ID, which must be reconciled before proceeding.
pub fn run_login_probe_checked(probe: LoginProbe) -> Result<LoginStatus, StartupClosureId> {
    let mut spec = ProcessSpec::new(probe.program, probe.cwd);
    for argument in probe.args {
        spec = spec.arg(argument);
    }
    for (name, value) in probe.env {
        spec = spec.env(name, value);
    }
    let output = match capture_output_and_errors(spec, PROBE_TIMEOUT, PROBE_BYTES) {
        Ok(output) => output,
        Err(error) => {
            return match error.startup_closure_id() {
                Some(id) => Err(id),
                None => Ok(LoginStatus::UNKNOWN),
            };
        }
    };
    let code = output.exit.code;
    Ok(match probe.kind {
        ProbeKind::Claude {
            credentials_elsewhere,
        } => claude_status(&output.stdout, code, credentials_elsewhere),
        ProbeKind::Codex => codex_status(&output.stderr, code),
        ProbeKind::Pi => pi_status(&output.stdout, code),
    })
}

/// The only fields read from `claude auth status --json`; its email and
/// organisation are not deserialized.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeAuth {
    logged_in: Option<bool>,
    auth_method: Option<String>,
    api_provider: Option<String>,
    api_key_source: Option<String>,
}

fn claude_status(
    stdout: &[u8],
    code: Option<i32>,
    credentials_elsewhere: Option<bool>,
) -> LoginStatus {
    let Ok(auth) = serde_json::from_slice::<ClaudeAuth>(stdout) else {
        return LoginStatus::UNKNOWN;
    };
    let first_party = auth
        .api_provider
        .as_deref()
        .is_none_or(|provider| provider == "firstParty");
    match auth.logged_in {
        Some(true) => LoginStatus::logged_in(if auth.api_key_source.is_some() {
            Some(LoginMethod::Key)
        } else {
            match auth.auth_method.as_deref() {
                Some("claude.ai") => Some(LoginMethod::Account),
                Some("api_key" | "api_key_helper" | "oauth_token") => Some(LoginMethod::Key),
                Some("third_party") => Some(LoginMethod::Cloud),
                _ if !first_party => Some(LoginMethod::Cloud),
                _ => None,
            }
        }),
        Some(false)
            if matches!(code, Some(0 | 1))
                && auth.api_key_source.is_none()
                && first_party
                && credentials_elsewhere == Some(false) =>
        {
            LoginStatus::LOGGED_OUT
        }
        _ => LoginStatus::UNKNOWN,
    }
}

/// `codex login status` writes one status line to stderr. Only fixed
/// prefixes are compared; the masked key after "API key configured -" is
/// never copied.
fn codex_status(stderr: &[u8], code: Option<i32>) -> LoginStatus {
    let text = String::from_utf8_lossy(stderr);
    let Some(line) = text.lines().map(str::trim).find(|line| !line.is_empty()) else {
        return LoginStatus::UNKNOWN;
    };
    match code {
        Some(0) => LoginStatus::logged_in(if line.starts_with("Logged in using ChatGPT") {
            Some(LoginMethod::Account)
        } else if [
            "API key configured",
            "Logged in using an API key",
            "Logged in using access token",
            "Logged in using personal access token",
        ]
        .iter()
        .any(|prefix| line.starts_with(prefix))
        {
            Some(LoginMethod::Key)
        } else if line.starts_with("Logged in using Amazon Bedrock")
            || line.ends_with("workload identity")
        {
            Some(LoginMethod::Cloud)
        } else {
            None
        }),
        Some(1) if line == "Not logged in" => LoginStatus::LOGGED_OUT,
        _ => LoginStatus::UNKNOWN,
    }
}

/// The only fields read from `pi auth check --json`; `provider` and any
/// credential field are not deserialized.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PiAuth {
    status: Option<String>,
    reason: Option<String>,
    auth_type: Option<String>,
}

fn pi_status(stdout: &[u8], code: Option<i32>) -> LoginStatus {
    let text = String::from_utf8_lossy(stdout);
    // One JSON line; anything else printed before it is not part of it.
    let Some(auth) = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| line.starts_with('{'))
        .and_then(|line| serde_json::from_str::<PiAuth>(line).ok())
    else {
        return LoginStatus::UNKNOWN;
    };
    match (code, auth.status.as_deref(), auth.reason.as_deref()) {
        (Some(0), Some("ready"), _) => LoginStatus::logged_in(match auth.auth_type.as_deref() {
            Some("oauth") => Some(LoginMethod::Account),
            Some("api_key") => Some(LoginMethod::Key),
            _ => None,
        }),
        (Some(1), Some("not_ready"), Some("credentials_not_configured")) => LoginStatus::LOGGED_OUT,
        _ => LoginStatus::UNKNOWN,
    }
}

/// The plan for a catalog Agent: Pi has a status command; every other
/// catalog entry (OpenCode, Kimi Code and the rest) has none that answers for
/// the model a run uses. `executable` is the authorized, still-discovered
/// one a run would start, on the service's inherited environment.
/// `workspace`: the Project workspace a run starts in, when known.
pub fn catalog_login_plan(
    entry_id: &str,
    executable: Option<&DiscoveredExecutable>,
    model: Option<&str>,
    environment: &DiscoveryEnvironment,
    workspace: Option<&Path>,
) -> LoginPlan {
    match entry_id {
        "pi" => pi_plan(executable, model, environment, workspace),
        _ => LoginPlan::Known(LoginStatus::NOT_OFFERED),
    }
}

/// A provider id as Pi names it; anything else is refused, which also keeps
/// it from being read as an option.
fn provider_id(value: &str) -> bool {
    let mut bytes = value.bytes();
    value.len() <= 64
        && bytes
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

/// Pi's agent directory: an absolute `PI_CODING_AGENT_DIR`, else
/// `~/.pi/agent`. A set but relative directory is not guessed around.
fn pi_agent_dir(environment: &DiscoveryEnvironment) -> Option<PathBuf> {
    match environment
        .variables
        .get("PI_CODING_AGENT_DIR")
        .filter(|path| !path.as_os_str().is_empty())
    {
        Some(path) => path.is_absolute().then(|| path.clone()),
        None => environment
            .home
            .as_ref()
            .filter(|home| home.is_absolute())
            .map(|home| home.join(".pi").join("agent")),
    }
}

fn default_provider(settings: &serde_json::Value) -> Option<String> {
    settings
        .get("defaultProvider")
        .and_then(|value| value.as_str())
        .map(str::to_owned)
}

fn pi_plan(
    executable: Option<&DiscoveredExecutable>,
    model: Option<&str>,
    environment: &DiscoveryEnvironment,
    workspace: Option<&Path>,
) -> LoginPlan {
    let Some(executable) = executable else {
        return LoginPlan::Known(LoginStatus::UNKNOWN);
    };
    // The instance's model names its provider; without a model, Pi's
    // default. A model without a provider prefix is resolved by Pi itself,
    // perhaps to another provider than the default, so it stays unknown.
    let provider = match model {
        Some(model) => model
            .split_once('/')
            .map(|(provider, _)| provider.to_owned()),
        None => {
            let global = pi_agent_dir(environment)
                .and_then(|dir| read_settings_json(&dir.join("settings.json")))
                .and_then(|settings| default_provider(&settings));
            // A trusted workspace's `.pi/settings.json` overrides the
            // default, and its trust is not looked up here: another default
            // there, or a file that cannot be read, leaves the run's
            // provider unknown.
            let project = match workspace {
                Some(workspace) => {
                    match try_read_settings_json(&workspace.join(".pi").join("settings.json")) {
                        Ok(settings) => settings.as_ref().and_then(default_provider),
                        Err(()) => return LoginPlan::Known(LoginStatus::UNKNOWN),
                    }
                }
                None => None,
            };
            match project {
                Some(project) if Some(&project) != global.as_ref() => {
                    return LoginPlan::Known(LoginStatus::UNKNOWN);
                }
                _ => global,
            }
        }
    };
    let (Some(provider), Some(cwd)) = (
        provider.filter(|provider| provider_id(provider)),
        workspace
            .filter(|path| path.is_dir())
            .or_else(|| executable.executable.parent()),
    ) else {
        return LoginPlan::Known(LoginStatus::UNKNOWN);
    };
    let mut args: Vec<OsString> = vec![];
    let program = match &executable.node_executable {
        Some(node) => {
            // Node's Windows loader cannot take the verbatim spelling.
            let ordinary = native_cli_path(&executable.executable);
            args.push(
                if std::fs::canonicalize(&ordinary).ok().as_ref() == Some(&executable.executable) {
                    ordinary
                } else {
                    executable.executable.clone()
                }
                .into_os_string(),
            );
            node.clone()
        }
        None => executable.executable.clone(),
    };
    // Never `--credentials` (it prints the secret) and never `--model`, which
    // would resolve against a runtime that does not load models.json.
    for argument in [
        "auth",
        "check",
        "--provider",
        &provider,
        "--json",
        "--no-refresh",
    ] {
        args.push(argument.into());
    }
    LoginPlan::Run(LoginProbe {
        program,
        args,
        env: vec![],
        cwd: cwd.to_path_buf(),
        kind: ProbeKind::Pi,
    })
}
