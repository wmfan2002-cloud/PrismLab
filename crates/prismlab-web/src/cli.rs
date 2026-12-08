//! Friendly cross-platform CLI launcher for `prismlab` and `prismlab-web serve`.
//!
//! Strict desktop sidecar parsing in `crate::config::parse_arguments` stays
//! completely separate and unmodified.

use std::{
    error::Error,
    ffi::{OsStr, OsString},
    fmt, fs, io,
    path::{Component, Path, PathBuf},
    process::ExitCode,
};

use prismlab_domain::ProjectId;
use prismlab_host::WorkspaceLease;

use crate::{Config, LocalServer, StartupError};

const DEFAULT_PORT: u16 = 3847;
const MAX_PROJECT_ID_LEN: usize = 64;

/// Parsed options for friendly CLI server mode (`prismlab` or `prismlab-web serve`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FriendlyOptions {
    pub workspace: Option<PathBuf>,
    pub project: Option<ProjectId>,
    pub private_state: Option<PathBuf>,
    pub agent_config_root: Option<PathBuf>,
    pub web_dir: Option<PathBuf>,
    pub api_only: bool,
    pub port: u16,
    pub ready_file: Option<PathBuf>,
    pub parent_stdin: bool,
    pub open: bool,
}

/// Top-level command produced by [`parse_friendly_arguments`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FriendlyCommand {
    Help,
    Version,
    Serve(FriendlyOptions),
}

/// Resolved startup configuration for friendly CLI mode.
#[derive(Debug)]
pub struct FriendlyLaunch {
    pub config: Config,
    pub open: bool,
}

/// Errors returned while parsing or resolving friendly CLI launches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliError {
    Message(String),
    Startup(StartupError),
}

impl CliError {
    fn message(msg: impl Into<String>) -> Self {
        Self::Message(msg.into())
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Message(msg) => f.write_str(msg),
            Self::Startup(err) => err.fmt(f),
        }
    }
}

impl Error for CliError {}

impl From<StartupError> for CliError {
    fn from(value: StartupError) -> Self {
        Self::Startup(value)
    }
}

/// Returns `true` when `argv[0]` names the `prismlab` CLI binary/symlink
/// (case-insensitive stem check stripping a trailing `.exe` extension).
pub fn is_prismlab_alias(arg0: &OsStr) -> bool {
    let Some(file_name) = Path::new(arg0).file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let file_name = file_name.rsplit('\\').next().unwrap_or(file_name);
    let stem = if let Some(prefix_len) = file_name.len().checked_sub(4)
        && file_name.is_char_boundary(prefix_len)
        && file_name[prefix_len..].eq_ignore_ascii_case(".exe")
    {
        &file_name[..prefix_len]
    } else {
        file_name
    };
    stem.eq_ignore_ascii_case("prismlab")
}

/// Prints concise bilingual usage for CLI, backup, and strict sidecar modes.
pub fn print_usage() {
    println!(
        "\
PrismLab {version} — Local-first multi-Agent research & engineering workbench
本地优先的多 Agent 科研与工程协作工作台

Usage / 用法:
  prismlab [WORKSPACE_DIR] [OPTIONS]
  prismlab-web serve [WORKSPACE_DIR] [OPTIONS]
  prismlab backup <preview|restore|rollback> ...

Friendly Launch Options / 启动选项:
  --workspace <DIR>          Workspace directory (default: current directory / 默认当前目录)
  --project <ID>             Project ID ([A-Za-z0-9_-], <= 64 chars)
  --private-state <DIR>      Private state directory (alias: --state-dir)
  --state-dir <DIR>          Alias for --private-state
  --agent-config-root <DIR>  Private channel & resource store directory
  --web-dir <DIR>            Built Web UI directory containing index.html
  --api-only                 Serve API routes only (conflicts with --web-dir)
  --port <N>                 Loopback port (default: 3847, 0 for ephemeral / 默认 3847)
  --open                     Open launch URL in system browser after startup
  --ready-file <ABS>         Write private launch JSON to ABS (omits token from stdout)
  --parent-stdin             Exit gracefully when stdin closes
  -h, --help                 Show this help and exit
  -V, --version              Show version and exit

Backup Subcommands / 本机备份与恢复:
  prismlab backup preview --manifest ABS
  prismlab backup restore --manifest ABS [--preview-id ID --confirmed]
  prismlab backup rollback --receipt ABS

Strict Sidecar Mode / 严格 Sidecar 模式:
  prismlab-web --workspace ABS --private-state ABS --project ID [--web-dir ABS]
               [--port 3847] [--ready-file ABS] [--parent-stdin] [--agent-config-root ABS]

Environment / 环境变量:
  PRISMLAB_WEB_DIR           Absolute path to built Web UI assets",
        version = env!("CARGO_PKG_VERSION")
    );
}

/// Prints `prismlab <CARGO_PKG_VERSION>`.
pub fn print_version() {
    println!("prismlab {}", env!("CARGO_PKG_VERSION"));
}

/// Routes `prismlab backup ...` to the existing safeguarded local-backup CLI.
pub fn run_backup_cli(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    let args: Vec<OsString> = args.into_iter().collect();
    if args.len() == 1 && matches!(args[0].to_str(), Some("--help" | "-h")) {
        println!(
            "\
PrismLab Local Backup CLI / 本机备份与恢复:
  prismlab backup preview --manifest ABS
  prismlab backup restore --manifest ABS
  prismlab backup restore --manifest ABS --preview-id ID --confirmed
  prismlab backup rollback --receipt ABS"
        );
        return ExitCode::SUCCESS;
    }
    crate::run_local_backup_cli_with_args(
        std::iter::once(OsString::from(crate::LOCAL_BACKUP_ARGUMENT)).chain(args),
    )
}

