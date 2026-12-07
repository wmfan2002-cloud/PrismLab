//! Fixed native sign-in commands for an explicit user terminal handoff.
//! Planning reads discovery and path facts only; it does not sign in, copy a
//! profile, create a directory, read credentials, or run an Agent.

use std::{
    ffi::OsString,
    fmt,
    path::{Path, PathBuf},
};

use crate::{
    agent_config::{AgentEntry, DiscoveredExecutable, DiscoveryEnvironment},
    native_profile::native_cli_path,
};

#[derive(Debug, Clone)]
pub struct LoginConfigurationSource {
    pub label: &'static str,
    pub path: PathBuf,
}

/// Contains path overrides only. It never contains an API key or a login
/// token. Debug deliberately leaves the executable, arguments and roots out.
#[derive(Clone)]
pub struct NativeLoginTerminalPlan {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub environment: Vec<(OsString, Option<OsString>)>,
    pub working_directory: PathBuf,
    pub configuration_sources: Vec<LoginConfigurationSource>,
    pub command: &'static str,
    pub instruction: &'static str,
    pub source_url: &'static str,
    pub checked_at: &'static str,
}

impl fmt::Debug for NativeLoginTerminalPlan {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("NativeLoginTerminalPlan")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginTerminalPlanError {
    CommandNotVerified,
    ExecutableUnavailable,
    ConfigurationSourceUnavailable,
    PrivateSourceNotPrepared,
}

impl LoginTerminalPlanError {
    pub fn code(self) -> &'static str {
        match self {
            Self::CommandNotVerified => "login_terminal_command_not_verified",
            Self::ExecutableUnavailable => "login_terminal_executable_unavailable",
            Self::ConfigurationSourceUnavailable => "login_terminal_source_unavailable",
            Self::PrivateSourceNotPrepared => "login_terminal_private_source_not_prepared",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::CommandNotVerified => "此 Agent 暂无已核实的登录终端命令，请使用原生登录指引。",
            Self::ExecutableUnavailable => {
                "未找到所选 Agent 的可用入口，请重新检测安装与启动程序。"
            }
            Self::ConfigurationSourceUnavailable => {
                "无法确定此 Agent 的实际配置来源，请核对配置目录后重试。"
            }
            Self::PrivateSourceNotPrepared => {
                "此实例的独立配置目录尚未准备，请先完成来源配置；登录入口不会复制或重建目录。"
            }
        }
    }
}

/// Windows native programs and Node's entry loader receive ordinary paths,
/// but only after that spelling is checked against the discovered file.
pub(crate) fn terminal_program(path: &Path) -> Result<PathBuf, LoginTerminalPlanError> {
    if !path.is_absolute() || !path.is_file() {
        return Err(LoginTerminalPlanError::ExecutableUnavailable);
    }
    let ordinary = native_cli_path(path);
    if !matches!((std::fs::canonicalize(&ordinary), std::fs::canonicalize(path)),
        (Ok(ordinary), Ok(discovered)) if ordinary == discovered)
    {
        return Err(LoginTerminalPlanError::ExecutableUnavailable);
    }
    Ok(ordinary)
}

/// Only native path variables are relayed to Explorer's user terminal. Its
/// inherited API keys remain in the Agent's own environment and are never
/// inspected or copied into the handoff payload.
pub(crate) fn terminal_path_environment(
    environment: &DiscoveryEnvironment,
    variables: &[&str],
) -> Result<Vec<(OsString, Option<OsString>)>, LoginTerminalPlanError> {
    let mut values = vec![];
    if let Some(home) = &environment.home {
        if !home.is_absolute() {
            return Err(LoginTerminalPlanError::ConfigurationSourceUnavailable);
        }
        for name in ["HOME", "USERPROFILE"] {
            values.push((name.into(), Some(native_cli_path(home).into_os_string())));
        }
    }
    for name in variables {
        let path = environment
            .variables
            .get(*name)
            .cloned()
            .or_else(|| std::env::var_os(name).map(PathBuf::from))
            .filter(|value| !value.as_os_str().is_empty());
        if path.as_ref().is_some_and(|path| !path.is_absolute()) {
            return Err(LoginTerminalPlanError::ConfigurationSourceUnavailable);
        }
        values.push((
            (*name).into(),
            path.map(|path| native_cli_path(&path).into_os_string()),
        ));
    }
    Ok(values)
}

fn root(
    environment: &DiscoveryEnvironment,
    variable: &str,
    default: &[&str],
) -> Result<PathBuf, LoginTerminalPlanError> {
    if let Some(path) = environment
        .variables
        .get(variable)
        .cloned()
        .or_else(|| std::env::var_os(variable).map(PathBuf::from))
        .filter(|path| !path.as_os_str().is_empty())
    {
        return path
            .is_absolute()
            .then_some(path)
            .ok_or(LoginTerminalPlanError::ConfigurationSourceUnavailable);
    }
    let mut root = environment
        .home
        .clone()
        .filter(|path| path.is_absolute())
        .ok_or(LoginTerminalPlanError::ConfigurationSourceUnavailable)?;
    for part in default {
        root.push(part);
    }
    Ok(root)
}

