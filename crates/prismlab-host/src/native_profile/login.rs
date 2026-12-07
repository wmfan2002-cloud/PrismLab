//! The login status command of Claude Code and Codex, planned on the
//! configuration root a launch of the instance reads (see `claude_launch` and
//! `codex_launch`). Nothing is prepared, copied or created here: an isolated
//! root that does not exist yet answers `Unknown`.

use std::{ffi::OsString, io::Read, path::Path};

use jsonc_parser::{ParseOptions, cst::CstRootNode};
use serde_json::Value;

use super::{
    NativeExecutable, NativeProfileSource, NativeRuntime, NativeSourceLocation, files,
    native_cli_path,
};
use crate::{
    agent_config::DiscoveryEnvironment,
    login_status::{
        LoginConfigurationSource, LoginPlan, LoginProbe, LoginStatus, LoginTerminalPlanError,
        NativeLoginTerminalPlan, ProbeKind, terminal_path_environment, terminal_program,
    },
};

/// Where a key, token or cloud provider for Claude Code can be configured
/// outside the login `claude auth status` reports on. Only their presence is
/// looked at, never a value.
const CLAUDE_CREDENTIAL_VARIABLES: [&str; 6] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];

/// A bounded, link-refusing read of a JSON settings file; `None` when it is
/// absent, unreadable or not plain JSON.
pub(crate) fn read_settings_json(path: &Path) -> Option<Value> {
    files::read_json(path).ok().flatten()
}

/// Read-only project observation follows the user's junction/cloud path, as
/// the Agent does. Private-file and native-write link checks stay unchanged.
/// An absent file is `Ok(None)`, malformed/unreadable configuration is `Err`.
pub(crate) fn try_read_settings_json(path: &Path) -> Result<Option<Value>, ()> {
    let Some(bytes) = project_bytes(path)? else {
        return Ok(None);
    };
    let text = std::str::from_utf8(&bytes).map_err(|_| ())?;
    let value = CstRootNode::parse(
        text.trim_start_matches('\u{feff}'),
        &ParseOptions::default(),
    )
    .ok()
    .and_then(|root| root.to_serde_value())
    .filter(Value::is_object)
    .ok_or(())?;
    Ok(Some(value))
}

fn project_bytes(path: &Path) -> Result<Option<Vec<u8>>, ()> {
    const MAX_BYTES: u64 = 4 * 1024 * 1024;
    if !path.is_absolute() {
        return Err(());
    }
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    let metadata = file.metadata().map_err(|_| ())?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return Err(());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(());
    }
    Ok(Some(bytes))
}

pub(super) fn project_toml(path: &Path) -> Result<Option<toml::Value>, ()> {
    project_bytes(path)?
        .map(|bytes| {
            let text = std::str::from_utf8(&bytes).map_err(|_| ())?;
            toml::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| ())
        })
        .transpose()
}

/// The Project workspace a run starts in, when it exists: the status command
/// runs there, so the project-level configuration a run reads applies to it
/// too. Without one (the roster before the first message) it runs beside the
/// executable.
fn probe_directory<'a>(workspace: Option<&'a Path>, executable: &'a Path) -> Option<&'a Path> {
    workspace
        .filter(|workspace| workspace.is_dir())
        .or_else(|| executable.parent())
}