/// Parses friendly CLI arguments (after `argv[0]`, optionally starting with `"serve"`).
pub fn parse_friendly_arguments(
    args: impl IntoIterator<Item = OsString>,
) -> Result<FriendlyCommand, CliError> {
    let mut iter = args.into_iter().peekable();
    if iter.peek().and_then(|arg| arg.to_str()) == Some("serve") {
        let _ = iter.next();
    }

    let mut positional_workspace: Option<PathBuf> = None;
    let mut flag_workspace: Option<PathBuf> = None;
    let mut project: Option<ProjectId> = None;
    let mut private_state: Option<PathBuf> = None;
    let mut agent_config_root: Option<PathBuf> = None;
    let mut web_dir: Option<PathBuf> = None;
    let mut api_only = false;
    let mut port: Option<u16> = None;
    let mut ready_file: Option<PathBuf> = None;
    let mut parent_stdin = false;
    let mut open = false;
    let mut end_of_options = false;

    while let Some(arg) = iter.next() {
        if !end_of_options && arg.as_encoded_bytes() == b"--" {
            end_of_options = true;
            continue;
        }

        if !end_of_options && arg.as_encoded_bytes().starts_with(b"-") {
            let Some(raw) = arg.to_str() else {
                return Err(CliError::message("unknown non-UTF-8 option"));
            };
            let (flag, inline_value) = match raw.split_once('=') {
                Some((flag, value)) if flag.starts_with("--") => (flag, Some(value)),
                _ => (raw, None),
            };

            match flag {
                "--help" | "-h" if inline_value.is_none() => return Ok(FriendlyCommand::Help),
                "--version" | "-V" if inline_value.is_none() => {
                    return Ok(FriendlyCommand::Version);
                }
                "--open" if inline_value.is_none() => {
                    if open {
                        return Err(CliError::message("duplicate option: --open"));
                    }
                    open = true;
                }
                "--api-only" if inline_value.is_none() => {
                    if api_only {
                        return Err(CliError::message("duplicate option: --api-only"));
                    }
                    api_only = true;
                }
                "--parent-stdin" if inline_value.is_none() => {
                    if parent_stdin {
                        return Err(CliError::message("duplicate option: --parent-stdin"));
                    }
                    parent_stdin = true;
                }
                "--workspace" => {
                    if flag_workspace.is_some() {
                        return Err(CliError::message("duplicate option: --workspace"));
                    }
                    flag_workspace = Some(PathBuf::from(take_flag_value(
                        flag,
                        inline_value,
                        &mut iter,
                    )?));
                }
                "--private-state" | "--state-dir" => {
                    if private_state.is_some() {
                        return Err(CliError::message(
                            "duplicate option: --private-state / --state-dir",
                        ));
                    }
                    private_state = Some(PathBuf::from(take_flag_value(
                        flag,
                        inline_value,
                        &mut iter,
                    )?));
                }
                "--agent-config-root" => {
                    if agent_config_root.is_some() {
                        return Err(CliError::message("duplicate option: --agent-config-root"));
                    }
                    agent_config_root = Some(PathBuf::from(take_flag_value(
                        flag,
                        inline_value,
                        &mut iter,
                    )?));
                }
                "--web-dir" => {
                    if web_dir.is_some() {
                        return Err(CliError::message("duplicate option: --web-dir"));
                    }
                    web_dir = Some(PathBuf::from(take_flag_value(
                        flag,
                        inline_value,
                        &mut iter,
                    )?));
                }
                "--ready-file" => {
                    if ready_file.is_some() {
                        return Err(CliError::message("duplicate option: --ready-file"));
                    }
                    ready_file = Some(PathBuf::from(take_flag_value(
                        flag,
                        inline_value,
                        &mut iter,
                    )?));
                }
                "--port" => {
                    if port.is_some() {
                        return Err(CliError::message("duplicate option: --port"));
                    }
                    let raw_port = take_flag_value(flag, inline_value, &mut iter)?
                        .into_string()
                        .map_err(|_| {
                            CliError::message("invalid --port value (expected 0..=65535)")
                        })?;
                    let parsed = raw_port.parse::<u16>().map_err(|_| {
                        CliError::message(format!(
                            "invalid --port value '{raw_port}' (expected 0..=65535)"
                        ))
                    })?;
                    port = Some(parsed);
                }
                "--project" => {
                    if project.is_some() {
                        return Err(CliError::message("duplicate option: --project"));
                    }
                    let raw_project = take_flag_value(flag, inline_value, &mut iter)?
                        .into_string()
                        .map_err(|_| CliError::message("--project must be valid UTF-8"))?;
                    if !is_valid_project_id(&raw_project) {
                        return Err(CliError::message(
                            "invalid --project ID (must be 1..=64 chars of [A-Za-z0-9_-], starting with an ASCII letter or digit)",
                        ));
                    }
                    let id = ProjectId::new(raw_project)
                        .map_err(|_| CliError::message("invalid --project ID"))?;
                    project = Some(id);
                }
                _ => {
                    return Err(CliError::message(format!(
                        "unknown option: {raw} (run with --help for usage)"
                    )));
                }
            }
            continue;
        }

        if arg.is_empty() {
            return Err(CliError::message("workspace path must not be empty"));
        }
        if positional_workspace.is_some() {
            return Err(CliError::message(
                "unexpected extra positional argument (only one workspace directory may be provided)",
            ));
        }
        positional_workspace = Some(PathBuf::from(arg));
    }

    if positional_workspace.is_some() && flag_workspace.is_some() {
        return Err(CliError::message(
            "cannot specify both positional [WORKSPACE_DIR] and --workspace",
        ));
    }
    if web_dir.is_some() && api_only {
        return Err(CliError::message(
            "cannot combine --web-dir with --api-only",
        ));
    }

    Ok(FriendlyCommand::Serve(FriendlyOptions {
        workspace: positional_workspace.or(flag_workspace),
        project,
        private_state,
        agent_config_root,
        web_dir,
        api_only,
        port: port.unwrap_or(DEFAULT_PORT),
        ready_file,
        parent_stdin,
        open,
    }))
}