/// The fixed sign-in surface of the three integrated catalog runtimes.
/// OpenCode 1.19.3 renamed the group to `providers` and retains `auth` as an
/// alias; the earlier documented `auth login` remains the compatibility path.
pub fn catalog_login_terminal_plan(
    entry: &AgentEntry,
    executable: &DiscoveredExecutable,
    environment: &DiscoveryEnvironment,
    working_directory: &Path,
) -> Result<NativeLoginTerminalPlan, LoginTerminalPlanError> {
    let (command, arguments, instruction, source_url, variables): (
        &'static str,
        &[&str],
        &'static str,
        &'static str,
        &[&str],
    ) = match entry.id.as_str() {
        "pi" => (
            "pi",
            &[],
            "进入 Pi 后输入 /login，选择实际使用的提供方。",
            "https://github.com/badlogic/pi-mono/tree/main/packages/coding-agent",
            &["PI_CODING_AGENT_DIR"],
        ),
        "opencode" if executable.package_version.as_deref() == Some("1.19.3") => (
            "opencode providers login",
            &["providers", "login"],
            "选择实际使用的提供方登录。此版本也保留 auth login 入口。",
            "https://github.com/anomalyco/opencode/blob/v1.19.3/packages/opencode/src/cli/cmd/providers.ts",
            &[
                "OPENCODE_CONFIG",
                "OPENCODE_CONFIG_DIR",
                "XDG_CONFIG_HOME",
                "XDG_DATA_HOME",
                "XDG_STATE_HOME",
            ],
        ),
        "opencode" => (
            "opencode auth login",
            &["auth", "login"],
            "选择实际使用的提供方登录；采用原生 auth login 兼容入口。",
            "https://github.com/anomalyco/opencode/blob/v1.18.35/packages/web/src/content/docs/cli.mdx",
            &[
                "OPENCODE_CONFIG",
                "OPENCODE_CONFIG_DIR",
                "XDG_CONFIG_HOME",
                "XDG_DATA_HOME",
                "XDG_STATE_HOME",
            ],
        ),
        "kimi" => (
            "kimi login",
            &["login"],
            "在原生终端完成设备码登录，返回 Lab 后刷新状态。",
            "https://moonshotai.github.io/kimi-code/",
            &["KIMI_CODE_HOME", "KIMI_SHARE_DIR"],
        ),
        "antigravity" => (
            "agy acp --login",
            &["acp", "--login"],
            "在原生终端完成 Google 账号登录，返回 Lab 后刷新状态（需支持 acp 子命令的 Antigravity CLI 1.5.x+）。",
            "https://antigravity.google/docs/ide/extensions/acp/",
            &["GEMINI_HOME"],
        ),
        _ => return Err(LoginTerminalPlanError::CommandNotVerified),
    };
    if !working_directory.is_absolute() || !working_directory.is_dir() {
        return Err(LoginTerminalPlanError::ConfigurationSourceUnavailable);
    }
    let mut sources = match entry.id.as_str() {
        "pi" => vec![LoginConfigurationSource {
            label: "Pi 配置与登录目录",
            path: root(environment, "PI_CODING_AGENT_DIR", &[".pi", "agent"])?,
        }],
        "opencode" => {
            let configuration = match environment
                .variables
                .get("OPENCODE_CONFIG_DIR")
                .cloned()
                .or_else(|| std::env::var_os("OPENCODE_CONFIG_DIR").map(PathBuf::from))
                .filter(|path| !path.as_os_str().is_empty())
            {
                Some(path) => path,
                None => root(environment, "XDG_CONFIG_HOME", &[".config"])?.join("opencode"),
            };
            let mut sources = vec![
                LoginConfigurationSource {
                    label: "OpenCode 配置目录",
                    path: configuration,
                },
                LoginConfigurationSource {
                    label: "OpenCode 登录数据目录",
                    path: root(environment, "XDG_DATA_HOME", &[".local", "share"])?
                        .join("opencode"),
                },
            ];
            if let Some(file) = environment
                .variables
                .get("OPENCODE_CONFIG")
                .cloned()
                .or_else(|| std::env::var_os("OPENCODE_CONFIG").map(PathBuf::from))
                .filter(|path| !path.as_os_str().is_empty())
            {
                sources.push(LoginConfigurationSource {
                    label: "额外原生配置文件",
                    path: file,
                });
            }
            sources
        }
        "kimi" => vec![
            LoginConfigurationSource {
                label: "Kimi Code 配置目录",
                path: root(environment, "KIMI_CODE_HOME", &[".kimi-code"])?,
            },
            LoginConfigurationSource {
                label: "Kimi 原生共享目录",
                path: root(environment, "KIMI_SHARE_DIR", &[".kimi"])?,
            },
        ],
        "antigravity" => vec![LoginConfigurationSource {
            label: "Antigravity CLI 配置与登录目录",
            path: root(environment, "GEMINI_HOME", &[".gemini"])?.join("antigravity-cli"),
        }],
        _ => unreachable!(),
    };
    let env = terminal_path_environment(environment, variables)?;
    for source in &mut sources {
        source.path = native_cli_path(&source.path);
    }
    let (program, mut args) = match &executable.node_executable {
        Some(node) => (
            terminal_program(node)?,
            vec![terminal_program(&executable.executable)?.into_os_string()],
        ),
        None => (terminal_program(&executable.executable)?, vec![]),
    };
    args.extend(arguments.iter().map(|argument| OsString::from(*argument)));
    Ok(NativeLoginTerminalPlan {
        program,
        args,
        environment: env,
        working_directory: native_cli_path(working_directory),
        configuration_sources: sources,
        command,
        instruction,
        source_url,
        checked_at: if entry.id == "antigravity" {
            "2026-11-23"
        } else {
            "2026-11-15"
        },
    })
}