/// `isolated_root`: the Lab private root of a non-DirectLocal source, the
/// native home the process reads. `direct`: the user's ordinary root, from
/// the launcher's environment, for DirectLocal. `workspace`: the Project
/// workspace a run of the instance starts in, when known; a login or
/// provider configured only there makes "logged out" `Unknown`.
pub fn native_login_plan(
    runtime: NativeRuntime,
    source: &NativeProfileSource,
    executable: &NativeExecutable,
    isolated_root: Option<&Path>,
    direct: Option<&NativeSourceLocation>,
    workspace: Option<&Path>,
) -> LoginPlan {
    let unknown = LoginPlan::Known(LoginStatus::UNKNOWN);
    let isolated = *source != NativeProfileSource::DirectLocal;
    let root = if isolated {
        // The canonical root, as the launch receives it from preparation.
        match isolated_root.and_then(|root| files::canonical_directory(root).ok()) {
            Some(root) => root,
            None => return unknown,
        }
    } else {
        match direct {
            Some(direct) => direct.source_root.clone(),
            None => return unknown,
        }
    };
    let (Ok((program, mut args)), Some(cwd)) = (
        executable.parts(),
        probe_directory(workspace, &executable.executable),
    ) else {
        return unknown;
    };
    let mut env: Vec<(OsString, OsString)> = vec![];
    let kind = match runtime {
        NativeRuntime::Claude => {
            args.extend(["auth", "status", "--json"].map(OsString::from));
            if isolated {
                env.push((
                    "CLAUDE_CONFIG_DIR".into(),
                    native_cli_path(&root).into_os_string(),
                ));
            }
            ProbeKind::Claude {
                credentials_elsewhere: claude_credentials_elsewhere(&root, workspace),
            }
        }
        NativeRuntime::Codex => {
            // OpenAI's login matters only for the default or `openai`
            // provider. Project declarations are not automatically effective:
            // native versions may sanitize them or disable an untrusted layer.
            // A public user-file observation cannot override that decision.
            let global = match files::read_toml(&root.join("config.toml")) {
                Ok(config) => config,
                Err(_) => return unknown,
            };
            if global.as_ref().is_some_and(|config| {
                config.get("profile").is_some()
                    || config
                        .get("model_provider")
                        .is_some_and(|provider| provider.as_str() != Some("openai"))
            }) || super::readiness::codex_system_selection_requires_native_confirmation()
            {
                return unknown;
            }
            if let Some(workspace) = workspace {
                let project = super::readiness::readiness_project_configuration(
                    "codex",
                    workspace,
                    Some(&root),
                    None,
                    None,
                );
                if project.notices.iter().any(|code| {
                    matches!(
                        *code,
                        "project_connection_requires_native_confirmation"
                            | "project_configuration_unreadable"
                    )
                }) {
                    return unknown;
                }
            }
            // The same rule as the launch's file authentication.
            if matches!(
                source,
                NativeProfileSource::CopyLocal {
                    copy_file_credentials: true,
                    ..
                }
            ) && root.join("auth.json").is_file()
            {
                args.push("-c".into());
                args.push("cli_auth_credentials_store=\"file\"".into());
            }
            args.extend(["login", "status"].map(OsString::from));
            if isolated {
                env.push(("CODEX_HOME".into(), root.into_os_string()));
            }
            ProbeKind::Codex
        }
    };
    LoginPlan::Run(LoginProbe {
        program,
        args,
        env,
        cwd: cwd.to_path_buf(),
        kind,
    })
}

/// `Some(true)` when the service's environment, the root's settings or the
/// workspace's `.claude/settings.json` / `settings.local.json` name a key,
/// token, key helper or cloud provider; `Some(false)` when none does; `None`
/// when one of those files cannot be read (a JSONC file included).
fn claude_credentials_elsewhere(root: &Path, workspace: Option<&Path>) -> Option<bool> {
    if CLAUDE_CREDENTIAL_VARIABLES
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    {
        return Some(true);
    }
    let project = workspace
        .map(|workspace| workspace.join(".claude"))
        .into_iter()
        .flat_map(|directory| {
            [
                directory.join("settings.json"),
                directory.join("settings.local.json"),
            ]
        });
    let mut readable = true;
    let global = files::read_json(&root.join("settings.json")).map_err(|_| ());
    for settings in std::iter::once(global).chain(project.map(|path| try_read_settings_json(&path)))
    {
        let Ok(settings) = settings else {
            readable = false;
            continue;
        };
        let Some(settings) = settings else {
            continue;
        };
        let in_env = settings
            .get("env")
            .and_then(Value::as_object)
            .is_some_and(|env| {
                CLAUDE_CREDENTIAL_VARIABLES
                    .iter()
                    .any(|name| env.contains_key(*name))
            });
        if in_env || settings.get("apiKeyHelper").is_some() {
            return Some(true);
        }
    }
    readable.then_some(false)
}