fn take_flag_value(
    flag: &str,
    inline_value: Option<&str>,
    iter: &mut impl Iterator<Item = OsString>,
) -> Result<OsString, CliError> {
    let value = match inline_value {
        Some(value) => OsString::from(value),
        None => iter
            .next()
            .ok_or_else(|| CliError::message(format!("missing value for {flag}")))?,
    };
    if value.is_empty() {
        return Err(CliError::message(format!("missing value for {flag}")));
    }
    Ok(value)
}

fn is_valid_project_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_PROJECT_ID_LEN
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Resolves workspace, project binding, private state/agent-config directories,
/// and Web UI assets into a validated `Config` ready for `LocalServer::bind`.
pub fn resolve_friendly_launch(options: &FriendlyOptions) -> Result<FriendlyLaunch, CliError> {
    let cwd = std::env::current_dir().map_err(|error| {
        CliError::message(format!("cannot read current working directory: {error}"))
    })?;
    let exe_path = std::env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|error| {
            CliError::message(format!(
                "cannot resolve executable path for asset discovery: {error}"
            ))
        })?;
    resolve_friendly_launch_with(options, &cwd, &exe_path, |name| std::env::var_os(name))
}

pub(crate) fn resolve_friendly_launch_with(
    options: &FriendlyOptions,
    cwd: &Path,
    canonical_exe: &Path,
    get_env: impl Fn(&str) -> Option<OsString>,
) -> Result<FriendlyLaunch, CliError> {
    let raw_workspace = match &options.workspace {
        Some(path) => resolve_against(cwd, path),
        None => cwd.to_path_buf(),
    };
    let workspace_meta = fs::metadata(&raw_workspace).map_err(|error| {
        CliError::message(format!(
            "workspace directory is unavailable ({}): {error}",
            raw_workspace.display()
        ))
    })?;
    if !workspace_meta.is_dir() {
        return Err(CliError::message(format!(
            "workspace path is not a directory: {}",
            raw_workspace.display()
        )));
    }
    let workspace = fs::canonicalize(&raw_workspace).map_err(|error| {
        CliError::message(format!(
            "cannot resolve workspace directory {}: {error}",
            raw_workspace.display()
        ))
    })?;
    if !workspace.is_dir() {
        return Err(CliError::message(format!(
            "workspace path is not a directory: {}",
            workspace.display()
        )));
    }

    let existing_binding = WorkspaceLease::read_workspace_binding(&workspace)
        .map_err(|error| CliError::Startup(StartupError::Workspace(error)))?;

    let reuse_binding = options.project.is_none() && options.private_state.is_none();
    let project = if let Some(explicit) = &options.project {
        explicit.clone()
    } else if let Some(binding) = &existing_binding {
        binding.project().clone()
    } else {
        derive_project_id(&workspace)?
    };

    let needs_default_data_root = (options.private_state.is_none()
        && !(reuse_binding && existing_binding.is_some()))
        || options.agent_config_root.is_none();

    let canonical_data_root = if needs_default_data_root {
        let raw_root = default_data_root_with(&get_env)?;
        Some(ensure_private_directory(&raw_root)?)
    } else {
        None
    };

    let private_state = if let Some(explicit) = &options.private_state {
        reject_parent_dir(explicit, "--private-state")?;
        ensure_private_directory(&resolve_against(cwd, explicit))?
    } else if reuse_binding && let Some(binding) = &existing_binding {
        ensure_private_directory(binding.private_directory())?
    } else {
        let data_root = canonical_data_root
            .as_ref()
            .ok_or_else(|| CliError::message("missing default private data root"))?;
        let state_root = ensure_private_directory(&data_root.join("state"))?;
        ensure_private_directory(&state_root.join(project.as_str()))?
    };

    let agent_config_root = if let Some(explicit) = &options.agent_config_root {
        reject_parent_dir(explicit, "--agent-config-root")?;
        ensure_private_directory(&resolve_against(cwd, explicit))?
    } else {
        let data_root = canonical_data_root
            .as_ref()
            .ok_or_else(|| CliError::message("missing default private data root"))?;
        ensure_private_directory(&data_root.join("agent-config"))?
    };

    let web_dir = if options.api_only {
        PathBuf::new()
    } else if let Some(explicit) = &options.web_dir {
        let resolved = resolve_against(cwd, explicit);
        fs::canonicalize(&resolved)
            .map_err(|_| CliError::Startup(StartupError::InvalidWebDirectory))?
    } else {
        let env_web = get_env("PRISMLAB_WEB_DIR");
        discover_web_dir_from(canonical_exe, env_web.as_deref()).ok_or_else(|| {
            CliError::message(
                "could not locate built Web UI assets (checked PRISMLAB_WEB_DIR, <exe>/web, ../share/prismlab/web, ../lib/PrismLab/web); pass --web-dir <DIR> or run with --api-only",
            )
        })?
    };

    Ok(FriendlyLaunch {
        config: Config {
            workspace,
            private_state,
            project,
            web_dir,
            port: options.port,
            ready_file: options.ready_file.clone(),
            parent_stdin: options.parent_stdin,
            agent_config_root: Some(agent_config_root),
        },
        open: options.open,
    })
}

