//! Explicit preparation of an external Agent's native configuration source.
//!
//! Discovery and previews do not open native configuration or authentication.
//! The isolated sources prepare a Lab-owned native home; copying an allowlist
//! happens only after separate configuration/credential consent. DirectLocal
//! runs the Agent on the user's ordinary configuration root without copying,
//! redirecting or writing it; only per-launch bridge files and session bindings
//! live in a separate Lab support root. Nothing imports conversations or writes
//! a source home. Successful preparation is not an authentication check or a
//! native compatibility probe.

mod control;
mod files;
mod login;
mod readiness;
pub use control::probe_native_version;
pub use login::{native_login_plan, native_login_terminal_plan};
pub(crate) use login::{read_settings_json, try_read_settings_json};
pub use readiness::*;

use std::{
    error::Error,
    ffi::OsString,
    fmt, fs, io,
    path::{Path, PathBuf},
};

use prismlab_domain::NativeSessionId;
use prismlab_runtime::claude::{fork_arguments, new_session_arguments, resume_arguments};
use prismlab_runtime::process::StartupClosureId;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::agent_config::{
    DiscoveryEnvironment, ExecutableSearchError, builtin_catalog,
    discovery::{executable_candidates, resolve_legacy_executable},
};
use files::{canonical_directory, check_absolute, check_separate, prepare_files, read_json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeRuntime {
    Codex,
    Claude,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NativeProfileSource {
    CopyLocal {
        source_root: PathBuf,
        /// Claude's default global file is outside its configuration directory.
        /// Only MCP settings and, with credential consent, primaryApiKey transfer.
        #[serde(default)]
        global_config_file: Option<PathBuf>,
        include_tools: bool,
        copy_file_credentials: bool,
    },
    /// The user has used the official login/configuration in this private home.
    /// This choice does not establish that the login is currently valid.
    PrivateLogin,
    /// No local configuration/authentication is copied. The ordinary inherited
    /// environment and native managed/project configuration still apply.
    EnvironmentOnly,
    /// The runtime reads the user's ordinary configuration root (login, model,
    /// MCP/Skills and session history) exactly as a terminal would: nothing is
    /// copied and no home variable is overridden. Lab sessions therefore also
    /// appear in the terminal's history. Only Automatic is available until a
    /// restricted launch on this source has been verified.
    DirectLocal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeProfileSelection {
    pub runtime: NativeRuntime,
    pub source: NativeProfileSource,
}

/// Trusted host inputs; the Web layer chooses executable and private paths.
#[derive(Debug, Clone)]
pub struct NativeProfileRequest {
    pub selection: NativeProfileSelection,
    pub workspace: PathBuf,
    /// The Lab-owned private root of this profile. For the three isolated
    /// sources it is also the native home the process reads. DirectLocal never
    /// makes a user's home private: there it is only the Lab support root for
    /// per-launch bridge files and session bindings, kept apart from
    /// `direct_root`.
    pub private_native_root: PathBuf,
    /// The user's ordinary configuration as resolved by the trusted host (see
    /// [`direct_native_source`]); never an HTTP input. Required by DirectLocal
    /// and ignored by the isolated sources.
    pub direct_root: Option<NativeSourceLocation>,
    pub executable: PathBuf,
    pub node_executable: Option<PathBuf>,
    /// None means unprobed. Package metadata must be identified as metadata.
    pub runtime_version: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeProfileConsent {
    pub copy_configuration: bool,
    pub copy_file_credentials: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NativeProfileFileCategory {
    Configuration,
    Tools,
    FileCredentials,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileFilePreview {
    pub source_path: PathBuf,
    pub relative_path: PathBuf,
    pub category: NativeProfileFileCategory,
}

/// What Automatic mode means for every runtime (2026-10-25 user decision).
const AUTOMATIC_BYPASS_NOTE: &str =
    "自动模式使用 Agent 原生免审批；仍到达的原生请求由 Lab 自动批准并记录。";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeCapabilities {
    pub automatic: bool,
    pub fine: bool,
    pub summary_only: bool,
    pub reason: String,
}

impl Default for NativeCapabilities {
    fn default() -> Self {
        Self {
            automatic: true,
            fine: false,
            summary_only: false,
            reason: "未发现 Agent 的原生需审批启动方式。".into(),
        }
    }
}

impl NativeCapabilities {
    /// Adapter support. A normal native approval path does not depend on
    /// whether Lab can intercept every tool; only the no-tool fork is narrower.
    pub fn for_runtime(runtime: NativeRuntime) -> Self {
        match runtime {
            NativeRuntime::Codex => Self {
                automatic: true,
                fine: true,
                summary_only: false,
                reason: format!(
                    "精细模式使用 Codex 原生 untrusted 审批和 workspace-write 沙箱；/btw 不支持。{AUTOMATIC_BYPASS_NOTE}"
                ),
            },
            NativeRuntime::Claude => Self {
                automatic: true,
                fine: true,
                summary_only: true,
                reason: format!(
                    "精细模式使用 Claude Code 默认审批；/btw 通过无工具分叉。{AUTOMATIC_BYPASS_NOTE}"
                ),
            },
        }
    }

    /// The adapter's range for one configuration source. DirectLocal keeps
    /// native approval rules; Claude's native fork can also serve `/btw`.
    pub fn for_source(runtime: NativeRuntime, source: &NativeProfileSource) -> Self {
        match source {
            NativeProfileSource::DirectLocal => {
                let btw = if runtime == NativeRuntime::Claude {
                    "Claude Code 可从本机会话分叉使用 /btw。"
                } else {
                    "此运行时没有无工具的 /btw 分叉。"
                };
                Self {
                    automatic: true,
                    fine: true,
                    summary_only: runtime == NativeRuntime::Claude,
                    reason: format!(
                        "精细模式沿用本机 Agent 的审批规则；{btw}{AUTOMATIC_BYPASS_NOTE}"
                    ),
                }
            }
            _ => Self::for_runtime(runtime),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeProfilePreview {
    pub runtime: NativeRuntime,
    pub source_root: Option<PathBuf>,
    pub private_native_root: PathBuf,
    pub files: Vec<ProfileFilePreview>,
    pub notes: Vec<String>,
    pub capabilities: NativeCapabilities,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeSourceLocation {
    pub source_root: PathBuf,
    pub global_config_file: Option<PathBuf>,
}

fn home_variable(runtime: NativeRuntime) -> &'static str {
    match runtime {
        NativeRuntime::Codex => "CODEX_HOME",
        NativeRuntime::Claude => "CLAUDE_CONFIG_DIR",
    }
}

/// Uses environment path names only, without reading or testing authentication.
pub fn suggested_native_source(runtime: NativeRuntime) -> Option<NativeSourceLocation> {
    let home =
        std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let explicit = std::env::var_os(home_variable(runtime)).map(PathBuf::from);
    native_location(runtime, home, explicit)
}

/// The ordinary configuration root a terminal's `claude`/`codex` reads, from
/// an injected discovery environment (the launcher's, or a test's synthetic
/// one): the absolute `CLAUDE_CONFIG_DIR`/`CODEX_HOME`, else `.claude`/`.codex`
/// in the home. Claude's user-level global file sits in that directory when it
/// is explicit, else in the home. Nothing is read; `None` when no absolute root
/// can be named, including an explicitly relative home variable.
pub fn direct_native_source(
    runtime: NativeRuntime,
    environment: &DiscoveryEnvironment,
) -> Option<NativeSourceLocation> {
    native_location(
        runtime,
        environment.home.clone(),
        environment.variables.get(home_variable(runtime)).cloned(),
    )
}

fn native_location(
    runtime: NativeRuntime,
    home: Option<PathBuf>,
    explicit: Option<PathBuf>,
) -> Option<NativeSourceLocation> {
    let home = home.filter(|path| path.is_absolute());
    let explicit = explicit.filter(|path| !path.as_os_str().is_empty());
    if explicit.as_ref().is_some_and(|path| !path.is_absolute()) {
        // An explicitly configured relative home is not the default home.
        // Ask the host for its resolved source instead of suggesting a different
        // account/configuration path without telling the user.
        return None;
    }
    match runtime {
        NativeRuntime::Codex => Some(NativeSourceLocation {
            source_root: explicit.or_else(|| home.map(|path| path.join(".codex")))?,
            global_config_file: None,
        }),
        NativeRuntime::Claude => {
            if let Some(root) = explicit {
                Some(NativeSourceLocation {
                    global_config_file: Some(root.join(".claude.json")),
                    source_root: root,
                })
            } else {
                let home = home?;
                Some(NativeSourceLocation {
                    global_config_file: Some(home.join(".claude.json")),
                    source_root: home.join(".claude"),
                })
            }
        }
    }
}

/// No filesystem contents are read here, including when a source is missing.
/// Selected optional files are copied when present, not guessed as a login.
pub fn preview_native_profile(
    request: &NativeProfileRequest,
) -> Result<NativeProfilePreview, NativeProfileError> {
    validate_request_paths(request)?;
    let mut files = Vec::new();
    let (source_root, notes) = match &request.selection.source {
        NativeProfileSource::CopyLocal {
            source_root,
            global_config_file,
            include_tools,
            copy_file_credentials,
        } => {
            for (name, category) in selected_entries(
                request.selection.runtime,
                *include_tools,
                *copy_file_credentials,
            ) {
                files.push(ProfileFilePreview {
                    source_path: source_root.join(name),
                    relative_path: name.into(),
                    category,
                });
            }
            if let Some(source_path) = global_config_file {
                files.push(ProfileFilePreview {
                    source_path: source_path.clone(),
                    relative_path: ".claude.json (selected keys only)".into(),
                    category: NativeProfileFileCategory::Configuration,
                });
            }
            let mut notes = vec![
                "将所选配置复制到此 Lab 私有目录；不改原文件，不导入历史会话或项目信任。".into(),
                "配置可能包含内嵌密钥、MCP 环境变量或认证辅助命令；确认复制也包含这些内容。".into(),
                "已识别的相对文件引用按原配置位置保留；外部引用仍会访问原资源。".into(),
            ];
            notes.push(if *copy_file_credentials {
                match request.selection.runtime {
                    NativeRuntime::Codex => "文件认证需要单独同意，复制后使用私有认证文件；系统钥匙串不迁移，启动后再确认登录是否有效。".into(),
                    NativeRuntime::Claude => "文件认证需要单独同意；系统钥匙串不迁移，启动后再确认登录是否有效。".into(),
                }
            } else {
                "不复制专用认证文件；若现有配置与环境无法认证，请在所示私有位置使用官方登录。".into()
            });
            if !include_tools {
                notes.push("未选择个人工具资产；现有配置里的外部工具引用仍保留。".into());
            }
            (Some(source_root.clone()), notes)
        }
        NativeProfileSource::PrivateLogin => (
            None,
            vec![
                "直接使用所示 Lab 私有目录中的配置；尚未登录时，请在此位置完成 Agent 的官方登录。"
                    .into(),
            ],
        ),
        NativeProfileSource::EnvironmentOnly => (
            None,
            vec![
                "沿用启动 PrismLab 时的环境和项目/组织级配置，不复制个人配置或认证文件。".into(),
                "若仍缺少认证，请在所示 Lab 私有目录使用 Agent 的官方登录。".into(),
            ],
        ),
        NativeProfileSource::DirectLocal => {
            let direct = request
                .direct_root
                .as_ref()
                .ok_or(NativeProfileError::InvalidSource)?;
            (
                Some(direct.source_root.clone()),
                vec![
                    "直接使用所示本机配置目录中的登录、模型、MCP/Skills 与会话记录，和普通终端相同；不复制文件，也不改写或重定向本机配置。".into(),
                    "此会话也在终端历史中；若已在终端打开，请先退出该会话再由 Lab 恢复。Lab 只按登记的原生会话 ID 恢复自己创建的会话，不导入或接管终端会话。".into(),
                    "Lab 工具只在每次启动时临时提供（不写入本机 MCP 配置）；临时文件放在所示 Lab 位置，进程关闭后删除。".into(),
                    "“管理渠道”写入的本机渠道/模型会影响此来源的实例：运行中的实例需要重启才加载新配置。".into(),
                ],
            )
        }
    };
    Ok(NativeProfilePreview {
        runtime: request.selection.runtime,
        source_root,
        private_native_root: request.private_native_root.clone(),
        files,
        notes,
        capabilities: NativeCapabilities::for_source(
            request.selection.runtime,
            &request.selection.source,
        ),
    })
}

fn selected_entries(
    runtime: NativeRuntime,
    include_tools: bool,
    credentials: bool,
) -> Vec<(&'static str, NativeProfileFileCategory)> {
    use NativeProfileFileCategory::{Configuration, FileCredentials, Tools};
    let mut result = match runtime {
        NativeRuntime::Codex => vec![
            ("config.toml", Configuration),
            ("AGENTS.md", Configuration),
            ("AGENTS.override.md", Configuration),
        ],
        NativeRuntime::Claude => vec![
            ("settings.json", Configuration),
            ("CLAUDE.md", Configuration),
        ],
    };
    if include_tools {
        result.extend(match runtime {
            NativeRuntime::Codex => vec![("skills", Tools), ("rules", Tools), ("prompts", Tools)],
            NativeRuntime::Claude => vec![
                ("skills", Tools),
                ("rules", Tools),
                ("commands", Tools),
                ("agents", Tools),
                ("output-styles", Tools),
                ("plugins", Tools),
            ],
        });
    }
    if credentials {
        result.push((
            match runtime {
                NativeRuntime::Codex => "auth.json",
                NativeRuntime::Claude => ".credentials.json",
            },
            FileCredentials,
        ));
    }
    result
}

#[derive(Clone)]
pub struct PreparedNativeProfile {
    runtime: NativeRuntime,
    executable: PathBuf,
    prefix_arguments: Vec<OsString>,
    workspace: PathBuf,
    /// Lab-owned: the native home of an isolated source, or only the Lab
    /// support root of DirectLocal.
    private_native_root: PathBuf,
    /// DirectLocal: the user's ordinary configuration the process reads.
    direct: Option<NativeSourceLocation>,
    runtime_version: Option<String>,
    use_file_auth: bool,
    /// The launch loads none of the MCP servers of the Agent's own
    /// configuration (`with_native_mcp_on_demand`).
    native_mcp_on_demand: bool,
}

impl fmt::Debug for PreparedNativeProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedNativeProfile")
            .field("runtime", &self.runtime)
            .finish_non_exhaustive()
    }
}

/// All source reads happen after this method has checked both consent fields.
/// An existing matching profile is reused; changed selections need a new root.
/// DirectLocal needs no consent: it copies nothing, writes no manifest and
/// only creates its separate Lab support root.
pub fn prepare_native_profile(
    request: &NativeProfileRequest,
    consent: &NativeProfileConsent,
) -> Result<PreparedNativeProfile, NativeProfileError> {
    validate_request_paths(request)?;
    if let NativeProfileSource::CopyLocal {
        copy_file_credentials,
        ..
    } = request.selection.source
    {
        if !consent.copy_configuration {
            return Err(NativeProfileError::ConfigurationConsentRequired);
        }
        if copy_file_credentials && !consent.copy_file_credentials {
            return Err(NativeProfileError::CredentialConsentRequired);
        }
    }
    let workspace = canonical_directory(&request.workspace)?;
    let executable = resolve_native_executable(
        request.selection.runtime,
        &request.executable,
        request.node_executable.as_deref(),
    )?;
    let direct = match request.selection.source {
        NativeProfileSource::DirectLocal => request.direct_root.clone(),
        _ => None,
    };
    let private_native_root = match &direct {
        Some(direct) => files::prepare_direct(request, direct, &workspace)?,
        None => prepare_files(request, &workspace)?,
    };
    let use_file_auth = request.selection.runtime == NativeRuntime::Codex
        && matches!(
            request.selection.source,
            NativeProfileSource::CopyLocal {
                copy_file_credentials: true,
                ..
            }
        )
        && private_native_root.join("auth.json").is_file();
    let (program, prefix_arguments) = executable.parts()?;
    Ok(PreparedNativeProfile {
        runtime: request.selection.runtime,
        executable: program,
        prefix_arguments,
        workspace,
        private_native_root,
        direct,
        runtime_version: request
            .runtime_version
            .clone()
            .or(executable.runtime_version),
        use_file_auth,
        native_mcp_on_demand: false,
    })
}

fn validate_request_paths(request: &NativeProfileRequest) -> Result<(), NativeProfileError> {
    for path in [
        &request.workspace,
        &request.private_native_root,
        &request.executable,
    ] {
        check_absolute(path)?;
    }
    check_separate(&request.workspace, &request.private_native_root)?;
    if let Some(node) = &request.node_executable {
        check_absolute(node)?;
    }
    if let NativeProfileSource::CopyLocal {
        source_root,
        global_config_file,
        ..
    } = &request.selection.source
    {
        check_absolute(source_root)?;
        check_separate(source_root, &request.private_native_root)?;
        if let Some(path) = global_config_file {
            check_absolute(path)?;
            if request.selection.runtime != NativeRuntime::Claude {
                return Err(NativeProfileError::InvalidSource);
            }
        }
    }
    if request.selection.source == NativeProfileSource::DirectLocal {
        let direct = request
            .direct_root
            .as_ref()
            .ok_or(NativeProfileError::InvalidSource)?;
        check_absolute(&direct.source_root)?;
        // The Lab support root is never the user's home or inside it, and the
        // user's configuration (which may hold credentials) is never inside a
        // shared Project workspace or the other way around.
        check_separate(&direct.source_root, &request.private_native_root)?;
        check_separate(&direct.source_root, &request.workspace)?;
        match (&direct.global_config_file, request.selection.runtime) {
            (Some(path), NativeRuntime::Claude) => {
                check_absolute(path)?;
                if path.file_name().and_then(|name| name.to_str()) != Some(".claude.json") {
                    return Err(NativeProfileError::InvalidSource);
                }
                check_separate(path, &request.private_native_root)?;
                check_separate(path, &request.workspace)?;
            }
            (None, _) => {}
            (Some(_), NativeRuntime::Codex) => return Err(NativeProfileError::InvalidSource),
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeExecutable {
    /// Native binary or the official package's JS entrypoint; never a shell shim.
    pub executable: PathBuf,
    pub node_executable: Option<PathBuf>,
    pub runtime_version: Option<String>,
}

impl NativeExecutable {
    fn parts(&self) -> Result<(PathBuf, Vec<OsString>), NativeProfileError> {
        if let Some(node) = &self.node_executable {
            let script = native_cli_path(&self.executable);
            // Canonical paths remain the stored identity. Node's Windows entry
            // loader cannot consume the verbatim path returned by canonicalize.
            // Use its ordinary spelling only when it resolves to the same file.
            if script != self.executable && fs::canonicalize(&script)? != self.executable {
                return Err(NativeProfileError::UnsupportedExecutable);
            }
            Ok((node.clone(), vec![script.into_os_string()]))
        } else {
            Ok((self.executable.clone(), Vec::new()))
        }
    }
}

/// The ordinary drive/UNC spelling of a verbatim (`\\?\`) Windows path; other
/// paths and platforms are returned unchanged. Callers confirm it resolves to
/// the same file before handing it to a native program.
pub(crate) fn native_cli_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};

        let mut components = path.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return path.to_path_buf();
        };
        let mut ordinary = match prefix.kind() {
            Prefix::VerbatimDisk(drive) => PathBuf::from(format!("{}:", char::from(drive))),
            Prefix::VerbatimUNC(server, share) => {
                let mut root = OsString::from(r"\\");
                root.push(server);
                root.push(r"\");
                root.push(share);
                PathBuf::from(root)
            }
            _ => return path.to_path_buf(),
        };
        for component in components {
            ordinary.push(component.as_os_str());
        }
        ordinary
    }
    #[cfg(not(windows))]
    path.to_path_buf()
}

/// Locates files/package metadata only. It never runs --version or a login check.
pub fn discover_native_executable(
    runtime: NativeRuntime,
) -> Result<NativeExecutable, NativeProfileError> {
    discover_native_executable_in(
        runtime,
        &DiscoveryEnvironment {
            path: std::env::var_os("PATH")
                .map(|value| std::env::split_paths(&value).collect())
                .unwrap_or_default(),
            home: std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(PathBuf::from),
            appdata: std::env::var_os("APPDATA").map(PathBuf::from),
            ..DiscoveryEnvironment::default()
        },
    )
}

/// Dedicated Claude/Codex discovery using the same refreshed search snapshot
/// as catalog Agents. Existing first-candidate/error semantics are preserved;
/// only the trusted caller determines the search directories and native roots.
pub fn discover_native_executable_in(
    runtime: NativeRuntime,
    environment: &DiscoveryEnvironment,
) -> Result<NativeExecutable, NativeProfileError> {
    if let Some(executable) =
        environment
            .variables
            .get(&crate::agent_config::manual_executable_path_key(
                native_catalog_id(runtime),
            ))
    {
        // Use the same strict resolver as a discovered candidate. An explicit
        // path is authoritative: a stale choice must not select another CLI.
        return resolve_native_executable_from_environment(runtime, executable, None, environment);
    }
    let mut directories = environment.path.clone();
    if let Some(home) = &environment.home {
        directories.push(home.join(".local/bin"));
    }
    if cfg!(windows)
        && let Some(appdata) = &environment.appdata
    {
        directories.push(appdata.join("npm"));
    }
    let catalog = builtin_catalog().map_err(|_| NativeProfileError::InvalidConfiguration)?;
    let entry = catalog
        .get(native_catalog_id(runtime))
        .ok_or(NativeProfileError::InvalidConfiguration)?;
    for candidate in
        executable_candidates(&entry.executable_names, directories, environment.platform)
    {
        match std::fs::metadata(&candidate) {
            Ok(metadata) if metadata.is_file() => {
                // Keep first-candidate/error semantics and search roots.
                return resolve_native_executable_from_environment(
                    runtime,
                    &candidate,
                    None,
                    environment,
                );
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(NativeProfileError::Io(error.kind())),
        }
    }
    Err(NativeProfileError::ExecutableMissing)
}

/// Resolves known npm installation layout without evaluating shim text or a shell.
pub fn resolve_native_executable(
    runtime: NativeRuntime,
    executable: &Path,
    node: Option<&Path>,
) -> Result<NativeExecutable, NativeProfileError> {
    let environment = DiscoveryEnvironment {
        path: std::env::var_os("PATH")
            .map(|value| std::env::split_paths(&value).collect())
            .unwrap_or_default(),
        ..DiscoveryEnvironment::default()
    };
    resolve_native_executable_from_environment(runtime, executable, node, &environment)
}

fn resolve_native_executable_from_environment(
    runtime: NativeRuntime,
    executable: &Path,
    node: Option<&Path>,
    environment: &DiscoveryEnvironment,
) -> Result<NativeExecutable, NativeProfileError> {
    check_absolute(executable)?;
    if !executable.is_file() {
        return Err(NativeProfileError::ExecutableMissing);
    }
    let catalog = builtin_catalog().map_err(|_| NativeProfileError::InvalidConfiguration)?;
    let entry = catalog
        .get(native_catalog_id(runtime))
        .ok_or(NativeProfileError::InvalidConfiguration)?;
    let expected = match runtime {
        NativeRuntime::Codex => "bin/codex.js",
        NativeRuntime::Claude => "cli.js",
    };
    let resolved = resolve_legacy_executable(entry, executable, node, environment, expected)
        .map_err(native_search_error)?;
    Ok(NativeExecutable {
        executable: resolved.executable,
        node_executable: resolved.node_executable,
        runtime_version: resolved
            .package_version
            .map(|version| format!("npm package {version} (native version unprobed)")),
    })
}

fn native_catalog_id(runtime: NativeRuntime) -> &'static str {
    match runtime {
        NativeRuntime::Codex => "codex",
        NativeRuntime::Claude => "claude",
    }
}

fn native_search_error(error: ExecutableSearchError) -> NativeProfileError {
    match error {
        ExecutableSearchError::AbsolutePathRequired => NativeProfileError::AbsolutePathRequired,
        ExecutableSearchError::ExecutableMissing => NativeProfileError::ExecutableMissing,
        ExecutableSearchError::UnsupportedExecutable => NativeProfileError::UnsupportedExecutable,
        ExecutableSearchError::NodeMissing => NativeProfileError::NodeMissing,
        ExecutableSearchError::InvalidMetadata => NativeProfileError::InvalidConfiguration,
        ExecutableSearchError::MetadataTooLarge => NativeProfileError::ConfigurationTooLarge,
        ExecutableSearchError::UnsafeMetadata => NativeProfileError::LinkedPath,
        ExecutableSearchError::VersionProbeFailed => NativeProfileError::VersionProbeFailed,
        ExecutableSearchError::StartupClosureUnconfirmed(id) => {
            NativeProfileError::StartupClosureUnconfirmed(id)
        }
        ExecutableSearchError::Io(kind) => NativeProfileError::Io(kind),
    }
}

fn validate_native_program(path: &Path) -> Result<(), NativeProfileError> {
    check_absolute(path)?;
    if !path.is_file() {
        return Err(NativeProfileError::ExecutableMissing);
    }
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    if (cfg!(windows) && !extension.eq_ignore_ascii_case("exe"))
        || ["cmd", "ps1", "bat", "js", "mjs", "cjs", "sh"]
            .iter()
            .any(|value| extension.eq_ignore_ascii_case(value))
    {
        return Err(NativeProfileError::UnsupportedExecutable);
    }
    Ok(())
}

#[derive(Clone)]
pub struct NativeBridgeConfig {
    pub executable: PathBuf,
    pub url: String,
    pub token: String,
}

impl fmt::Debug for NativeBridgeConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NativeBridgeConfig(<redacted>)")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum NativeSessionMode {
    Create {
        native_session: Option<String>,
    },
    Resume {
        native_session: String,
    },
    /// Claude-only restricted (`SummaryOnly`) one-shot fork from a validated
    /// source native session into a distinct Lab-owned UUID without modifying
    /// the source transcript (used for `/btw` read-only side questions).
    Fork {
        source_native_session: String,
        native_session: String,
    },
}

impl fmt::Debug for NativeSessionMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Create { .. } => "Create",
            Self::Resume { .. } => "Resume(<redacted>)",
            Self::Fork { .. } => "Fork(<redacted>)",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeControlMode {
    Automatic,
    Fine,
    SummaryOnly,
}

/// Claude Code's Automatic-mode arguments (2026-10-25 user decision: Automatic
/// runs natively without approval prompts). It replaces the stdio permission
/// prompt tool; the Lab bridge is still injected. Evidence: the catalog's
/// `claude` `control.auto_bypass`, which records these exact arguments.
pub const CLAUDE_AUTOMATIC_BYPASS: [&str; 2] = ["--permission-mode", "bypassPermissions"];

/// Codex app-server thread options of Automatic mode, the equivalent of
/// `--dangerously-bypass-approvals-and-sandbox`: no approvals and no sandbox.
/// Evidence: the catalog's `codex` `control.auto_bypass`.
pub const CODEX_AUTOMATIC_BYPASS: [(&str, &str); 2] = [
    ("approvalPolicy", "never"),
    ("sandbox", "danger-full-access"),
];

#[derive(Clone)]
pub struct NativeLaunchRequest {
    pub bridge: NativeBridgeConfig,
    pub session: NativeSessionMode,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub reasoning_native_reset: bool,
    pub control: NativeControlMode,
    /// Only Claude Fine supports an explicit unique subset of Read, Edit,
    /// Bash and PowerShell. An empty subset keeps only the Lab MCP tools;
    /// selection never grants permission to execute a tool. None preserves
    /// the mode's existing tool policy.
    pub restricted_builtin_tools: Option<Vec<String>>,
    /// The Lab session that owns this launch. DirectLocal requires it: a new
    /// native session is bound to the configuration root it starts in, and a
    /// resume elsewhere is refused instead of failing inside the Agent. The
    /// isolated sources keep their session inside their own private root and
    /// ignore it.
    pub lab_session: Option<String>,
    /// Codex only: the model provider the thread must use, sent as the
    /// thread request's explicit `modelProvider` (CONFIG DESIGN §6.3). A cold
    /// `thread/resume` without a model/provider override restores the
    /// provider and model the thread was created with; the caller sets this,
    /// with the approved `model`, only for a Lab channel applied without drift
    /// to the configuration this process reads. `None` keeps the native
    /// resolution. A provider identifier, never a URL or credential.
    pub model_provider: Option<String>,
}

impl fmt::Debug for NativeLaunchRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeLaunchRequest")
            .field("session", &self.session)
            .field("control", &self.control)
            .finish_non_exhaustive()
    }
}

#[derive(Clone)]
pub struct NativeLaunchParts {
    pub runtime: NativeRuntime,
    pub executable: PathBuf,
    pub args: Vec<OsString>,
    pub env: Vec<(OsString, OsString)>,
    pub cwd: PathBuf,
    /// Lab-owned private state of this launch (`ChannelLaunch.private_state`):
    /// the native home of an isolated source, only the Lab support root of
    /// DirectLocal.
    pub private_native_root: PathBuf,
    /// The configuration root the native process reads: the private root of
    /// an isolated source, the user's ordinary root for DirectLocal.
    pub native_config_root: PathBuf,
    pub runtime_version: Option<String>,
    pub session: NativeSessionMode,
    pub capabilities: NativeCapabilities,
    pub codex_thread_options: Map<String, Value>,
    /// Keep until this owned process tree exits, then delete this exact file.
    /// Each launch has a distinct file, even when profiles are shared.
    pub bridge_config_file: Option<PathBuf>,
    /// Restricted-mode model/provider/auth settings; same lifetime as bridge.
    /// Never publish this file or its contents in a transcript/export.
    pub control_config_file: Option<PathBuf>,
    /// Set by the same producer that adds the native tool flags/configuration.
    pub tool_projection: crate::LaunchToolProjection,
}

impl NativeLaunchParts {
    /// Session-only overrides. A restricted launch retains its existing private
    /// settings (including permissions) rather than appending another --settings.
    pub fn apply_model_controls(
        &mut self,
        service_tier: Option<Option<&str>>,
        fast_mode: Option<bool>,
        ultracode: Option<bool>,
    ) -> Result<(), NativeProfileError> {
        match self.runtime {
            NativeRuntime::Codex => {
                if fast_mode.is_some() || ultracode.is_some() {
                    return Err(NativeProfileError::InvalidConfiguration);
                }
                if let Some(tier) = service_tier {
                    let tier = tier
                        .map(|tier| {
                            crate::agent_config::native_models::codex_service_tier(tier)
                                .ok_or(NativeProfileError::InvalidConfiguration)
                        })
                        .transpose()?;
                    self.codex_thread_options
                        .insert("serviceTier".into(), json!(tier));
                }
            }
            NativeRuntime::Claude => {
                if service_tier.is_some() {
                    return Err(NativeProfileError::InvalidConfiguration);
                }
                if fast_mode.is_none() && ultracode.is_none() {
                    return Ok(());
                }
                let previous = self.control_config_file.clone();
                let mut settings = match &previous {
                    Some(path) => files::control_settings(path)?,
                    None => json!({}),
                };
                if let Some(value) = fast_mode {
                    settings["fastMode"] = json!(value);
                }
                if let Some(value) = ultracode {
                    settings["ultracode"] = json!(value);
                }
                if let Some(previous) = previous {
                    let index = self
                        .args
                        .iter()
                        .position(|arg| arg == "--settings")
                        .ok_or(NativeProfileError::InvalidConfiguration)?;
                    if self.args.get(index + 1)
                        != Some(&native_cli_path(&previous).into_os_string())
                    {
                        return Err(NativeProfileError::InvalidConfiguration);
                    }
                    let path = files::write_control_config(&self.private_native_root, &settings)?;
                    self.args[index + 1] = native_cli_path(&path).into_os_string();
                    self.control_config_file = Some(path);
                    let _ = std::fs::remove_file(previous);
                } else {
                    // Only public boolean settings are placed on argv.
                    self.args
                        .extend([OsString::from("--settings"), settings.to_string().into()]);
                }
                let mut required = Vec::new();
                if ultracode == Some(true) {
                    required.extend(["effort", "xhigh_effort", "max_effort"]);
                }
                if fast_mode == Some(true) {
                    required.push("fast_mode");
                }
                if !required.is_empty() {
                    self.ensure_claude_model_capabilities(&required);
                }
            }
        }
        Ok(())
    }

    fn ensure_claude_model_capabilities(&mut self, required_caps: &[&str]) {
        if self.runtime != NativeRuntime::Claude || required_caps.is_empty() {
            return;
        }
        let settings = read_json(&self.native_config_root.join("settings.json"))
            .ok()
            .flatten();
        let settings_env = settings
            .as_ref()
            .and_then(|doc| doc.get("env"))
            .and_then(Value::as_object);
        let arg_model = self.args.windows(2).find_map(|pair| {
            (pair[0] == "--model")
                .then(|| pair[1].to_str().map(str::to_owned))
                .flatten()
        });
        let raw_model = arg_model.or_else(|| {
            settings_env
                .and_then(|env| env.get("ANTHROPIC_MODEL"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| {
                    settings
                        .as_ref()
                        .and_then(|doc| doc.get("model"))
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
        });
        let Some(raw_model) = raw_model else {
            return;
        };
        let resolved_model = match raw_model.as_str() {
            "sonnet" => settings_env
                .and_then(|env| env.get("ANTHROPIC_DEFAULT_SONNET_MODEL"))
                .and_then(Value::as_str)
                .unwrap_or(&raw_model),
            "opus" => settings_env
                .and_then(|env| env.get("ANTHROPIC_DEFAULT_OPUS_MODEL"))
                .and_then(Value::as_str)
                .unwrap_or(&raw_model),
            "haiku" => settings_env
                .and_then(|env| env.get("ANTHROPIC_DEFAULT_HAIKU_MODEL"))
                .and_then(Value::as_str)
                .unwrap_or(&raw_model),
            other => other,
        };
        let Some(model_key) = canonical_claude_capability_model(resolved_model) else {
            return;
        };
        let is_direct = !self.env.iter().any(|(key, _)| key == "CLAUDE_CONFIG_DIR");
        let existing = self
            .env
            .iter()
            .find(|(key, _)| key == "CLAUDE_CODE_MODEL_CAPABILITIES")
            .and_then(|(_, val)| val.to_str().map(str::to_owned))
            .or_else(|| {
                settings_env
                    .and_then(|env| env.get("CLAUDE_CODE_MODEL_CAPABILITIES"))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .or_else(|| {
                is_direct
                    .then(|| std::env::var("CLAUDE_CODE_MODEL_CAPABILITIES").ok())
                    .flatten()
            });
        let Some(merged) =
            merge_claude_model_capabilities(existing.as_deref(), &model_key, required_caps)
        else {
            return;
        };
        if let Some((_, val)) = self
            .env
            .iter_mut()
            .find(|(key, _)| key == "CLAUDE_CODE_MODEL_CAPABILITIES")
        {
            *val = OsString::from(merged);
        } else {
            self.env
                .push(("CLAUDE_CODE_MODEL_CAPABILITIES".into(), merged.into()));
        }
    }
}

/// Canonical model pattern for `CLAUDE_CODE_MODEL_CAPABILITIES`: strips `[...]`
/// suffix (e.g. `[1m]`), lowercases, replaces `.` with `-` ONLY for Claude
/// models (`claude-*`), and preserves literal dots for non-Claude IDs like
/// `auto/deepseek-v4.1-flash`.
pub(crate) fn canonical_claude_capability_model(model: &str) -> Option<String> {
    let stripped = model.split('[').next()?.trim().to_ascii_lowercase();
    if stripped.is_empty()
        || stripped.contains([';', '=', ','])
        || stripped.ends_with('*')
        || stripped.chars().any(char::is_control)
    {
        return None;
    }
    let tail = stripped.rsplit('/').next().unwrap_or(&stripped);
    if tail.contains("claude-") {
        Some(stripped.replace('.', "-"))
    } else {
        Some(stripped)
    }
}

/// Merges `required_caps` for `model_key` into an existing
/// `CLAUDE_CODE_MODEL_CAPABILITIES` value, placing the active model first and
/// keeping the total length within Claude Code's 8000-byte limit.
pub(crate) fn merge_claude_model_capabilities(
    existing: Option<&str>,
    model_key: &str,
    required_caps: &[&str],
) -> Option<String> {
    const MAX_LEN: usize = 8000;
    if model_key.is_empty()
        || model_key.contains([';', '=', ','])
        || model_key.chars().any(char::is_control)
        || required_caps.is_empty()
    {
        return None;
    }
    let mut active_caps: Vec<String> = Vec::new();
    let mut others: Vec<(String, Vec<String>)> = Vec::new();
    if let Some(raw) = existing {
        for entry in raw.split(';') {
            let Some((pat, vals)) = entry.split_once('=') else {
                continue;
            };
            let pat = pat.trim();
            if pat.is_empty() || pat.chars().any(char::is_control) {
                continue;
            }
            let parsed: Vec<String> = vals
                .split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty() && !v.chars().any(char::is_control))
                .map(str::to_owned)
                .collect();
            if parsed.is_empty() {
                continue;
            }
            if pat.eq_ignore_ascii_case(model_key) {
                for cap in parsed {
                    if !active_caps.iter().any(|c| c == &cap) {
                        active_caps.push(cap);
                    }
                }
            } else if !others.iter().any(|(k, _)| k.eq_ignore_ascii_case(pat)) {
                others.push((pat.to_owned(), parsed));
            }
        }
    }
    for &cap in required_caps {
        if !active_caps.iter().any(|c| c == cap) {
            active_caps.push(cap.to_owned());
        }
    }
    // Order known capability tokens deterministically while keeping any custom ones.
    const ORDER: &[&str] = &["effort", "xhigh_effort", "max_effort", "fast_mode"];
    active_caps.sort_by_key(|cap| {
        ORDER
            .iter()
            .position(|known| *known == cap.as_str())
            .unwrap_or(ORDER.len())
    });
    let first = format!("{model_key}={}", active_caps.join(","));
    if first.len() > MAX_LEN {
        return None;
    }
    let mut out = first;
    for (pat, caps) in others {
        let seg = format!("{pat}={}", caps.join(","));
        if out.len() + 1 + seg.len() > MAX_LEN {
            break;
        }
        out.push(';');
        out.push_str(&seg);
    }
    Some(out)
}

impl fmt::Debug for NativeLaunchParts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeLaunchParts")
            .field("runtime", &self.runtime)
            .field("session", &self.session)
            .finish_non_exhaustive()
    }
}

impl PreparedNativeProfile {
    /// The session starts without the MCP servers of the Agent's own
    /// configuration: only the Lab bridge is loaded, and the servers the user
    /// allowed are reached through it when a task needs one, from one Lab-run
    /// instance instead of one per session. Nothing is written to the Agent's
    /// configuration: Claude Code is told to read MCP servers from the Lab's
    /// file only, Codex gets a launch-time override that turns each
    /// configured server off. The restricted control modes already start
    /// without them.
    pub fn with_native_mcp_on_demand(mut self) -> Self {
        self.native_mcp_on_demand = true;
        self
    }

    /// Derive an isolated resource home from the already-authorized Lab profile,
    /// preserving its private authentication/configuration without touching the user's home.
    pub fn for_pinned_run(&self, destination: &Path) -> Result<Self, NativeProfileError> {
        if self.direct.is_some() || self.runtime != NativeRuntime::Codex {
            return Err(NativeProfileError::ControlNotSupported);
        }
        let request = NativeProfileRequest {
            selection: NativeProfileSelection {
                runtime: self.runtime,
                source: NativeProfileSource::CopyLocal {
                    source_root: self.private_native_root.clone(),
                    global_config_file: None,
                    include_tools: true,
                    copy_file_credentials: true,
                },
            },
            workspace: self.workspace.clone(),
            private_native_root: destination.into(),
            direct_root: None,
            executable: self.executable.clone(),
            node_executable: None,
            runtime_version: self.runtime_version.clone(),
        };
        // The executable may be an npm entrypoint. Preserve the already resolved
        // process fields instead of trying to reinterpret it as a new install.
        let root = prepare_files(&request, &self.workspace)?;
        let use_file_auth = self.use_file_auth || root.join("auth.json").is_file();
        Ok(Self {
            runtime: self.runtime,
            executable: self.executable.clone(),
            prefix_arguments: self.prefix_arguments.clone(),
            workspace: self.workspace.clone(),
            private_native_root: root,
            direct: None,
            runtime_version: self.runtime_version.clone(),
            use_file_auth,
            // A pinned run adds the selected resources to the inherited ones.
            native_mcp_on_demand: false,
        })
    }
    /// Adds captured resources only to this validated Lab-owned Codex profile.
    pub fn project_pinned_resources(
        &self,
        resources: &crate::agent_config::resources::CapturedResources,
    ) -> Result<crate::agent_config::resources::PreparedResources, NativeProfileError> {
        if self.runtime != NativeRuntime::Codex || self.direct.is_some() {
            return Err(NativeProfileError::ControlNotSupported);
        }
        resources
            .project_codex(&self.private_native_root)
            .map_err(|_| NativeProfileError::InvalidConfiguration)
    }
    /// The Lab-owned private root: for the isolated sources also the native
    /// home; for DirectLocal only the Lab support root (see
    /// [`Self::native_config_root`]).
    pub fn private_native_root(&self) -> &Path {
        &self.private_native_root
    }

    /// The configuration root the native process reads.
    pub fn native_config_root(&self) -> &Path {
        self.direct
            .as_ref()
            .map_or(&self.private_native_root, |direct| &direct.source_root)
    }

    fn adapter_capabilities(&self) -> NativeCapabilities {
        if self.direct.is_some() {
            NativeCapabilities::for_source(self.runtime, &NativeProfileSource::DirectLocal)
        } else {
            NativeCapabilities::for_runtime(self.runtime)
        }
    }

    pub fn capabilities(&self) -> Result<NativeCapabilities, NativeProfileError> {
        Ok(self.adapter_capabilities())
    }

    /// Does not spawn an Agent. The owner separately authorizes model calls,
    /// registers the session and checks exact resume identity.
    pub fn launch_parts(
        &self,
        request: &NativeLaunchRequest,
    ) -> Result<NativeLaunchParts, NativeProfileError> {
        control::validate_fork_control(self.runtime, request)?;
        control::validate_builtin_selection(self.runtime, request)?;
        if request.control == NativeControlMode::SummaryOnly
            && self.runtime != NativeRuntime::Claude
        {
            return Err(NativeProfileError::ControlNotSupported);
        }
        if request.control != NativeControlMode::SummaryOnly {
            validate_bridge(&request.bridge)?;
        }
        validate_session(self.runtime, &request.session)?;
        if request
            .model
            .as_ref()
            .is_some_and(|model| model.trim().is_empty() || model.chars().any(char::is_control))
        {
            return Err(NativeProfileError::InvalidModel);
        }
        if let Some(provider) = &request.model_provider
            && (self.runtime != NativeRuntime::Codex || !provider_identifier(provider))
        {
            return Err(NativeProfileError::InvalidModel);
        }
        let runtime_name = match self.runtime {
            NativeRuntime::Codex => "codex",
            NativeRuntime::Claude => "claude",
        };
        if !prismlab_runtime::reasoning::valid_reasoning_effort(
            runtime_name,
            request.reasoning_effort.as_deref(),
        ) {
            return Err(NativeProfileError::InvalidModel);
        }
        let direct_new_session = matches!(
            &request.session,
            NativeSessionMode::Create { .. } | NativeSessionMode::Fork { .. }
        );
        if let Some(direct) = &self.direct {
            files::check_direct_session(
                &self.private_native_root,
                request.lab_session.as_deref(),
                self.runtime,
                &direct.source_root,
                direct_new_session,
            )?;
        }
        let mut parts = NativeLaunchParts {
            runtime: self.runtime,
            executable: self.executable.clone(),
            args: self.prefix_arguments.clone(),
            env: if request.control == NativeControlMode::SummaryOnly {
                vec![]
            } else {
                vec![
                    (
                        "PRISMLAB_BRIDGE_URL".into(),
                        request.bridge.url.clone().into(),
                    ),
                    (
                        "PRISMLAB_BRIDGE_TOKEN".into(),
                        request.bridge.token.clone().into(),
                    ),
                ]
            },
            cwd: self.workspace.clone(),
            private_native_root: self.private_native_root.clone(),
            native_config_root: self.native_config_root().to_path_buf(),
            runtime_version: self.runtime_version.clone(),
            session: request.session.clone(),
            capabilities: self.adapter_capabilities(),
            codex_thread_options: Map::new(),
            bridge_config_file: None,
            control_config_file: None,
            tool_projection: Default::default(),
        };
        match self.runtime {
            NativeRuntime::Codex => self.codex_launch(request, &mut parts)?,
            NativeRuntime::Claude => self.claude_launch(request, &mut parts)?,
        }
        if let (Some(direct), true) = (&self.direct, direct_new_session)
            && let Err(error) = files::bind_direct_session(
                &self.private_native_root,
                request.lab_session.as_deref(),
                self.runtime,
                &direct.source_root,
            )
        {
            if let Some(path) = &parts.bridge_config_file {
                let _ = fs::remove_file(path);
            }
            return Err(error);
        }
        if request.control == NativeControlMode::SummaryOnly
            && let Err(error) = control::apply_summary_only(&self.private_native_root, &mut parts)
        {
            if let Some(path) = &parts.bridge_config_file {
                let _ = fs::remove_file(path);
            }
            return Err(error);
        }
        Ok(parts)
    }

    /// Builds a tool-free (`SummaryOnly`) Claude fork launch for a
    /// one-shot read-only side question (`/btw`) branching from a validated
    /// source native session into a distinct Lab-owned UUID. Never writes a
    /// Lab bridge config or attaches bridge credentials.
    pub fn claude_fork_launch_parts(
        &self,
        source_native_session: String,
        new_native_session: String,
        model: Option<String>,
        reasoning_effort: Option<String>,
        lab_session: Option<String>,
    ) -> Result<NativeLaunchParts, NativeProfileError> {
        self.launch_parts(&NativeLaunchRequest {
            bridge: NativeBridgeConfig {
                executable: PathBuf::new(),
                url: String::new(),
                token: String::new(),
            },
            session: NativeSessionMode::Fork {
                source_native_session,
                native_session: new_native_session,
            },
            model,
            reasoning_effort,
            reasoning_native_reset: false,
            control: NativeControlMode::SummaryOnly,
            restricted_builtin_tools: None,
            lab_session,
            model_provider: None,
        })
    }

    fn codex_launch(
        &self,
        request: &NativeLaunchRequest,
        parts: &mut NativeLaunchParts,
    ) -> Result<(), NativeProfileError> {
        let bridge = json!({"command": request.bridge.executable, "args": [], "env_vars": ["PRISMLAB_BRIDGE_URL", "PRISMLAB_BRIDGE_TOKEN"]});
        // A bounded read of the configuration the process will load; a linked,
        // oversized or unparsable file is refused rather than overridden.
        let config = files::read_toml(&self.native_config_root().join("config.toml"))?;
        if config
            .as_ref()
            .and_then(|value| value.get("mcp_servers"))
            .and_then(|value| value.get("prismlab"))
            .is_some()
        {
            return Err(NativeProfileError::BridgeNameConflict);
        }
        // DirectLocal keeps the user's own home, SQLite and log locations:
        // only this launch's Lab bridge is added, as a CLI-layer override that
        // is never written to the user's config.toml.
        let isolated = if self.direct.is_none() {
            let sqlite = files::owned_directory(&self.private_native_root, "sqlite")?;
            let logs = files::owned_directory(&self.private_native_root, "logs")?;
            Some((sqlite, logs))
        } else {
            None
        };
        let mut overrides = Vec::new();
        if let Some((sqlite, logs)) = &isolated {
            overrides.push(("sqlite_home".to_owned(), json!(sqlite)));
            overrides.push(("log_dir".to_owned(), json!(logs)));
        }
        overrides.push(("mcp_servers.prismlab".to_owned(), bridge));
        // Each server of the configuration is turned off for this launch.
        // The override names a key path split at dots, so a server whose
        // name is not a plain identifier cannot be addressed and is left on.
        let mut external = crate::NativeToolProjection::Inherited;
        if self.native_mcp_on_demand {
            external = crate::NativeToolProjection::Disabled;
            let configured = config
                .as_ref()
                .and_then(|value| value.get("mcp_servers"))
                .and_then(|value| value.as_table());
            for name in configured.into_iter().flat_map(|servers| servers.keys()) {
                let plain = !name.is_empty()
                    && name
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
                if plain {
                    overrides.push((format!("mcp_servers.{name}.enabled"), json!(false)));
                } else {
                    external = crate::NativeToolProjection::Inherited;
                }
            }
        }
        parts.tool_projection = crate::LaunchToolProjection {
            lab_bridge: Some(crate::LabBridgeProjection::Configured),
            external_mcp: Some(external),
            skills: Some(crate::NativeToolProjection::Inherited),
        };
        for (name, value) in overrides {
            let value = toml::Value::try_from(value)
                .map_err(|_| NativeProfileError::InvalidConfiguration)?;
            parts.args.push("-c".into());
            parts.args.push(format!("{name}={value}").into());
        }
        if self.use_file_auth {
            parts.args.push("-c".into());
            parts
                .args
                .push("cli_auth_credentials_store=\"file\"".into());
        }
        parts.args.push("app-server".into());
        if let Some((sqlite, _)) = isolated {
            parts.env.push((
                "CODEX_HOME".into(),
                self.private_native_root.clone().into_os_string(),
            ));
            parts
                .env
                .push(("CODEX_SQLITE_HOME".into(), sqlite.into_os_string()));
        }
        if let Some(model) = &request.model {
            parts
                .codex_thread_options
                .insert("model".into(), json!(model));
        }
        if let Some(effort) = &request.reasoning_effort {
            parts
                .codex_thread_options
                .insert("effort".into(), json!(effort));
        } else if request.reasoning_native_reset {
            parts
                .codex_thread_options
                .insert("_prismlabReasoningReset".into(), json!(true));
        }
        // A typed thread override, not a `-c model_provider=` config layer:
        // the app-server backfills a resumed thread's stored provider/model
        // unless the request itself names one.
        if let Some(provider) = &request.model_provider {
            parts
                .codex_thread_options
                .insert("modelProvider".into(), json!(provider));
        }
        // Automatic is fully unattended: no approvals and no sandbox, on
        // `thread/start` and on every (cold) `thread/resume`, since the same
        // options travel with both requests. Fine explicitly requires native
        // approval even when the user's normal configuration is bypass.
        if request.control == NativeControlMode::Automatic {
            for (key, value) in CODEX_AUTOMATIC_BYPASS {
                parts.codex_thread_options.insert(key.into(), json!(value));
            }
        } else if request.control == NativeControlMode::Fine {
            parts
                .codex_thread_options
                .insert("approvalPolicy".into(), json!("untrusted"));
            parts
                .codex_thread_options
                .insert("sandbox".into(), json!("workspace-write"));
        }
        Ok(())
    }

    fn claude_launch(
        &self,
        request: &NativeLaunchRequest,
        parts: &mut NativeLaunchParts,
    ) -> Result<(), NativeProfileError> {
        // DirectLocal leaves the user's settings (JSONC, possibly with its own
        // CLAUDE_CONFIG_DIR) exactly as the terminal reads them; the Lab bridge
        // environment is carried by this launch's MCP file, not by settings.
        let tmp = match &self.direct {
            None => {
                if let Some(settings) = read_json(&self.private_native_root.join("settings.json"))?
                {
                    files::validate_claude_settings(&settings)?;
                }
                Some(files::owned_directory(&self.private_native_root, "tmp")?)
            }
            Some(_) => None,
        };
        let global = match &self.direct {
            None => read_json(&self.private_native_root.join(".claude.json"))?,
            // Bounded and link-refusing, like every other configuration read.
            Some(direct) => match &direct.global_config_file {
                Some(path) => files::read_global_json(path)?,
                None => None,
            },
        };
        if global
            .as_ref()
            .and_then(|value| value.get("mcpServers"))
            .and_then(|value| value.get("prismlab"))
            .is_some()
            && request.control != NativeControlMode::SummaryOnly
        {
            return Err(NativeProfileError::BridgeNameConflict);
        }
        // The token is kept only in the private file and child environment, never
        // in argv, a shared workspace, Debug output or the source configuration.
        let path = if request.control == NativeControlMode::SummaryOnly {
            None
        } else {
            Some(files::write_bridge_config(
                &self.private_native_root,
                &json!({"mcpServers": {"prismlab": {
                    "type": "stdio", "command": request.bridge.executable, "args": [],
                    "env": {"PRISMLAB_BRIDGE_URL": request.bridge.url, "PRISMLAB_BRIDGE_TOKEN": request.bridge.token}
                }}}),
            )?)
        };
        parts.args.extend(
            [
                "--print",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--include-partial-messages",
                "--replay-user-messages",
            ]
            .into_iter()
            .map(OsString::from),
        );
        // Automatic runs natively without approval prompts and has no prompt
        // tool; the restricted modes keep the stdio approval entry (their
        // `--permission-mode default` is added with the restricted settings).
        let approval: &[&str] = match request.control {
            NativeControlMode::Automatic => &CLAUDE_AUTOMATIC_BYPASS,
            NativeControlMode::Fine => &[
                "--permission-mode",
                "default",
                "--permission-prompt-tool",
                "stdio",
            ],
            NativeControlMode::SummaryOnly => &[
                "--permission-mode",
                "default",
                "--permission-prompt-tool",
                "stdio",
            ],
        };
        parts.args.extend(approval.iter().map(OsString::from));
        // MCP servers come from the Lab's file alone. The restricted modes
        // add the same flag with their settings.
        let lab_only = self.native_mcp_on_demand
            && path.is_some()
            && request.control != NativeControlMode::SummaryOnly;
        if lab_only {
            parts.args.push("--strict-mcp-config".into());
        }
        if let Some(path) = path {
            parts.args.push("--mcp-config".into());
            parts.args.push(path.clone().into_os_string());
            parts.bridge_config_file = Some(path);
        }
        parts.tool_projection = crate::LaunchToolProjection {
            lab_bridge: Some(if parts.bridge_config_file.is_some() {
                crate::LabBridgeProjection::Configured
            } else {
                crate::LabBridgeProjection::Disabled
            }),
            external_mcp: Some(if lab_only {
                crate::NativeToolProjection::Disabled
            } else {
                crate::NativeToolProjection::Inherited
            }),
            skills: Some(crate::NativeToolProjection::Inherited),
        };
        if request.control == NativeControlMode::Fine
            && let Some(tools) = &request.restricted_builtin_tools
        {
            parts
                .args
                .extend(["--tools".into(), tools.join(",").into()]);
        }
        let identity = match &request.session {
            NativeSessionMode::Create {
                native_session: Some(native),
            } => {
                let native = NativeSessionId::new(native.clone())
                    .map_err(|_| NativeProfileError::InvalidSession)?;
                new_session_arguments(&native)
            }
            NativeSessionMode::Resume { native_session } => {
                let native = NativeSessionId::new(native_session.clone())
                    .map_err(|_| NativeProfileError::InvalidSession)?;
                resume_arguments(&native)
            }
            NativeSessionMode::Fork {
                source_native_session,
                native_session,
            } => {
                let source = NativeSessionId::new(source_native_session.clone())
                    .map_err(|_| NativeProfileError::InvalidSession)?;
                let target = NativeSessionId::new(native_session.clone())
                    .map_err(|_| NativeProfileError::InvalidSession)?;
                fork_arguments(&source, &target)
            }
            _ => return Err(NativeProfileError::InvalidSession),
        }
        .map_err(|_| NativeProfileError::InvalidSession)?;
        parts.args.extend(identity.into_iter().map(OsString::from));
        if let Some(model) = &request.model {
            parts.args.push("--model".into());
            parts.args.push(model.into());
        }
        if let Some(effort) = &request.reasoning_effort {
            parts.args.push("--effort".into());
            parts.args.push(effort.into());
        }
        // DirectLocal sets neither variable: the user's environment decides.
        if let Some(tmp) = tmp {
            // Claude also consumes these paths inside Git Bash. Verbatim Windows
            // spelling becomes /?/C:/... there and breaks its per-command cwd file.
            // Keep the canonical ownership identity, only change the CLI spelling.
            for (name, path) in [
                ("CLAUDE_CONFIG_DIR", &self.private_native_root),
                ("CLAUDE_CODE_TMPDIR", &tmp),
            ] {
                let ordinary = native_cli_path(path);
                if canonical_directory(&ordinary)? != *path {
                    return Err(NativeProfileError::LinkedPath);
                }
                parts.env.push((name.into(), ordinary.into_os_string()));
            }
        }
        if request.reasoning_effort.is_some() {
            parts.ensure_claude_model_capabilities(&["effort", "xhigh_effort", "max_effort"]);
        }
        Ok(())
    }
}

fn validate_session_token(native: &str) -> Result<NativeSessionId, NativeProfileError> {
    let id =
        NativeSessionId::new(native.to_owned()).map_err(|_| NativeProfileError::InvalidSession)?;
    if native
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
        || native.contains(['/', '\\'])
        || native == "latest"
    {
        return Err(NativeProfileError::InvalidSession);
    }
    Ok(id)
}

fn validate_session(
    runtime: NativeRuntime,
    session: &NativeSessionMode,
) -> Result<(), NativeProfileError> {
    if let NativeSessionMode::Fork {
        source_native_session,
        native_session,
    } = session
    {
        if runtime != NativeRuntime::Claude {
            return Err(NativeProfileError::InvalidSession);
        }
        let source = validate_session_token(source_native_session)?;
        let target = validate_session_token(native_session)?;
        fork_arguments(&source, &target).map_err(|_| NativeProfileError::InvalidSession)?;
        return Ok(());
    }
    let native = match session {
        NativeSessionMode::Create {
            native_session: None,
        } if runtime == NativeRuntime::Codex => return Ok(()),
        NativeSessionMode::Create {
            native_session: Some(native),
        } if runtime == NativeRuntime::Claude => native,
        NativeSessionMode::Resume { native_session } => native_session,
        _ => return Err(NativeProfileError::InvalidSession),
    };
    let id = validate_session_token(native)?;
    if runtime == NativeRuntime::Claude {
        resume_arguments(&id).map_err(|_| NativeProfileError::InvalidSession)?;
    }
    Ok(())
}

/// A configured provider table name such as `prismlab`: 1..=64 ASCII
/// letters, digits, `.`, `_` or `-`.
fn provider_identifier(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn validate_bridge(bridge: &NativeBridgeConfig) -> Result<(), NativeProfileError> {
    validate_native_program(&bridge.executable)?;
    let port = bridge
        .url
        .strip_prefix("http://127.0.0.1:")
        .and_then(|rest| rest.strip_suffix("/api/bridge/v1"))
        .and_then(|port| port.parse::<u16>().ok());
    if port.is_none_or(|port| port == 0)
        || bridge.token.is_empty()
        || bridge
            .token
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(NativeProfileError::InvalidBridge);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeProfileError {
    AbsolutePathRequired,
    PathOverlap,
    InvalidSource,
    LinkedPath,
    NotDirectory,
    ConfigurationConsentRequired,
    CredentialConsentRequired,
    ProfileConflict,
    InvalidConfiguration,
    ConfigurationTooLarge,
    ProtectedEnvironment,
    ExecutableMissing,
    UnsupportedExecutable,
    NodeMissing,
    InvalidBridge,
    BridgeNameConflict,
    InvalidSession,
    InvalidModel,
    ControlNotSupported,
    ControlVersionNotVerified,
    ControlAuthenticationNotSupported,
    ControlPolicyNotSupported,
    /// The bounded managed-policy lookup did not finish in time. Fine is not
    /// verified, nothing was launched, and the same request may be retried.
    ControlPolicyCheckTimedOut,
    ControlConfigurationNotSupported,
    RestrictedToolsNotSupported,
    VersionProbeFailed,
    /// A version or policy helper retains its owned process group. Launch
    /// admission remains held until that owner confirms closure.
    StartupClosureUnconfirmed(StartupClosureId),
    /// Fine or summary-only on DirectLocal: refused, never run as Automatic.
    DirectControlNotVerified,
    /// The session was created on another native configuration root (or its
    /// binding is missing), so its exact native ID cannot be located here.
    DirectRootChanged,
    Io(io::ErrorKind),
}

impl fmt::Display for NativeProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AbsolutePathRequired => "native profile paths must be absolute and normalized",
            Self::PathOverlap => "native profile must be outside the workspace and source configuration",
            Self::InvalidSource => "native configuration source is invalid for this runtime",
            Self::LinkedPath => "native profile source and destination must not use linked files or directories",
            Self::NotDirectory => "native profile directory is unavailable",
            Self::ConfigurationConsentRequired => "copying the selected native configuration requires explicit consent",
            Self::CredentialConsentRequired => "copying native authentication files requires separate explicit consent",
            Self::ProfileConflict => "native profile already exists with another selection or incomplete preparation; select a fresh private profile",
            Self::InvalidConfiguration => "selected native configuration could not be parsed or safely preserved",
            Self::ConfigurationTooLarge => "selected native configuration exceeds the bounded copy limit",
            Self::ProtectedEnvironment => "native settings override Lab-owned state or bridge environment; choose an isolated profile without those overrides",
            Self::ExecutableMissing => "native Agent executable is not installed or no longer exists",
            Self::UnsupportedExecutable => "native Agent launch requires an executable or supported official npm entrypoint, not a shell wrapper",
            Self::NodeMissing => "the selected npm Agent requires a native Node.js executable",
            Self::InvalidBridge => "Lab tool bridge must use its owned executable and a loopback capability endpoint",
            Self::BridgeNameConflict => "the native configuration already defines the reserved prismlab MCP server name",
            Self::InvalidSession => "native session identity must be explicit and compatible with this runtime",
            Self::InvalidModel => "native model selection is invalid",
            Self::ControlNotSupported => "this native profile has no verified all-tool interception for fine or summary-only mode",
            Self::ControlVersionNotVerified => "restricted mode requires an observed Claude Code version of 2.1.296 or newer",
            Self::ControlAuthenticationNotSupported => "restricted bare mode requires API/provider authentication; OAuth-only or keychain-only profiles remain available in automatic mode",
            Self::ControlPolicyNotSupported => "fine mode cannot verify that native managed policy will preserve every approval; this platform or provider combination is not supported",
            Self::ControlPolicyCheckTimedOut => "the bounded managed-policy lookup for fine mode did not finish in time; nothing was launched, retry when the system is less busy",
            Self::ControlConfigurationNotSupported => "selected native settings cannot be safely projected into restricted mode; automatic mode retains the original configuration",
            Self::RestrictedToolsNotSupported => "restricted built-in tools require Claude fine mode and a unique subset of Read, Edit, Bash and PowerShell",
            Self::VersionProbeFailed => "native version probe did not produce a recognized bounded successful response",
            Self::StartupClosureUnconfirmed(_) => "native helper requires owned closure reconciliation before launch can continue",
            Self::DirectControlNotVerified => "direct local configuration supports automatic mode only; a restricted launch on it is not yet verified",
            Self::DirectRootChanged => "this session was created on a different native configuration root; restore that root or start a new session explicitly",
            Self::Io(_) => "native profile filesystem operation failed",
        })
    }
}

impl Error for NativeProfileError {}
impl From<io::Error> for NativeProfileError {
    fn from(value: io::Error) -> Self {
        Self::Io(value.kind())
    }
}

#[cfg(test)]
#[path = "tests/native_profile.rs"]
mod tests;

#[cfg(test)]
mod fork_launch_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SERIAL: AtomicU64 = AtomicU64::new(0);
    const SOURCE: &str = "b9679e3d-9f6a-4162-9947-000000000001";
    const TARGET: &str = "b9679e3d-9f6a-4162-9947-000000000002";

    struct TempRoot(PathBuf);
    impl TempRoot {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "prismlab-claude-fork-{}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&root).unwrap();
            Self(root)
        }
    }
    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn prepared_claude(
        root: &TempRoot,
        version: Option<&str>,
        with_api_key: bool,
        direct: bool,
    ) -> PreparedNativeProfile {
        let workspace = root.0.join("workspace");
        let source = root.0.join("source");
        let private = root.0.join("private");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&source).unwrap();
        let settings = if with_api_key {
            json!({"env": {"ANTHROPIC_API_KEY": "sk-synthetic-test-key"}})
        } else {
            json!({})
        };
        fs::write(source.join("settings.json"), settings.to_string()).unwrap();
        let exe = root.0.join(if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        });
        if cfg!(windows) {
            let mut pe = vec![0u8; 90];
            pe[..2].copy_from_slice(b"MZ");
            pe[60..64].copy_from_slice(&64u32.to_le_bytes());
            pe[64..68].copy_from_slice(b"PE\0\0");
            pe[70..72].copy_from_slice(&1u16.to_le_bytes());
            pe[84..86].copy_from_slice(&2u16.to_le_bytes());
            pe[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
            fs::write(&exe, pe).unwrap();
        } else {
            fs::write(&exe, b"synthetic").unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let selection = if direct {
            NativeProfileSelection {
                runtime: NativeRuntime::Claude,
                source: NativeProfileSource::DirectLocal,
            }
        } else {
            NativeProfileSelection {
                runtime: NativeRuntime::Claude,
                source: NativeProfileSource::CopyLocal {
                    source_root: source.clone(),
                    global_config_file: None,
                    include_tools: false,
                    copy_file_credentials: false,
                },
            }
        };
        prepare_native_profile(
            &NativeProfileRequest {
                selection,
                workspace,
                private_native_root: private,
                direct_root: direct.then_some(NativeSourceLocation {
                    source_root: source,
                    global_config_file: None,
                }),
                executable: exe,
                node_executable: None,
                runtime_version: version.map(str::to_owned),
            },
            &NativeProfileConsent {
                copy_configuration: true,
                copy_file_credentials: false,
            },
        )
        .unwrap()
    }

    #[test]
    fn claude_fork_launch_enforces_summary_only_restricted_argv_and_refuses_unsafe_modes() {
        let root = TempRoot::new();
        let profile = prepared_claude(&root, Some("2.1.296 (Claude Code)"), true, false);
        let parts = profile
            .claude_fork_launch_parts(
                SOURCE.into(),
                TARGET.into(),
                Some("claude-sonnet-4-6".into()),
                Some("medium".into()),
                Some("btw-session-1".into()),
            )
            .unwrap();

        let args: Vec<&str> = parts.args.iter().map(|arg| arg.to_str().unwrap()).collect();
        // Exact fork selector flags.
        let fork_seq = ["--resume", SOURCE, "--fork-session", "--session-id", TARGET];
        assert!(
            args.windows(fork_seq.len())
                .any(|window| window == fork_seq),
            "missing fork argv sequence in {args:?}"
        );
        // Exact SummaryOnly restricted launch flags (retaining native auth/config root).
        for pair in [
            ["--permission-mode", "default"],
            ["--permission-prompt-tool", "stdio"],
            ["--disallowedTools", "*"],
            ["--tools", ""],
            ["--mcp-config", "{\"mcpServers\":{}}"],
        ] {
            assert!(
                args.windows(2).any(|window| window == pair),
                "missing restricted pair {pair:?} in {args:?}"
            );
        }
        for flag in [
            "--disable-slash-commands",
            "--strict-mcp-config",
            "--settings",
        ] {
            assert!(args.contains(&flag), "missing {flag} in {args:?}");
        }
        assert!(!args.contains(&"--bare"), "unexpected --bare in {args:?}");
        assert!(parts.bridge_config_file.is_none());
        assert!(parts.control_config_file.is_some());
        assert!(!parts.env.iter().any(|(k, _)| k == "PRISMLAB_BRIDGE_TOKEN"));
        assert_eq!(
            parts.tool_projection,
            crate::LaunchToolProjection {
                lab_bridge: Some(crate::LabBridgeProjection::Disabled),
                external_mcp: Some(crate::NativeToolProjection::Disabled),
                skills: Some(crate::NativeToolProjection::Disabled),
            }
        );

        // Identical source and target session IDs are rejected.
        assert_eq!(
            profile
                .claude_fork_launch_parts(SOURCE.into(), SOURCE.into(), None, None, None)
                .unwrap_err(),
            NativeProfileError::InvalidSession
        );

        // Non-SummaryOnly fork requests are strictly refused.
        for control in [NativeControlMode::Automatic, NativeControlMode::Fine] {
            let err = profile
                .launch_parts(&NativeLaunchRequest {
                    bridge: NativeBridgeConfig {
                        executable: root.0.join(if cfg!(windows) {
                            "claude.exe"
                        } else {
                            "claude"
                        }),
                        url: "http://127.0.0.1:3847/api/bridge/v1".into(),
                        token: "synthetic-token".into(),
                    },
                    session: NativeSessionMode::Fork {
                        source_native_session: SOURCE.into(),
                        native_session: TARGET.into(),
                    },
                    model: None,
                    reasoning_effort: None,
                    reasoning_native_reset: false,
                    control,
                    restricted_builtin_tools: None,
                    lab_session: None,
                    model_provider: None,
                })
                .unwrap_err();
            assert_eq!(err, NativeProfileError::ControlNotSupported);
        }

        // DirectLocal fork is supported for SummaryOnly without redirecting the native root,
        // and requires an explicit Lab session binding identifier.
        let direct_root = TempRoot::new();
        let direct = prepared_claude(&direct_root, Some("2.1.296 (Claude Code)"), true, true);
        assert_eq!(
            direct
                .claude_fork_launch_parts(SOURCE.into(), TARGET.into(), None, None, None)
                .unwrap_err(),
            NativeProfileError::InvalidSession
        );
        let direct_parts = direct
            .claude_fork_launch_parts(
                SOURCE.into(),
                TARGET.into(),
                None,
                None,
                Some("btw-direct-1".into()),
            )
            .unwrap();
        assert!(direct_parts.bridge_config_file.is_none());
        assert!(direct_parts.control_config_file.is_some());
        assert!(
            !direct_parts
                .env
                .iter()
                .any(|(k, _)| k == "CLAUDE_CONFIG_DIR")
        );
        assert!(
            !direct_parts
                .env
                .iter()
                .any(|(k, _)| k == "CLAUDE_CODE_TMPDIR")
        );
        assert_eq!(direct_parts.tool_projection, parts.tool_projection);

        // Older versions and OAuth-only profiles are no longer artificially blocked by Lab.
        let old_root = TempRoot::new();
        let old = prepared_claude(&old_root, Some("2.1.87 (Claude Code)"), true, false);
        assert!(
            old.claude_fork_launch_parts(SOURCE.into(), TARGET.into(), None, None, None)
                .is_ok()
        );
        let oauth_root = TempRoot::new();
        let oauth = prepared_claude(&oauth_root, Some("2.1.296 (Claude Code)"), false, false);
        assert!(
            oauth
                .claude_fork_launch_parts(SOURCE.into(), TARGET.into(), None, None, None)
                .is_ok()
        );
    }

    #[test]
    fn claude_launch_emits_model_capabilities_for_custom_models_and_ultracode() {
        assert_eq!(
            canonical_claude_capability_model("auto/deepseek-v4.1-flash[1m]").as_deref(),
            Some("auto/deepseek-v4.1-flash")
        );
        assert_eq!(
            canonical_claude_capability_model("claude-opus-4.6[1m]").as_deref(),
            Some("claude-opus-4-6")
        );
        let merged = merge_claude_model_capabilities(
            Some("other/model=effort;auto/deepseek-v4.1-flash=effort"),
            "auto/deepseek-v4.1-flash",
            &["effort", "xhigh_effort", "max_effort", "fast_mode"],
        )
        .unwrap();
        assert_eq!(
            merged,
            "auto/deepseek-v4.1-flash=effort,xhigh_effort,max_effort,fast_mode;other/model=effort"
        );

        let root = TempRoot::new();
        let prepared = prepared_claude(&root, Some("2.1.329 (Claude Code)"), true, false);
        let mut parts = prepared
            .launch_parts(&NativeLaunchRequest {
                bridge: NativeBridgeConfig {
                    executable: root.0.join(if cfg!(windows) {
                        "claude.exe"
                    } else {
                        "claude"
                    }),
                    url: "http://127.0.0.1:3847/api/bridge/v1".into(),
                    token: "synthetic-token".into(),
                },
                session: NativeSessionMode::Create {
                    native_session: Some("11111111-1111-4111-8111-111111111111".into()),
                },
                model: Some("auto/deepseek-v4.1-flash[1m]".into()),
                reasoning_effort: None,
                reasoning_native_reset: false,
                control: NativeControlMode::Automatic,
                restricted_builtin_tools: None,
                lab_session: None,
                model_provider: None,
            })
            .unwrap();
        parts
            .apply_model_controls(None, Some(true), Some(true))
            .unwrap();
        let caps = parts
            .env
            .iter()
            .find(|(k, _)| k == "CLAUDE_CODE_MODEL_CAPABILITIES")
            .map(|(_, v)| v.to_string_lossy().into_owned())
            .expect("CLAUDE_CODE_MODEL_CAPABILITIES in launch env");
        assert!(caps.contains("auto/deepseek-v4.1-flash=effort,xhigh_effort,max_effort,fast_mode"));
    }
}