/// The user's sign-in terminal reads the exact source selected for this
/// instance. Private roots must already be prepared: this handoff never
/// recreates a copied profile or creates a native session.
pub fn native_login_terminal_plan(
    runtime: NativeRuntime,
    source: &NativeProfileSource,
    executable: &NativeExecutable,
    isolated_root: Option<&Path>,
    direct: Option<&NativeSourceLocation>,
    environment: &DiscoveryEnvironment,
    working_directory: &Path,
) -> Result<NativeLoginTerminalPlan, LoginTerminalPlanError> {
    let isolated = *source != NativeProfileSource::DirectLocal;
    let root = if isolated {
        isolated_root
            .and_then(|root| files::canonical_directory(root).ok())
            .ok_or(LoginTerminalPlanError::PrivateSourceNotPrepared)?
    } else {
        direct
            .map(|direct| direct.source_root.clone())
            .ok_or(LoginTerminalPlanError::ConfigurationSourceUnavailable)?
    };
    if !working_directory.is_absolute() || !working_directory.is_dir() {
        return Err(LoginTerminalPlanError::ConfigurationSourceUnavailable);
    }
    let (program, mut args) = executable
        .parts()
        .map_err(|_| LoginTerminalPlanError::ExecutableUnavailable)?;
    let mut env = terminal_path_environment(environment, &[])?;
    let (command, instruction, source_url, variable) = match runtime {
        NativeRuntime::Claude => (
            "claude auth login",
            "在 Claude Code 原生登录流程中选择账号；完成后返回 Lab 刷新状态。",
            "https://code.claude.com/docs/en/authentication",
            "CLAUDE_CONFIG_DIR",
        ),
        NativeRuntime::Codex => (
            "codex login",
            "在 Codex 原生登录流程中完成账号授权；完成后返回 Lab 刷新状态。",
            "https://developers.openai.com/codex/auth",
            "CODEX_HOME",
        ),
    };
    let override_root = isolated
        || runtime == NativeRuntime::Codex
        || direct.is_some_and(|direct| {
            direct.global_config_file.as_ref() == Some(&root.join(".claude.json"))
        });
    env.push((
        variable.into(),
        override_root.then(|| native_cli_path(&root).into_os_string()),
    ));
    match runtime {
        NativeRuntime::Claude => args.extend(["auth", "login"].map(OsString::from)),
        NativeRuntime::Codex => {
            if matches!(
                source,
                NativeProfileSource::CopyLocal {
                    copy_file_credentials: true,
                    ..
                }
            ) {
                args.extend(["-c", "cli_auth_credentials_store=\"file\""].map(OsString::from));
            }
            args.push("login".into());
        }
    }
    let mut configuration_sources = vec![LoginConfigurationSource {
        label: if isolated {
            "此实例的独立原生目录"
        } else {
            "本机原生配置目录"
        },
        path: native_cli_path(&root),
    }];
    if runtime == NativeRuntime::Claude
        && let Some(global) = if isolated {
            Some(root.join(".claude.json"))
        } else {
            direct.and_then(|direct| direct.global_config_file.clone())
        }
    {
        configuration_sources.push(LoginConfigurationSource {
            label: "Claude 全局配置文件",
            path: native_cli_path(&global),
        });
    }
    Ok(NativeLoginTerminalPlan {
        program: terminal_program(&program)?,
        args,
        environment: env,
        working_directory: native_cli_path(working_directory),
        configuration_sources,
        command,
        instruction,
        source_url,
        checked_at: "2026-11-15",
    })
}