fn resolve_against(base: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base.join(path)
    }
}

fn reject_parent_dir(path: &Path, label: &str) -> Result<(), CliError> {
    if path
        .components()
        .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(CliError::message(format!(
            "{label} must not contain '..' components"
        )));
    }
    Ok(())
}

/// Derives `<sanitized_ascii_slug>-<first_8_hex_of_sha256>` from a canonical
/// workspace path, guaranteed `<= 64` chars, `[a-z0-9_-]`, starting with ASCII
/// alphanumeric, and never failing on spaces, Unicode, or non-UTF-8 paths.
pub(crate) fn derive_project_id(canonical_workspace: &Path) -> Result<ProjectId, CliError> {
    let digest = ring::digest::digest(
        &ring::digest::SHA256,
        canonical_workspace.as_os_str().as_encoded_bytes(),
    );
    let mut hash8 = String::with_capacity(8);
    use std::fmt::Write as _;
    for byte in &digest.as_ref()[..4] {
        let _ = write!(hash8, "{byte:02x}");
    }
    let raw_name = canonical_workspace
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    let slug = sanitize_project_slug(&raw_name);
    let candidate = format!("{slug}-{hash8}");
    ProjectId::new(candidate)
        .map_err(|_| CliError::message("failed to derive a valid project identifier"))
}

fn sanitize_project_slug(raw: &str) -> String {
    const MAX_SLUG_LEN: usize = MAX_PROJECT_ID_LEN - 1 - 8;
    let mut slug = String::with_capacity(raw.len().min(MAX_SLUG_LEN));
    let mut prev_sep = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if ch == '_' {
            if !slug.is_empty() && !prev_sep {
                slug.push('_');
                prev_sep = true;
            }
        } else if !slug.is_empty() && !prev_sep {
            slug.push('-');
            prev_sep = true;
        }
    }
    if slug.len() > MAX_SLUG_LEN {
        slug.truncate(MAX_SLUG_LEN);
    }
    while slug.ends_with(['-', '_']) {
        slug.pop();
    }
    if slug.is_empty() {
        "lab".to_owned()
    } else {
        slug
    }
}

fn default_data_root_with(
    get_env: &impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, CliError> {
    #[cfg(unix)]
    {
        resolve_unix_data_root_with(get_env)
    }
    #[cfg(windows)]
    {
        resolve_windows_data_root_with(get_env)
    }
}

#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn resolve_unix_data_root_with(
    get_env: &impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, CliError> {
    if let Some(xdg) = get_env("XDG_DATA_HOME").filter(|value| !value.is_empty())
        && is_unix_absolute(&xdg)
    {
        return Ok(PathBuf::from(xdg).join("prismlab"));
    }
    if let Some(home) = get_env("HOME").filter(|value| !value.is_empty())
        && is_unix_absolute(&home)
    {
        return Ok(PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("prismlab"));
    }
    Err(CliError::message(
        "could not determine private data directory (set an absolute HOME or XDG_DATA_HOME, or pass --private-state and --agent-config-root)",
    ))
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn resolve_windows_data_root_with(
    get_env: &impl Fn(&str) -> Option<OsString>,
) -> Result<PathBuf, CliError> {
    if let Some(local_app_data) = get_env("LOCALAPPDATA").filter(|value| !value.is_empty()) {
        let path = PathBuf::from(local_app_data);
        if path.is_absolute() {
            return Ok(path.join("PrismLab"));
        }
    }
    Err(CliError::message(
        "could not determine private data directory (set an absolute LOCALAPPDATA, or pass --private-state and --agent-config-root)",
    ))
}

#[cfg_attr(not(unix), allow(dead_code))]
fn is_unix_absolute(value: &OsStr) -> bool {
    value.as_encoded_bytes().starts_with(b"/")
}

fn ensure_private_directory(path: &Path) -> Result<PathBuf, CliError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(CliError::message(format!(
            "private directory must be an absolute path without '..': {}",
            path.display()
        )));
    }
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if is_reparse_or_symlink(&metadata) {
                return Err(CliError::message(format!(
                    "private directory must not be a symlink: {}",
                    path.display()
                )));
            }
            if !metadata.is_dir() {
                return Err(CliError::message(format!(
                    "private path exists and is not a directory: {}",
                    path.display()
                )));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut builder = fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(path).map_err(|err| {
                CliError::message(format!(
                    "failed to create private directory {}: {err}",
                    path.display()
                ))
            })?;
        }
        Err(error) => {
            return Err(CliError::message(format!(
                "failed to inspect private directory {}: {error}",
                path.display()
            )));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(all(target_os = "linux", any(target_arch = "aarch64", target_arch = "arm")))]
        const NOFOLLOW_NONBLOCK: i32 = 0x0000_8000 | 0x0000_0800;
        #[cfg(all(
            target_os = "linux",
            not(any(target_arch = "aarch64", target_arch = "arm"))
        ))]
        const NOFOLLOW_NONBLOCK: i32 = 0x0002_0000 | 0x0000_0800;
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd"
        ))]
        const NOFOLLOW_NONBLOCK: i32 = 0x0000_0100 | 0x0000_0004;
        #[cfg(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd"
        ))]
        options.custom_flags(NOFOLLOW_NONBLOCK);
        let handle = options.open(path).map_err(|err| {
            CliError::message(format!(
                "private directory must be an ordinary non-symlink directory ({}): {err}",
                path.display()
            ))
        })?;
        let opened_meta = handle.metadata().map_err(|err| {
            CliError::message(format!(
                "failed to inspect private directory {}: {err}",
                path.display()
            ))
        })?;
        if !opened_meta.is_dir() || is_reparse_or_symlink(&opened_meta) {
            return Err(CliError::message(format!(
                "private directory must be an ordinary non-symlink directory: {}",
                path.display()
            )));
        }
        handle
            .set_permissions(fs::Permissions::from_mode(0o700))
            .map_err(|err| {
                CliError::message(format!(
                    "failed to secure permissions on {}: {err}",
                    path.display()
                ))
            })?;
    }
    #[cfg(not(unix))]
    {
        let metadata = fs::symlink_metadata(path).map_err(|err| {
            CliError::message(format!(
                "failed to inspect private directory {}: {err}",
                path.display()
            ))
        })?;
        if is_reparse_or_symlink(&metadata) || !metadata.is_dir() {
            return Err(CliError::message(format!(
                "private directory must be an ordinary non-symlink directory: {}",
                path.display()
            )));
        }
    }
    let canonical = fs::canonicalize(path).map_err(|err| {
        CliError::message(format!(
            "failed to resolve private directory {}: {err}",
            path.display()
        ))
    })?;
    let canonical_meta = fs::symlink_metadata(&canonical).map_err(|err| {
        CliError::message(format!(
            "failed to inspect resolved private directory {}: {err}",
            canonical.display()
        ))
    })?;
    if is_reparse_or_symlink(&canonical_meta) || !canonical_meta.is_dir() {
        return Err(CliError::message(format!(
            "resolved private directory is unsafe: {}",
            canonical.display()
        )));
    }
    Ok(canonical)
}

fn is_reparse_or_symlink(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x0400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Checks `PRISMLAB_WEB_DIR` (if non-empty & absolute), `<exe_dir>/web`,
/// `<exe_dir>/../share/prismlab/web`, and `<exe_dir>/../lib/PrismLab/web` in order.
pub(crate) fn discover_web_dir_from(
    exe_path: &Path,
    env_web_dir: Option<&OsStr>,
) -> Option<PathBuf> {
    if let Some(raw) = env_web_dir.filter(|value| !value.is_empty()) {
        let candidate = Path::new(raw);
        if candidate.is_absolute()
            && let Some(valid) = validate_candidate_web_dir(candidate)
        {
            return Some(valid);
        }
    }
    let canonical_exe = fs::canonicalize(exe_path).ok()?;
    let exe_dir = canonical_exe.parent()?;
    let mut candidates = vec![exe_dir.join("web")];
    if let Some(prefix) = exe_dir.parent() {
        candidates.push(prefix.join("share").join("prismlab").join("web"));
        candidates.push(prefix.join("lib").join("PrismLab").join("web"));
    }
    candidates
        .into_iter()
        .find_map(|candidate| validate_candidate_web_dir(&candidate))
}

fn validate_candidate_web_dir(dir: &Path) -> Option<PathBuf> {
    let index = dir.join("index.html");
    let index_meta = fs::symlink_metadata(&index).ok()?;
    if is_reparse_or_symlink(&index_meta) || !index_meta.is_file() {
        return None;
    }
    let canonical_dir = fs::canonicalize(dir).ok()?;
    if !canonical_dir.is_dir() {
        return None;
    }
    let canonical_index = canonical_dir.join("index.html");
    let canonical_index_meta = fs::symlink_metadata(&canonical_index).ok()?;
    if is_reparse_or_symlink(&canonical_index_meta) || !canonical_index_meta.is_file() {
        return None;
    }
    let resolved_index = fs::canonicalize(&canonical_index).ok()?;
    if !resolved_index.starts_with(&canonical_dir) {
        return None;
    }
    Some(canonical_dir)
}

/// Prints concise friendly startup information without duplicating the token URL.
pub fn print_startup_banner(config: &Config, server: &LocalServer) {
    if config.ready_file.is_some() {
        println!(
            "PrismLab listening on {}. Launch link saved to the private ready-file.",
            server.address()
        );
        return;
    }
    println!("PrismLab v{}", env!("CARGO_PKG_VERSION"));
    println!("Workspace: {}", config.workspace.display());
    println!("Project:   {}", config.project.as_str());
    println!("Open PrismLab: {}", server.launch_url());
    if should_print_ssh_hint(cfg!(unix), |name| std::env::var_os(name)) {
        let port = server.address().port();
        println!("SSH tunnel: ssh -L {port}:127.0.0.1:{port} <user>@<host>");
    }
}

pub(crate) fn should_print_ssh_hint(
    is_unix: bool,
    get_env: impl Fn(&str) -> Option<OsString>,
) -> bool {
    if !is_unix {
        return false;
    }
    let is_unset_or_empty = |key: &str| get_env(key).is_none_or(|value| value.is_empty());
    let headless = is_unset_or_empty("DISPLAY") && is_unset_or_empty("WAYLAND_DISPLAY");
    let over_ssh = !is_unset_or_empty("SSH_CONNECTION") || !is_unset_or_empty("SSH_TTY");
    headless || over_ssh
}

/// Opens the launch URL in the default system browser without invoking a shell.
pub fn open_browser_for_launch(url: &str) -> io::Result<()> {
    crate::app_update::open_in_system_browser(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT: AtomicU64 = AtomicU64::new(1);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "prismlab-cli-{tag}-{}-{nanos}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(fs::canonicalize(&path).unwrap_or(path))
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn recognizes_prismlab_alias_only() {
        assert!(is_prismlab_alias(OsStr::new("prismlab")));
        assert!(is_prismlab_alias(OsStr::new("/usr/local/bin/prismlab")));
        assert!(is_prismlab_alias(OsStr::new("prismlab.exe")));
        assert!(is_prismlab_alias(OsStr::new("PRISMLAB.EXE")));
        assert!(is_prismlab_alias(OsStr::new(
            r"C:\Program Files\PrismLab\prismlab.exe"
        )));

        assert!(!is_prismlab_alias(OsStr::new("prismlab-web")));
        assert!(!is_prismlab_alias(OsStr::new("/usr/bin/prismlab-web")));
        assert!(!is_prismlab_alias(OsStr::new("prismlab-web.exe")));
        assert!(!is_prismlab_alias(OsStr::new("prismlab.sh")));
        assert!(!is_prismlab_alias(OsStr::new("")));
    }

    #[test]
    fn derives_deterministic_collision_resistant_project_ids() {
        let temp = TempDir::new("proj-id");
        let dir_a = temp.0.join("one").join("app");
        let dir_b = temp.0.join("two").join("app");
        let dir_spaces = temp.0.join("My Lab (2026)");
        let dir_unicode = temp.0.join("研究实验_01");
        let dir_pure_unicode = temp.0.join("研究目录");
        let dir_long = temp.0.join("a".repeat(90));
        for dir in [
            &dir_a,
            &dir_b,
            &dir_spaces,
            &dir_unicode,
            &dir_pure_unicode,
            &dir_long,
        ] {
            fs::create_dir_all(dir).unwrap();
        }

        let id_a1 = derive_project_id(&fs::canonicalize(&dir_a).unwrap()).unwrap();
        let id_a2 = derive_project_id(&fs::canonicalize(&dir_a).unwrap()).unwrap();
        let id_b = derive_project_id(&fs::canonicalize(&dir_b).unwrap()).unwrap();
        assert_eq!(id_a1, id_a2);
        assert_ne!(id_a1, id_b);
        assert!(id_a1.as_str().starts_with("app-"));
        assert!(id_b.as_str().starts_with("app-"));

        for path in [
            &dir_a,
            &dir_b,
            &dir_spaces,
            &dir_unicode,
            &dir_pure_unicode,
            &dir_long,
        ] {
            let derived = derive_project_id(&fs::canonicalize(path).unwrap()).unwrap();
            let s = derived.as_str();
            assert!(s.len() <= 64, "too long: {s}");
            assert!(s.as_bytes()[0].is_ascii_alphanumeric(), "bad start: {s}");
            assert!(
                s.bytes().all(|b| b.is_ascii_lowercase()
                    || b.is_ascii_digit()
                    || b == b'-'
                    || b == b'_'),
                "bad charset: {s}"
            );
            assert!(ProjectId::new(s).is_ok());
        }

        let pure_unicode_id =
            derive_project_id(&fs::canonicalize(&dir_pure_unicode).unwrap()).unwrap();
        assert!(pure_unicode_id.as_str().starts_with("lab-"));
        let spaces_id = derive_project_id(&fs::canonicalize(&dir_spaces).unwrap()).unwrap();
        assert!(spaces_id.as_str().starts_with("my-lab-2026-"));
    }

    #[test]
    fn xdg_resolution_ignores_relative_xdg_data_home() {
        let with_relative = resolve_unix_data_root_with(&|key| match key {
            "XDG_DATA_HOME" => Some(OsString::from("relative/xdg-data")),
            "HOME" => Some(OsString::from("/home/researcher")),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            with_relative,
            PathBuf::from("/home/researcher")
                .join(".local")
                .join("share")
                .join("prismlab")
        );

        let with_absolute = resolve_unix_data_root_with(&|key| match key {
            "XDG_DATA_HOME" => Some(OsString::from("/var/lib/xdg-data")),
            "HOME" => Some(OsString::from("/home/researcher")),
            _ => None,
        })
        .unwrap();
        assert_eq!(
            with_absolute,
            PathBuf::from("/var/lib/xdg-data").join("prismlab")
        );

        let missing_both = resolve_unix_data_root_with(&|key| match key {
            "XDG_DATA_HOME" => Some(OsString::from("relative")),
            "HOME" => Some(OsString::from("relative-home")),
            _ => None,
        });
        assert!(missing_both.is_err());
    }

    #[test]
    fn parses_friendly_arguments_and_rejects_conflicts() {
        let zero = match parse_friendly_arguments([]).unwrap() {
            FriendlyCommand::Serve(opts) => opts,
            other => panic!("expected Serve, got {other:?}"),
        };
        assert_eq!(zero.workspace, None);
        assert_eq!(zero.port, 3847);
        assert!(!zero.open);
        assert!(!zero.api_only);

        let positional = match parse_friendly_arguments([OsString::from("./repo")]).unwrap() {
            FriendlyCommand::Serve(opts) => opts,
            other => panic!("expected Serve, got {other:?}"),
        };
        assert_eq!(positional.workspace, Some(PathBuf::from("./repo")));

        let flagged = match parse_friendly_arguments(
            [
                "serve",
                "--workspace",
                "/tmp/proj",
                "--port",
                "0",
                "--open",
                "--api-only",
                "--state-dir",
                "/tmp/state",
                "--project",
                "my_proj-1",
            ]
            .map(OsString::from),
        )
        .unwrap()
        {
            FriendlyCommand::Serve(opts) => opts,
            other => panic!("expected Serve, got {other:?}"),
        };
        assert_eq!(flagged.workspace, Some(PathBuf::from("/tmp/proj")));
        assert_eq!(flagged.port, 0);
        assert!(flagged.open);
        assert!(flagged.api_only);
        assert_eq!(flagged.private_state, Some(PathBuf::from("/tmp/state")));
        assert_eq!(flagged.project.as_ref().unwrap().as_str(), "my_proj-1");

        assert_eq!(
            parse_friendly_arguments(["serve", "--help"].map(OsString::from)).unwrap(),
            FriendlyCommand::Help
        );
        assert_eq!(
            parse_friendly_arguments(["-V"].map(OsString::from)).unwrap(),
            FriendlyCommand::Version
        );

        // Reject positional + --workspace conflict
        assert!(
            parse_friendly_arguments(["./one", "--workspace", "./two"].map(OsString::from))
                .is_err()
        );
        // Reject --web-dir + --api-only conflict
        assert!(
            parse_friendly_arguments(["--web-dir", "/tmp/web", "--api-only"].map(OsString::from))
                .is_err()
        );
        // Reject --private-state + --state-dir duplicate
        assert!(
            parse_friendly_arguments(
                ["--private-state", "/tmp/a", "--state-dir", "/tmp/b"].map(OsString::from)
            )
            .is_err()
        );
        // Reject bad port
        assert!(parse_friendly_arguments(["--port", "70000"].map(OsString::from)).is_err());
        // Reject path traversal in --project
        assert!(parse_friendly_arguments(["--project", "../evil"].map(OsString::from)).is_err());
    }

    #[test]
    fn discovers_web_assets_across_package_and_bundle_layouts() {
        let temp = TempDir::new("web-discover");
        let bin_dir = temp.0.join("bin");
        let fake_exe = bin_dir.join("prismlab-web");
        fs::create_dir_all(&bin_dir).unwrap();
        fs::write(&fake_exe, b"bin").unwrap();

        // 1. Finds ../share/prismlab/web/index.html
        let share_web = temp.0.join("share").join("prismlab").join("web");
        fs::create_dir_all(&share_web).unwrap();
        fs::write(share_web.join("index.html"), "<!doctype html>").unwrap();
        assert_eq!(
            discover_web_dir_from(&fake_exe, None),
            Some(fs::canonicalize(&share_web).unwrap())
        );

        // 2. Finds ../lib/PrismLab/web/index.html when share layout is absent
        fs::remove_dir_all(temp.0.join("share")).unwrap();
        let lib_web = temp.0.join("lib").join("PrismLab").join("web");
        fs::create_dir_all(&lib_web).unwrap();
        fs::write(lib_web.join("index.html"), "<!doctype html>").unwrap();
        assert_eq!(
            discover_web_dir_from(&fake_exe, None),
            Some(fs::canonicalize(&lib_web).unwrap())
        );

        // 3. <exe_dir>/web takes precedence over ../lib/PrismLab/web
        let exe_web = bin_dir.join("web");
        fs::create_dir_all(&exe_web).unwrap();
        fs::write(exe_web.join("index.html"), "<!doctype html>").unwrap();
        assert_eq!(
            discover_web_dir_from(&fake_exe, None),
            Some(fs::canonicalize(&exe_web).unwrap())
        );

        // 4. Relative PRISMLAB_WEB_DIR is ignored; absolute valid PRISMLAB_WEB_DIR wins
        let env_web = temp.0.join("override-web");
        fs::create_dir_all(&env_web).unwrap();
        fs::write(env_web.join("index.html"), "<!doctype html>").unwrap();
        assert_eq!(
            discover_web_dir_from(&fake_exe, Some(OsStr::new("relative/web"))),
            Some(fs::canonicalize(&exe_web).unwrap())
        );
        assert_eq!(
            discover_web_dir_from(&fake_exe, Some(env_web.as_os_str())),
            Some(fs::canonicalize(&env_web).unwrap())
        );
    }

    #[test]
    fn ssh_hint_detection_matches_headless_or_ssh_on_unix() {
        assert!(!should_print_ssh_hint(false, |_| None));
        assert!(should_print_ssh_hint(true, |_| None));
        assert!(!should_print_ssh_hint(true, |key| match key {
            "DISPLAY" => Some(OsString::from(":0")),
            _ => None,
        }));
        assert!(!should_print_ssh_hint(true, |key| match key {
            "WAYLAND_DISPLAY" => Some(OsString::from("wayland-0")),
            _ => None,
        }));
        assert!(should_print_ssh_hint(true, |key| match key {
            "DISPLAY" => Some(OsString::from(":0")),
            "SSH_CONNECTION" => Some(OsString::from("10.0.0.1 50000 10.0.0.2 22")),
            _ => None,
        }));
        assert!(should_print_ssh_hint(true, |key| match key {
            "WAYLAND_DISPLAY" => Some(OsString::from("wayland-0")),
            "SSH_TTY" => Some(OsString::from("/dev/pts/0")),
            _ => None,
        }));
    }

    #[test]
    fn resolves_launch_and_reuses_existing_workspace_binding() {
        let temp = TempDir::new("resolve-launch");
        let workspace = temp.0.join("workspace");
        let bound_private = temp.0.join("existing-private");
        let data_home = temp.0.join("data-home");
        let fake_exe = temp.0.join("bin").join("prismlab-web");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&bound_private).unwrap();
        fs::create_dir_all(&data_home).unwrap();
        fs::create_dir_all(fake_exe.parent().unwrap()).unwrap();
        fs::write(&fake_exe, b"bin").unwrap();

        let opts = match parse_friendly_arguments(["--api-only"].map(OsString::from)).unwrap() {
            FriendlyCommand::Serve(opts) => opts,
            other => panic!("expected Serve, got {other:?}"),
        };

        let env_fn = |key: &str| match key {
            "XDG_DATA_HOME" | "LOCALAPPDATA" => Some(data_home.as_os_str().to_os_string()),
            "HOME" => Some(temp.0.as_os_str().to_os_string()),
            _ => None,
        };

        // First launch without existing binding derives deterministic ID and creates state/<id> & agent-config.
        let first = resolve_friendly_launch_with(&opts, &workspace, &fake_exe, env_fn).unwrap();
        assert_eq!(first.config.workspace, workspace);
        assert!(
            first
                .config
                .private_state
                .ends_with(first.config.project.as_str())
        );
        assert!(first.config.private_state.is_dir());
        assert!(first.config.agent_config_root.as_ref().unwrap().is_dir());

        // Simulate existing binding (e.g. opened by Desktop with custom project ID & private dir).
        let bound_id = ProjectId::new("desktop-bound").unwrap();
        let lease = WorkspaceLease::acquire(&workspace, &bound_private, bound_id.clone()).unwrap();
        drop(lease);

        let reopened = resolve_friendly_launch_with(&opts, &workspace, &fake_exe, env_fn).unwrap();
        assert_eq!(reopened.config.project, bound_id);
        assert_eq!(reopened.config.private_state, bound_private);
    }

    #[cfg(unix)]
    #[test]
    fn unix_private_dirs_enforce_0700_canonicalize_symlinked_home_and_reject_symlink_targets() {
        use std::os::unix::fs::{PermissionsExt, symlink};

        let temp = TempDir::new("unix-perms");
        let real_home = temp.0.join("real-home");
        let link_home = temp.0.join("link-home");
        let workspace = temp.0.join("workspace");
        let fake_exe = temp.0.join("bin").join("prismlab-web");
        fs::create_dir_all(&real_home).unwrap();
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(fake_exe.parent().unwrap()).unwrap();
        fs::write(&fake_exe, b"bin").unwrap();
        symlink(&real_home, &link_home).unwrap();

        let opts = match parse_friendly_arguments(["--api-only"].map(OsString::from)).unwrap() {
            FriendlyCommand::Serve(opts) => opts,
            other => panic!("expected Serve, got {other:?}"),
        };
        let env_fn = |key: &str| match key {
            "HOME" => Some(link_home.as_os_str().to_os_string()),
            _ => None,
        };
        let launch = resolve_friendly_launch_with(&opts, &workspace, &fake_exe, env_fn).unwrap();
        assert!(
            launch.config.private_state.starts_with(&real_home),
            "expected canonicalized home path {}, got {}",
            real_home.display(),
            launch.config.private_state.display()
        );
        let data_root = real_home.join(".local").join("share").join("prismlab");
        for dir in [
            &data_root,
            &data_root.join("state"),
            &launch.config.private_state,
            launch.config.agent_config_root.as_ref().unwrap(),
        ] {
            let mode = fs::metadata(dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "expected 0700 on {}", dir.display());
        }

        // Reject if private-state target itself is a symlink
        let real_target = temp.0.join("real-target");
        let sym_target = temp.0.join("sym-target");
        fs::create_dir_all(&real_target).unwrap();
        symlink(&real_target, &sym_target).unwrap();
        let sym_opts = match parse_friendly_arguments(
            [
                "--api-only",
                "--private-state",
                sym_target.to_str().unwrap(),
            ]
            .map(OsString::from),
        )
        .unwrap()
        {
            FriendlyCommand::Serve(opts) => opts,
            other => panic!("expected Serve, got {other:?}"),
        };
        assert!(resolve_friendly_launch_with(&sym_opts, &workspace, &fake_exe, env_fn).is_err());

        // Reject symlinked index.html in web dir auto-discovery
        let web_dir = fake_exe.parent().unwrap().join("web");
        let outside_html = temp.0.join("outside.html");
        fs::create_dir_all(&web_dir).unwrap();
        fs::write(&outside_html, "<!doctype html>").unwrap();
        symlink(&outside_html, web_dir.join("index.html")).unwrap();
        assert_eq!(discover_web_dir_from(&fake_exe, None), None);
    }
}
