//! Read-only registry version checks and safe bounded updates for catalog Agent
//! executables.
//!
//! Installed versions come from discovered package/PE metadata with fallback to
//! cached explicit `--version` probes. Network access and update execution
//! occur only through explicit actions; the cached view never performs I/O.

use std::{
    collections::{BTreeSet, HashMap},
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{AgentDiscovery, DiscoveredExecutable, probe_discovered_version};

const SUCCESS_TTL: Duration = Duration::from_secs(6 * 60 * 60);
const FAILURE_TTL: Duration = Duration::from_secs(15 * 60);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const MAX_UPDATE_OUTPUT_BYTES: usize = 64 * 1024;
const READER_DRAIN_GRACE: Duration = Duration::from_millis(500);
const GROK_RELEASE_URLS: &[&str] = &[
    "https://x.ai/cli/stable",
    "https://storage.googleapis.com/grok-build-public-artifacts/cli/stable",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallMethod {
    #[serde(rename = "self")]
    SelfUpdater,
    Npm,
    Bun,
    Pnpm,
    Brew,
    Uv,
    Pip,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentUpdateInfo {
    pub agent_id: String,
    pub installed_version: Option<String>,
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub install_method: InstallMethod,
    pub update_command: Option<String>,
    pub checked_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentUpdatesView {
    pub items: Vec<AgentUpdateInfo>,
    pub checked_at: Option<String>,
}

/// Server-computed safe argv for executing an Agent update without a shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub display: String,
}

/// Bounded outcome of executing a single server-computed update command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateExecutionOutput {
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub output: String,
    pub timed_out: bool,
    pub error: Option<String>,
}

#[derive(Default)]
struct CacheEntry {
    latest_version: Option<String>,
    checked_at: Option<String>,
    checked_at_epoch: Option<u64>,
    expires_at: Option<Instant>,
    in_flight: bool,
}

struct DetectedUpdate {
    method: InstallMethod,
    package: Option<String>,
    cache_key: Option<String>,
    display_command: Option<String>,
}

/// Process-local, deduplicated registry `latest` and probed-version cache
/// shared by update routes.
pub struct UpdateCheckCache {
    entries: Mutex<HashMap<String, CacheEntry>>,
    probed_versions: Mutex<HashMap<PathBuf, String>>,
    client: ureq::Agent,
}

impl std::fmt::Debug for UpdateCheckCache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("UpdateCheckCache")
    }
}

impl Default for UpdateCheckCache {
    fn default() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            probed_versions: Mutex::new(HashMap::new()),
            client: ureq::Agent::config_builder()
                .max_redirects(0)
                .http_status_as_error(false)
                .build()
                .into(),
        }
    }
}

/// Compare numeric version components, then prerelease tags like Magpie's
/// `Newer`: a release follows its prereleases, and dotted identifiers compare
/// numerically where both identifiers are numbers.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let Some((candidate_numbers, candidate_prerelease)) = parse_version(candidate) else {
        return false;
    };
    let Some((current_numbers, current_prerelease)) = parse_version(current) else {
        return false;
    };

    for index in 0..candidate_numbers.len().max(current_numbers.len()) {
        let candidate = candidate_numbers.get(index).copied().unwrap_or_default();
        let current = current_numbers.get(index).copied().unwrap_or_default();
        if candidate != current {
            return candidate > current;
        }
    }

    match (candidate_prerelease, current_prerelease) {
        (None, None) => false,
        (None, Some(_)) => true,
        (Some(_), None) => false,
        (Some(candidate), Some(current)) => prerelease_is_newer(candidate, current),
    }
}

/// Extract the first semver-like version string from raw CLI `--version` output
/// (for example `"2.1.296 (Claude Code)"` -> `"2.1.296"`).
pub fn extract_semver(text: &str) -> Option<String> {
    let clean = strip_ansi(text);
    for raw in clean.split(|ch: char| {
        ch.is_whitespace()
            || matches!(
                ch,
                '(' | ')' | ',' | ':' | ';' | '[' | ']' | '/' | '\'' | '"' | '='
            )
    }) {
        let token = raw.trim_matches(|ch: char| matches!(ch, '.' | '-'));
        if token.is_empty() {
            continue;
        }
        if let Some(version) = normalize_version_token(token) {
            return Some(version);
        }
        // Handle prefixes like `cli-1.2.3` or `cli-1.0.0-rc.1` where a label precedes a hyphenated version.
        for (index, _) in token.match_indices('-') {
            if let Some(version) = normalize_version_token(&token[index + 1..]) {
                return Some(version);
            }
        }
    }
    None
}

fn normalize_version_token(token: &str) -> Option<String> {
    let stripped = token
        .strip_prefix('v')
        .or_else(|| token.strip_prefix('V'))
        .filter(|rest| rest.as_bytes().first().is_some_and(u8::is_ascii_digit))
        .unwrap_or(token);
    if !stripped.contains('.') {
        return None;
    }
    parse_version(stripped).map(|_| stripped.to_owned())
}

fn parse_version(value: &str) -> Option<(Vec<u64>, Option<&str>)> {
    let value = value.strip_prefix('v').unwrap_or(value);
    let value = value.split_once('+').map_or(value, |(version, _)| version);
    if value.is_empty() {
        return None;
    }
    let (core, prerelease) = match value.split_once('-') {
        Some((core, prerelease)) if !prerelease.is_empty() => (core, Some(prerelease)),
        Some(_) => return None,
        None => (value, None),
    };
    let numbers = core
        .split('.')
        .map(|part| {
            if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            part.parse::<u64>().ok()
        })
        .collect::<Option<Vec<_>>>()?;
    if let Some(prerelease) = prerelease
        && prerelease.split('.').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
    {
        return None;
    }
    Some((numbers, prerelease))
}

fn prerelease_is_newer(candidate: &str, current: &str) -> bool {
    let candidate = candidate.split('.').collect::<Vec<_>>();
    let current = current.split('.').collect::<Vec<_>>();
    for (candidate, current) in candidate.iter().zip(&current) {
        match (candidate.parse::<u64>(), current.parse::<u64>()) {
            (Ok(candidate), Ok(current)) if candidate != current => {
                return candidate > current;
            }
            (Ok(_), Ok(_)) => {}
            _ if candidate != current => return candidate > current,
            _ => {}
        }
    }
    candidate.len() > current.len()
}

/// Identify an install method from the canonical executable path. The package
/// name and command are present only when the detected method has a known
/// update path.
pub fn detect_install_method(
    agent_id: &str,
    executable: &Path,
    installed_version: Option<&str>,
) -> (InstallMethod, Option<String>, Option<String>) {
    let detected =
        detect_install_method_detailed(agent_id, executable, None, installed_version, None);
    (detected.method, detected.package, detected.display_command)
}

/// Compute the exact safe argv for updating an installed Agent.
/// Never invokes a shell; uses the exact discovered executable for self-updaters
/// or platform package-manager executables with static allowlisted package names.
pub fn resolve_update_command(
    agent_id: &str,
    executable: &Path,
    installed_version: Option<&str>,
    package_name: Option<&str>,
) -> Option<UpdateCommandSpec> {
    resolve_update_command_internal(agent_id, executable, None, installed_version, package_name)
}

/// Like `resolve_update_command`, also inspecting `discovered_path` for shim
/// directory hints (such as npm/pnpm/bun/scoop shims on Windows) while keeping
/// the canonical executable path for self-updaters.
pub fn resolve_update_command_for_executable(
    agent_id: &str,
    executable: &DiscoveredExecutable,
    installed_version: Option<&str>,
) -> Option<UpdateCommandSpec> {
    resolve_update_command_internal(
        agent_id,
        &executable.executable,
        Some(executable.discovered_path.as_path()),
        installed_version,
        executable.package_name.as_deref(),
    )
}

fn resolve_update_command_internal(
    agent_id: &str,
    executable: &Path,
    discovered_path: Option<&Path>,
    installed_version: Option<&str>,
    package_name: Option<&str>,
) -> Option<UpdateCommandSpec> {
    let detected = detect_install_method_detailed(
        agent_id,
        executable,
        discovered_path,
        installed_version,
        package_name,
    );
    let display = detected.display_command?;
    match detected.method {
        InstallMethod::SelfUpdater => {
            let subcommand = match agent_id {
                "opencode" => "upgrade",
                "claude" | "codex" | "omp" | "grok-build" => "update",
                _ => return None,
            };
            Some(UpdateCommandSpec {
                program: executable.to_string_lossy().into_owned(),
                args: vec![subcommand.to_owned()],
                display,
            })
        }
        InstallMethod::Npm => {
            let package = detected.package?;
            Some(UpdateCommandSpec {
                program: if cfg!(windows) { "npm.cmd" } else { "npm" }.to_owned(),
                args: vec!["install".into(), "-g".into(), format!("{package}@latest")],
                display,
            })
        }
        InstallMethod::Bun => {
            let package = detected.package?;
            Some(UpdateCommandSpec {
                program: if cfg!(windows) { "bun.exe" } else { "bun" }.to_owned(),
                args: vec!["add".into(), "-g".into(), format!("{package}@latest")],
                display,
            })
        }
        InstallMethod::Pnpm => {
            let package = detected.package?;
            Some(UpdateCommandSpec {
                program: if cfg!(windows) { "pnpm.cmd" } else { "pnpm" }.to_owned(),
                args: vec!["add".into(), "-g".into(), format!("{package}@latest")],
                display,
            })
        }
        InstallMethod::Brew => {
            let formula = brew_formula(agent_id)?;
            Some(UpdateCommandSpec {
                program: "brew".to_owned(),
                args: vec!["upgrade".into(), formula.to_owned()],
                display,
            })
        }
        InstallMethod::Uv => {
            let package = detected.package?;
            Some(UpdateCommandSpec {
                program: if cfg!(windows) { "uv.exe" } else { "uv" }.to_owned(),
                args: vec!["tool".into(), "upgrade".into(), package],
                display,
            })
        }
        InstallMethod::Pip => {
            let package = detected.package?;
            Some(UpdateCommandSpec {
                program: if cfg!(windows) { "pip.exe" } else { "pip" }.to_owned(),
                args: vec!["install".into(), "--upgrade".into(), package],
                display,
            })
        }
        InstallMethod::Unknown => None,
    }
}

/// Run a server-computed update command with closed stdin, hidden window on
/// Windows, bounded stdout+stderr capture (<= 64 KiB, ANSI stripped and tokens
/// redacted), and a hard timeout.
pub fn run_agent_update(spec: &UpdateCommandSpec, timeout: Duration) -> UpdateExecutionOutput {
    run_agent_update_outside(spec, timeout, &[])
}

/// The caller's actual Project roots supplement process CWD. Desktop callers
/// must pass registry roots because the sidecar may start in its install folder.
pub fn run_agent_update_outside(
    spec: &UpdateCommandSpec,
    timeout: Duration,
    forbidden_roots: &[PathBuf],
) -> UpdateExecutionOutput {
    let prepared = prepare_update(spec, forbidden_roots);
    let (program, working_directory, args) = match prepared {
        Ok(value) => value,
        Err(message) => {
            return UpdateExecutionOutput {
                ok: false,
                exit_code: None,
                output: String::new(),
                timed_out: false,
                error: Some(message.into()),
            };
        }
    };
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(&working_directory.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("NONINTERACTIVE", "1")
        .env("NO_COLOR", "1")
        .env("HOMEBREW_NO_ENV_HINTS", "1")
        .env("CLINE_NO_AUTO_UPDATE", "1");

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            let message = match error.kind() {
                std::io::ErrorKind::NotFound => {
                    "未找到更新程序，请确认对应工具已加入 PATH 或在终端中手动更新。"
                }
                std::io::ErrorKind::PermissionDenied => "没有权限执行该更新程序。",
                _ => "无法启动更新程序。",
            };
            return UpdateExecutionOutput {
                ok: false,
                exit_code: None,
                output: String::new(),
                timed_out: false,
                error: Some(message.to_owned()),
            };
        }
    };

    let sink = Arc::new(Mutex::new(Vec::<u8>::new()));
    let (done_tx, done_rx) = mpsc::channel();
    let mut expected_readers = 0usize;

    if let Some(stdout) = child.stdout.take() {
        let sink = Arc::clone(&sink);
        let tx = done_tx.clone();
        if thread::Builder::new()
            .name("prismlab-update-stdout".into())
            .spawn(move || {
                drain_bounded(stdout, sink, MAX_UPDATE_OUTPUT_BYTES);
                let _ = tx.send(());
            })
            .is_ok()
        {
            expected_readers += 1;
        }
    }
    if let Some(stderr) = child.stderr.take() {
        let sink = Arc::clone(&sink);
        let tx = done_tx.clone();
        if thread::Builder::new()
            .name("prismlab-update-stderr".into())
            .spawn(move || {
                drain_bounded(stderr, sink, MAX_UPDATE_OUTPUT_BYTES);
                let _ = tx.send(());
            })
            .is_ok()
        {
            expected_readers += 1;
        }
    }
    drop(done_tx);

    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if Instant::now() >= deadline {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(_) => break None,
        }
    };

    let grace_deadline = Instant::now() + READER_DRAIN_GRACE;
    for _ in 0..expected_readers {
        let remaining = grace_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || done_rx.recv_timeout(remaining).is_err() {
            break;
        }
    }

    let raw_bytes = sink
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let output = sanitize_update_output(&raw_bytes);

    if timed_out {
        return UpdateExecutionOutput {
            ok: false,
            exit_code: None,
            output,
            timed_out: true,
            error: Some("更新命令执行超时，已终止。".to_owned()),
        };
    }

    let exit_code = status.and_then(|s| s.code());
    let ok = status.is_some_and(|s| s.success());
    let error = if ok {
        None
    } else if let Some(code) = exit_code {
        Some(format!("更新命令执行失败（退出码 {code}）。"))
    } else {
        Some("更新命令未能正常完成。".to_owned())
    };
    UpdateExecutionOutput {
        ok,
        exit_code,
        output,
        timed_out: false,
        error,
    }
}

struct UpdateDirectory(PathBuf);

#[cfg(test)]
mod execution_path_tests {
    use super::*;
    #[test]
    fn updater_resolution_excludes_cwd_relative_and_workspace_programs() {
        let root = std::env::temp_dir().join(format!(
            "prismlab-update-path-{}",
            super::super::io::random_id().unwrap()
        ));
        let workspace = root.join("workspace");
        let tools = root.join("tools");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&workspace).unwrap();
        std::fs::create_dir(&tools).unwrap();
        let name = if cfg!(windows) { "npm.cmd" } else { "npm" };
        for file in [workspace.join(name), tools.join(name)] {
            std::fs::write(&file, b"fixture").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        let workspace = std::fs::canonicalize(workspace).unwrap();
        let paths =
            std::env::join_paths([PathBuf::from("."), workspace.clone(), tools.clone()]).unwrap();
        assert_eq!(
            resolve_update_program(name, Some(&paths), &workspace),
            Some(std::fs::canonicalize(tools.join(name)).unwrap())
        );
        assert!(
            resolve_update_program(
                workspace.join(name).to_str().unwrap(),
                Some(&paths),
                &workspace
            )
            .is_none()
        );
        assert!(resolve_update_program("./npm", Some(&paths), &workspace).is_none());
        // A desktop sidecar's CWD can be the install folder while the actual
        // registered workspaces are elsewhere. Every supplied root is excluded.
        let forbidden = vec![root.join("desktop-install"), workspace.clone()];
        assert_eq!(
            resolve_update_program_outside(name, Some(&paths), &forbidden),
            Some(std::fs::canonicalize(tools.join(name)).unwrap())
        );
        assert!(
            resolve_update_program_outside(
                workspace.join(name).to_str().unwrap(),
                Some(&paths),
                &forbidden
            )
            .is_none()
        );
        std::fs::remove_file(workspace.join(name)).unwrap();
        std::fs::remove_file(tools.join(name)).unwrap();
        std::fs::remove_dir(workspace).unwrap();
        std::fs::remove_dir(tools).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}

impl Drop for UpdateDirectory {
    fn drop(&mut self) {
        // Updaters may leave logs; preserve any content rather than recursively
        // deleting files created by an external program.
        let _ = std::fs::remove_dir(&self.0);
    }
}

#[cfg(test)]
fn resolve_update_program(
    program: &str,
    path: Option<&std::ffi::OsStr>,
    workspace: &Path,
) -> Option<PathBuf> {
    resolve_update_program_outside(program, path, &[workspace.to_owned()])
}

fn resolve_update_program_outside(
    program: &str,
    path: Option<&std::ffi::OsStr>,
    forbidden: &[PathBuf],
) -> Option<PathBuf> {
    let program_path = Path::new(program);
    let candidates = if program_path.is_absolute() {
        vec![program_path.to_owned()]
    } else {
        if program_path.components().count() != 1 {
            return None;
        }
        std::env::split_paths(path?)
            .filter(|directory| directory.is_absolute())
            .map(|directory| directory.join(program))
            .collect()
    };
    candidates.into_iter().find_map(|candidate| {
        if forbidden.iter().any(|root| candidate.starts_with(root)) {
            return None;
        }
        let metadata = std::fs::metadata(&candidate).ok()?;
        if !metadata.is_file() {
            return None;
        }
        let resolved = std::fs::canonicalize(&candidate).ok()?;
        if forbidden.iter().any(|root| resolved.starts_with(root)) {
            return None;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o111 == 0 {
                return None;
            }
        }
        Some(resolved)
    })
}

fn prepare_update(
    spec: &UpdateCommandSpec,
    forbidden_roots: &[PathBuf],
) -> Result<(PathBuf, UpdateDirectory, Vec<String>), &'static str> {
    let workspace = std::env::current_dir()
        .and_then(std::fs::canonicalize)
        .map_err(|_| "无法确认更新程序的安全工作目录。")?;
    let mut forbidden = vec![workspace];
    for root in forbidden_roots {
        if !root.is_absolute() {
            return Err("项目工作区路径必须为绝对路径。");
        }
        forbidden.push(root.clone());
        match std::fs::canonicalize(root) {
            Ok(root) => forbidden.push(root),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("无法核对项目工作区边界，更新未启动。"),
        }
    }
    let path = std::env::var_os("PATH");
    #[allow(unused_mut)]
    let mut program = resolve_update_program_outside(&spec.program, path.as_deref(), &forbidden)
        .ok_or("未在工作区之外找到受支持的绝对更新程序路径。请在普通终端中更新。")?;
    #[allow(unused_mut)]
    let mut args = spec.args.clone();
    #[cfg(windows)]
    if program.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
    }) {
        // Never execute arbitrary shell shims. Known npm package managers have
        // stable JS entry points and run through an independently resolved node.
        let name = program
            .file_stem()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let entry = match name.to_ascii_lowercase().as_str() {
            "npm" => "node_modules/npm/bin/npm-cli.js",
            "pnpm" => "node_modules/pnpm/bin/pnpm.cjs",
            _ => return Err("此更新程序只有 shell 启动脚本，请在普通终端中更新。"),
        };
        let script =
            std::fs::canonicalize(program.parent().ok_or("更新程序目录无效。")?.join(entry))
                .map_err(|_| "未找到更新器的官方脚本入口，请在普通终端中更新。")?;
        if forbidden.iter().any(|root| script.starts_with(root)) || !script.is_file() {
            return Err("更新器脚本不能来自工作区。");
        }
        let sibling_node = program.parent().unwrap().join("node.exe");
        program = sibling_node
            .to_str()
            .and_then(|value| resolve_update_program_outside(value, None, &forbidden))
            .or_else(|| resolve_update_program_outside("node.exe", path.as_deref(), &forbidden))
            .ok_or("未在工作区之外找到 Node.js，请在普通终端中更新。")?;
        args.insert(
            0,
            crate::native_profile::native_cli_path(&script)
                .to_string_lossy()
                .into_owned(),
        );
    }
    let directory = std::env::temp_dir().join(format!(
        "prismlab-update-{}",
        super::io::random_id().map_err(|_| "无法创建私有更新目录。")?
    ));
    std::fs::create_dir(&directory).map_err(|_| "无法创建私有更新目录。")?;
    let directory = UpdateDirectory(directory);
    super::SystemAclBackend
        .secure_private_directory_only(&directory.0)
        .map_err(|_| "无法设置更新目录的私有权限。")?;
    Ok((program, directory, args))
}

fn drain_bounded(mut reader: impl Read, sink: Arc<Mutex<Vec<u8>>>, limit: usize) {
    let mut buffer = [0u8; 4096];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(count) => {
                let mut guard = sink.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if guard.len() < limit {
                    let remaining = limit - guard.len();
                    guard.extend_from_slice(&buffer[..count.min(remaining)]);
                }
            }
        }
    }
}

fn path_matches(
    exec_path: &str,
    disc_path: Option<&str>,
    predicate: impl Fn(&str) -> bool,
) -> bool {
    predicate(exec_path) || disc_path.is_some_and(predicate)
}

fn detect_install_method_detailed(
    agent_id: &str,
    executable: &Path,
    discovered_path: Option<&Path>,
    installed_version: Option<&str>,
    package_name: Option<&str>,
) -> DetectedUpdate {
    let exec_path = normalize_path(executable);
    let disc_path = discovered_path.map(normalize_path);
    let disc = disc_path.as_deref();

    if agent_id == "opencode"
        && path_matches(&exec_path, disc, |path| path.contains("/.opencode/bin/"))
    {
        let package = installed_version
            .and_then(opencode_package)
            .or_else(|| discovered_package_override("opencode", package_name))
            .map(str::to_owned);
        return DetectedUpdate {
            method: InstallMethod::SelfUpdater,
            cache_key: package.clone(),
            package,
            display_command: Some("opencode upgrade".to_owned()),
        };
    }

    let self_update = match agent_id {
        "claude"
            if path_matches(&exec_path, disc, |path| {
                path.contains("/.local/share/claude/versions/")
                    || path.ends_with("/.local/bin/claude")
                    || path.ends_with("/.local/bin/claude.exe")
            }) =>
        {
            Some((
                Some("@anthropic-ai/claude-code"),
                Some("@anthropic-ai/claude-code"),
                "claude update",
            ))
        }
        "codex"
            if path_matches(&exec_path, disc, |path| {
                path.contains("/.codex/packages/standalone/")
                    || path.contains("/programs/openai/codex/")
            }) =>
        {
            Some((Some("@openai/codex"), Some("@openai/codex"), "codex update"))
        }
        "omp"
            if path_matches(&exec_path, disc, |path| {
                path.ends_with("/.local/bin/omp")
                    || path.ends_with("/.local/bin/omp.exe")
                    || path.ends_with("/appdata/local/omp/omp.exe")
            }) =>
        {
            Some((
                Some("@oh-my-pi/pi-coding-agent"),
                Some("@oh-my-pi/pi-coding-agent"),
                "omp update",
            ))
        }
        "grok-build"
            if path_matches(&exec_path, disc, |path| {
                path.contains("/.grok/bin/") || path.contains("/.grok/downloads/")
            }) =>
        {
            Some((None, Some("grok:stable"), "grok update"))
        }
        _ => None,
    };
    if let Some((package, cache_key, command)) = self_update {
        return DetectedUpdate {
            method: InstallMethod::SelfUpdater,
            package: package.map(str::to_owned),
            cache_key: cache_key.map(str::to_owned),
            display_command: Some(command.to_owned()),
        };
    }

    if agent_id == "kimi" && package_name.is_none() {
        if path_matches(&exec_path, disc, is_uv_kimi_path) {
            return DetectedUpdate {
                method: InstallMethod::Uv,
                package: Some("kimi-cli".to_owned()),
                cache_key: Some("pypi:kimi-cli".to_owned()),
                display_command: Some("uv tool upgrade kimi-cli".to_owned()),
            };
        }
        if path_matches(&exec_path, disc, is_pip_kimi_path) {
            return DetectedUpdate {
                method: InstallMethod::Pip,
                package: Some("kimi-cli".to_owned()),
                cache_key: Some("pypi:kimi-cli".to_owned()),
                display_command: Some("pip install --upgrade kimi-cli".to_owned()),
            };
        }
    }

    if let Some(formula) = brew_formula(agent_id)
        && path_matches(&exec_path, disc, |path| is_brew_formula_path(path, formula))
    {
        let package = package_for(agent_id, installed_version, &exec_path, package_name);
        let cache_key = if agent_id == "grok-build" {
            Some("grok:stable".to_owned())
        } else {
            package.clone()
        };
        return DetectedUpdate {
            method: InstallMethod::Brew,
            package,
            cache_key,
            display_command: Some(format!("brew upgrade {formula}")),
        };
    }

    let method = if path_matches(&exec_path, disc, is_bun_path) {
        InstallMethod::Bun
    } else if path_matches(&exec_path, disc, is_pnpm_path) {
        InstallMethod::Pnpm
    } else if !path_matches(&exec_path, disc, is_unmanaged_js_manager)
        && (path_matches(&exec_path, disc, is_npm_global_path)
            || (package_name.is_some()
                && path_matches(&exec_path, disc, |path| {
                    path.contains("/node_modules/") || path.ends_with(".cmd")
                })))
    {
        InstallMethod::Npm
    } else {
        return DetectedUpdate {
            method: InstallMethod::Unknown,
            package: None,
            cache_key: None,
            display_command: None,
        };
    };

    let Some(package) = package_for(agent_id, installed_version, &exec_path, package_name) else {
        return DetectedUpdate {
            method: InstallMethod::Unknown,
            package: None,
            cache_key: None,
            display_command: None,
        };
    };
    let command = match method {
        InstallMethod::Npm => format!("npm install -g {package}@latest"),
        InstallMethod::Bun => format!("bun add -g {package}@latest"),
        InstallMethod::Pnpm => format!("pnpm add -g {package}@latest"),
        InstallMethod::SelfUpdater
        | InstallMethod::Brew
        | InstallMethod::Uv
        | InstallMethod::Pip
        | InstallMethod::Unknown => unreachable!(),
    };
    DetectedUpdate {
        method,
        cache_key: Some(package.clone()),
        package: Some(package),
        display_command: Some(command),
    }
}

fn normalize_path(path: &Path) -> String {
    let normalized = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    normalized
        .strip_prefix("//?/")
        .unwrap_or(&normalized)
        .to_owned()
}

fn discovered_package_override<'a>(
    agent_id: &str,
    package_name: Option<&'a str>,
) -> Option<&'a str> {
    let name = package_name?;
    match agent_id {
        "pi" if matches!(
            name,
            "@earendil-works/pi-coding-agent" | "@mariozechner/pi-coding-agent"
        ) =>
        {
            Some(name)
        }
        "opencode" if matches!(name, "opencode-ai" | "@opencode/cli") => Some(name),
        _ => None,
    }
}

fn package_for(
    agent_id: &str,
    version: Option<&str>,
    path: &str,
    package_name: Option<&str>,
) -> Option<String> {
    let package = match agent_id {
        "claude" => "@anthropic-ai/claude-code",
        "codex" => "@openai/codex",
        "gemini" => "@google/gemini-cli",
        "opencode" => match version.and_then(opencode_package) {
            Some(package) => package,
            None => match discovered_package_override("opencode", package_name) {
                Some(package) => package,
                None if path.contains("@opencode/cli") => "@opencode/cli",
                None if path.contains("opencode-ai") => "opencode-ai",
                None => return None,
            },
        },
        "pi" => match discovered_package_override("pi", package_name) {
            Some(package) => package,
            None if path.contains("@earendil-works/pi-coding-agent") => {
                "@earendil-works/pi-coding-agent"
            }
            None => "@mariozechner/pi-coding-agent",
        },
        "omp" => "@oh-my-pi/pi-coding-agent",
        "codebuddy" => "@tencent-ai/codebuddy-code",
        "copilot" => "@github/copilot",
        "qwen" => "@qwen-code/qwen-code",
        "cline" => "cline",
        "kilocode" => "@kilocode/cli",
        "amp" => "@sourcegraph/amp",
        "dsh" => "@deepseek-ai/dsh",
        "kimi" => "@moonshot-ai/kimi-code",
        "mimocode" => "@mimo-ai/cli",
        "minimax-code" => "@minimax-ai/code",
        "commandcode" => "command-code",
        "snow" => "snow-ai",
        // Droid, Antigravity, Hermes, Cursor, Grok Build, Mistral Vibe,
        // Step Code (unrelated npm package `stepcode` must NEVER be mapped),
        // and Devin publish no known npm package for this update path.
        "droid" | "antigravity" | "hermes" | "cursor" | "grok-build" | "mistral" | "stepcode"
        | "devin" => return None,
        _ => return None,
    };
    Some(package.to_owned())
}

fn opencode_package(version: &str) -> Option<&'static str> {
    let version = version.strip_prefix('v').unwrap_or(version);
    let major = version.split(['.', '-']).next()?.parse::<u64>().ok()?;
    match major {
        1 => Some("opencode-ai"),
        2.. => Some("@opencode/cli"),
        _ => None,
    }
}

fn is_brew_path(path: &str) -> bool {
    path.contains("/cellar/") || path.contains("/caskroom/")
}

fn is_brew_formula_path(path: &str, formula: &str) -> bool {
    is_brew_path(path)
        && (!path.contains("/node_modules/")
            || path.contains(&format!("/cellar/{formula}/"))
            || path.contains(&format!("/caskroom/{formula}/")))
}

fn is_bun_path(path: &str) -> bool {
    path.contains("/.bun/") || path.contains("/bun/install/global/")
}

fn is_pnpm_path(path: &str) -> bool {
    path.contains("/.pnpm/") || path.contains("/pnpm/global/") || path.contains("/pnpm/")
}

fn is_unmanaged_js_manager(path: &str) -> bool {
    path.contains("/.volta/")
        || path.contains("/volta/")
        || path.contains("/.yarn/")
        || path.contains("/yarn/")
}

fn is_npm_global_path(path: &str) -> bool {
    path.contains("/appdata/roaming/npm/")
        || path.contains("/npm/node_modules/")
        || path.contains("/lib/node_modules/")
        || path.contains("/nvm/")
        || path.contains("/.nvm/")
        || path.contains("/fnm/")
        || path.contains("/fnm_multishells/")
        || path.contains("/scoop/")
        || path.contains("/nodejs/")
        || path.contains("/.npm-global/")
}

fn is_uv_kimi_path(path: &str) -> bool {
    path.contains("/uv/tools/")
        || path.ends_with("/.local/bin/kimi")
        || path.ends_with("/.local/bin/kimi.exe")
}

fn is_pip_kimi_path(path: &str) -> bool {
    path.contains("/site-packages/")
        || path.contains("/.venv/")
        || path.contains("/venv/scripts/")
        || (path.contains("/python") && (path.contains("/scripts/") || path.contains("/bin/")))
}

fn brew_formula(agent_id: &str) -> Option<&'static str> {
    match agent_id {
        "claude" => Some("claude-code"),
        "codex" => Some("codex"),
        "gemini" => Some("gemini-cli"),
        "opencode" => Some("opencode"),
        "pi" => Some("pi-coding-agent"),
        "copilot" => Some("copilot-cli"),
        "qwen" => Some("qwen-code"),
        "cline" => Some("cline"),
        "grok-build" => Some("grok-build"),
        _ => None,
    }
}

impl UpdateCheckCache {
    /// Return the latest cached package facts without performing network I/O.
    pub fn cached_view(&self, items: &[AgentDiscovery]) -> AgentUpdatesView {
        let cache = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let probed = self
            .probed_versions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        build_view(items, &cache, &probed)
    }

    /// Explicitly probe `--version` for discovered primary executables that do
    /// not carry package/PE version metadata, storing clean semver values in
    /// the process-local probe cache.
    pub fn probe_missing_versions(&self, items: &[AgentDiscovery], force: bool) {
        let targets: Vec<DiscoveredExecutable> = {
            let probed = self
                .probed_versions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            items
                .iter()
                .filter_map(|item| item.executables.first())
                .filter(|executable| {
                    let has_metadata = executable
                        .package_version
                        .as_deref()
                        .is_some_and(is_usable_version);
                    !has_metadata && (force || !probed.contains_key(&executable.executable))
                })
                .cloned()
                .collect()
        };
        if targets.is_empty() {
            return;
        }
        let results = thread::scope(|scope| {
            let workers = targets
                .into_iter()
                .map(|executable| {
                    let path = executable.executable.clone();
                    (
                        path,
                        scope.spawn(move || {
                            probe_discovered_version(&executable)
                                .ok()
                                .and_then(|raw| extract_semver(&raw))
                        }),
                    )
                })
                .collect::<Vec<_>>();
            workers
                .into_iter()
                .map(|(path, worker)| (path, worker.join().ok().flatten()))
                .collect::<Vec<_>>()
        });
        let mut probed = self
            .probed_versions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for (path, version) in results {
            match version {
                Some(version) => {
                    probed.insert(path, version);
                }
                None if force => {
                    probed.remove(&path);
                }
                None => {}
            }
        }
    }

    /// Record or clear an explicit probed version for a canonical executable.
    pub fn record_probed_version(&self, executable: &Path, version: Option<String>) {
        let mut probed = self
            .probed_versions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match version {
            Some(version) if is_usable_version(&version) => {
                probed.insert(executable.to_path_buf(), version);
            }
            _ => {
                probed.remove(executable);
            }
        }
    }

    /// Read a previously probed version for a canonical executable without I/O.
    pub fn probed_version(&self, executable: &Path) -> Option<String> {
        self.probed_versions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(executable)
            .cloned()
    }

    /// Drop any cached probed version for an executable (e.g. after an update).
    pub fn invalidate_executable(&self, executable: &Path) {
        self.probed_versions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(executable);
    }

    /// Drop cached registry metadata for a package key so the next check fetches
    /// fresh version data.
    pub fn invalidate_package(&self, package: &str) {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        entries.remove(package);
        entries.remove(&format!("pypi:{package}"));
    }

    /// Refresh each distinct known package once. An expired failed lookup
    /// retains its previous version and is retried after the shorter TTL.
    pub fn check_updates(&self, items: &[AgentDiscovery], force: bool) -> AgentUpdatesView {
        let packages = {
            let probed = self
                .probed_versions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            update_cache_keys(items, &probed)
        };
        let now = Instant::now();
        let fetch = {
            let mut cache = self
                .entries
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            packages
                .into_iter()
                .filter(|package| {
                    let entry = cache.entry(package.clone()).or_default();
                    if entry.in_flight
                        || (!force && entry.expires_at.is_some_and(|expires| now < expires))
                    {
                        return false;
                    }
                    entry.in_flight = true;
                    true
                })
                .collect::<Vec<_>>()
        };

        let responses = thread::scope(|scope| {
            let workers = fetch
                .into_iter()
                .map(|package| {
                    let client = &self.client;
                    let worker_package = package.clone();
                    (
                        package,
                        scope.spawn(move || fetch_latest(client, &worker_package)),
                    )
                })
                .collect::<Vec<_>>();
            workers
                .into_iter()
                .map(|(package, worker)| {
                    let result = worker.join().unwrap_or(Err(()));
                    (package, result)
                })
                .collect::<Vec<_>>()
        });

        let mut cache = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for (package, result) in responses {
            let entry = cache.entry(package).or_default();
            entry.in_flight = false;
            match result {
                Ok(latest) => {
                    let (checked_at, checked_at_epoch) = timestamp_now();
                    entry.latest_version = Some(latest);
                    entry.checked_at = Some(checked_at);
                    entry.checked_at_epoch = Some(checked_at_epoch);
                    entry.expires_at = Some(Instant::now() + SUCCESS_TTL);
                }
                Err(()) => entry.expires_at = Some(Instant::now() + FAILURE_TTL),
            }
        }
        let probed = self
            .probed_versions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        build_view(items, &cache, &probed)
    }
}

fn is_usable_version(version: &str) -> bool {
    let trimmed = version.trim();
    !trimmed.is_empty() && trimmed != "0.0.0" && parse_version(trimmed).is_some()
}

fn installed_version_for(
    item: &AgentDiscovery,
    probed: &HashMap<PathBuf, String>,
) -> Option<String> {
    let primary = item.executables.first()?;
    primary
        .package_version
        .as_deref()
        .filter(|version| is_usable_version(version))
        .map(str::to_owned)
        .or_else(|| probed.get(&primary.executable).cloned())
        .or_else(|| {
            primary
                .package_version
                .as_deref()
                .filter(|version| !version.trim().is_empty() && *version != "0.0.0")
                .map(str::to_owned)
        })
}

fn update_cache_keys(
    items: &[AgentDiscovery],
    probed: &HashMap<PathBuf, String>,
) -> BTreeSet<String> {
    items
        .iter()
        .filter_map(|item| update_cache_key(item, probed))
        .collect()
}

fn resolved_cache_key(
    agent_id: &str,
    package_name: Option<&str>,
    detected_key: Option<String>,
) -> Option<String> {
    let discovered_package = discovered_package_override(agent_id, package_name);
    match (agent_id, discovered_package, detected_key) {
        ("pi", Some(name), _) => Some(name.to_owned()),
        ("opencode", Some(name), None) => Some(name.to_owned()),
        (_, _, key) => key,
    }
}

fn update_cache_key(item: &AgentDiscovery, probed: &HashMap<PathBuf, String>) -> Option<String> {
    let executable = item.executables.first()?;
    let installed_version = installed_version_for(item, probed);
    let detected = detect_install_method_detailed(
        &item.agent_id,
        &executable.executable,
        Some(executable.discovered_path.as_path()),
        installed_version.as_deref(),
        executable.package_name.as_deref(),
    );
    resolved_cache_key(
        &item.agent_id,
        executable.package_name.as_deref(),
        detected.cache_key,
    )
}

fn build_view(
    discoveries: &[AgentDiscovery],
    cache: &HashMap<String, CacheEntry>,
    probed: &HashMap<PathBuf, String>,
) -> AgentUpdatesView {
    let mut latest_checked: Option<(u64, String)> = None;
    let items = discoveries
        .iter()
        .map(|item| {
            let primary = item.executables.first();
            let installed_version = installed_version_for(item, probed);
            let detected = primary.map_or(
                DetectedUpdate {
                    method: InstallMethod::Unknown,
                    package: None,
                    cache_key: None,
                    display_command: None,
                },
                |executable| {
                    detect_install_method_detailed(
                        &item.agent_id,
                        &executable.executable,
                        Some(executable.discovered_path.as_path()),
                        installed_version.as_deref(),
                        executable.package_name.as_deref(),
                    )
                },
            );
            let cache_key = resolved_cache_key(
                &item.agent_id,
                primary.and_then(|executable| executable.package_name.as_deref()),
                detected.cache_key,
            );
            let cached = cache_key.as_ref().and_then(|key| cache.get(key));
            if let Some(entry) = cached
                && let (Some(epoch), Some(stamp)) =
                    (entry.checked_at_epoch, entry.checked_at.as_ref())
                && latest_checked
                    .as_ref()
                    .is_none_or(|(best, _)| epoch > *best)
            {
                latest_checked = Some((epoch, stamp.clone()));
            }
            let latest_version = cached.and_then(|entry| entry.latest_version.clone());
            AgentUpdateInfo {
                agent_id: item.agent_id.clone(),
                update_available: latest_version
                    .as_deref()
                    .zip(installed_version.as_deref())
                    .is_some_and(|(latest, installed)| is_newer(latest, installed)),
                latest_version,
                checked_at: cached.and_then(|entry| entry.checked_at.clone()),
                installed_version,
                install_method: detected.method,
                update_command: detected.display_command,
            }
        })
        .collect::<Vec<_>>();
    AgentUpdatesView {
        items,
        checked_at: latest_checked.map(|(_, stamp)| stamp),
    }
}

fn fetch_latest(client: &ureq::Agent, cache_key: &str) -> Result<String, ()> {
    if let Some(pypi_package) = cache_key.strip_prefix("pypi:") {
        return fetch_pypi_latest(client, pypi_package);
    }
    if cache_key == "grok:stable" {
        return fetch_grok_latest(client);
    }
    fetch_npm_latest(client, cache_key)
}

fn fetch_npm_latest(client: &ureq::Agent, package: &str) -> Result<String, ()> {
    let encoded_package = package.replace('/', "%2f");
    let url = format!("https://registry.npmjs.org/{encoded_package}/latest");
    let bytes = fetch_bounded_bytes(client, &url, MAX_RESPONSE_BYTES)?;
    let response: Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
    let version = response
        .get("version")
        .and_then(Value::as_str)
        .filter(|version| parse_version(version).is_some())
        .ok_or(())?;
    Ok(version.to_owned())
}

fn fetch_pypi_latest(client: &ureq::Agent, package: &str) -> Result<String, ()> {
    let url = format!("https://pypi.org/pypi/{package}/json");
    let bytes = fetch_bounded_bytes(client, &url, MAX_RESPONSE_BYTES)?;
    let response: Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
    let version = response
        .get("info")
        .and_then(|info| info.get("version"))
        .and_then(Value::as_str)
        .filter(|version| parse_version(version).is_some())
        .ok_or(())?;
    Ok(version.to_owned())
}

fn fetch_grok_latest(client: &ureq::Agent) -> Result<String, ()> {
    for url in GROK_RELEASE_URLS {
        if let Ok(bytes) = fetch_bounded_bytes(client, url, 256)
            && let Ok(text) = std::str::from_utf8(&bytes)
        {
            let trimmed = text.trim();
            let stripped = trimmed.strip_prefix('v').unwrap_or(trimmed);
            if parse_version(stripped).is_some() {
                return Ok(stripped.to_owned());
            }
        }
    }
    Err(())
}

fn fetch_bounded_bytes(client: &ureq::Agent, url: &str, max_bytes: usize) -> Result<Vec<u8>, ()> {
    let request = ureq::http::Request::builder()
        .method("GET")
        .uri(url)
        .header("accept", "application/json, text/plain")
        .header("accept-encoding", "identity")
        .header("user-agent", "prismlab")
        .body(Vec::<u8>::new())
        .map_err(|_| ())?;
    let request = client
        .configure_request(request)
        .timeout_global(Some(REQUEST_TIMEOUT))
        .build();
    let mut response = client.run(request).map_err(|_| ())?;
    if response.status().as_u16() != 200 {
        return Err(());
    }
    let mut bytes = Vec::new();
    response
        .body_mut()
        .as_reader()
        .take(max_bytes as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() > max_bytes {
        return Err(());
    }
    Ok(bytes)
}

fn strip_ansi(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == 0x1b {
            match bytes.get(index + 1).copied() {
                Some(b'[') => {
                    index += 2;
                    while index < bytes.len() && !(0x40..=0x7e).contains(&bytes[index]) {
                        index += 1;
                    }
                    if index < bytes.len() {
                        index += 1;
                    }
                    continue;
                }
                Some(b']') => {
                    index += 2;
                    while index < bytes.len() {
                        if bytes[index] == 0x07 {
                            index += 1;
                            break;
                        }
                        if bytes[index] == 0x1b && bytes.get(index + 1) == Some(&b'\\') {
                            index += 2;
                            break;
                        }
                        index += 1;
                    }
                    continue;
                }
                _ => {}
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn sanitize_update_output(bytes: &[u8]) -> String {
    let text = strip_ansi(&String::from_utf8_lossy(bytes));
    let mut redacted = String::with_capacity(text.len().min(MAX_UPDATE_OUTPUT_BYTES));
    for (line_index, line) in text.lines().enumerate() {
        if line_index > 0 {
            redacted.push('\n');
        }
        redacted.push_str(&redact_line_secrets(line));
    }
    if redacted.len() > MAX_UPDATE_OUTPUT_BYTES {
        let mut end = MAX_UPDATE_OUTPUT_BYTES;
        while end > 0 && !redacted.is_char_boundary(end) {
            end -= 1;
        }
        redacted.truncate(end);
    }
    redacted.trim().to_owned()
}

fn redact_line_secrets(line: &str) -> String {
    let mut result = String::with_capacity(line.len());
    let mut first = true;
    let mut redact_next = false;
    for token in line.split(' ') {
        if !first {
            result.push(' ');
        }
        first = false;
        if token.eq_ignore_ascii_case("authorization:") {
            result.push_str(token);
            redact_next = true;
            continue;
        }
        if token.eq_ignore_ascii_case("bearer")
            || (redact_next && token.eq_ignore_ascii_case("basic"))
        {
            result.push_str(token);
            redact_next = true;
            continue;
        }
        if redact_next {
            redact_next = false;
            if !token.is_empty() {
                result.push_str("[REDACTED]");
                continue;
            }
        }
        result.push_str(&redact_token(token));
    }
    result
}

fn redact_token(token: &str) -> String {
    // Strip URL userinfo credentials (`https://user:pass@host/...`).
    if let Some(scheme_end) = token.find("://") {
        let after_scheme = &token[scheme_end + 3..];
        let authority_end = after_scheme
            .find(['/', '?', '#'])
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..authority_end];
        if let Some(at) = authority.rfind('@') {
            return format!(
                "{}://[REDACTED]@{}",
                &token[..scheme_end],
                &after_scheme[at + 1..]
            );
        }
    }

    // Redact `key=value` assignments for sensitive key names.
    if let Some((key, value)) = token.split_once('=')
        && !value.is_empty()
    {
        let lower = key.to_ascii_lowercase();
        if lower.ends_with("token")
            || lower.ends_with("api_key")
            || lower.ends_with("apikey")
            || lower.ends_with("secret")
            || lower.ends_with("password")
            || lower == "_auth"
            || lower == "_authtoken"
        {
            return format!("{key}=[REDACTED]");
        }
    }

    // Redact recognizable credential prefixes.
    let trimmed = token.trim_matches(|ch: char| matches!(ch, '"' | '\'' | ',' | ';'));
    for prefix in [
        "sk-",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "github_pat_",
        "npm_",
        "AIza",
        "xoxb-",
        "xoxp-",
    ] {
        if let Some(rest) = trimmed.strip_prefix(prefix)
            && rest.len() >= 12
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        {
            return "[REDACTED]".to_owned();
        }
    }

    token.to_owned()
}

fn timestamp_now() -> (String, u64) {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (seconds / 86_400) as i64;
    let day_seconds = seconds % 86_400;
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = month_prime + if month_prime < 10 { 3 } else { -9 };
    if month <= 2 {
        year += 1;
    }
    let hour = day_seconds / 3_600;
    let minute = day_seconds % 3_600 / 60;
    let second = day_seconds % 60;
    (
        format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z"),
        seconds,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_config::DiscoveredExecutable;

    fn executable(agent_id: &str, path: &str, version: Option<&str>) -> AgentDiscovery {
        AgentDiscovery {
            agent_id: agent_id.into(),
            status: super::super::DiscoveryStatus::ExecutableFound,
            executables: vec![DiscoveredExecutable {
                discovered_path: PathBuf::from(path),
                executable: PathBuf::from(path),
                node_executable: None,
                package_name: None,
                package_version: version.map(str::to_owned),
            }],
            traces: Vec::new(),
            diagnostics: Vec::new(),
            searched_locations: Vec::new(),
        }
    }

    #[test]
    fn compares_semver_components_and_prereleases() {
        assert!(is_newer("v2.1.332", "2.1.87"));
        assert!(is_newer("2.1.87.1", "2.1.87"));
        assert!(is_newer("2.1.0", "2.0.99"));
        assert!(is_newer("1.0.0", "1.0.0-rc.9"));
        assert!(is_newer("1.0.0-rc.10", "1.0.0-rc.9"));
        assert!(!is_newer("1.0.0-rc.9", "1.0.0"));
        assert!(!is_newer("1.2.3+build.2", "1.2.3+build.1"));
        assert!(!is_newer("latest", "1.2.3"));
    }

    #[test]
    fn extracts_semver_from_cli_version_output() {
        assert_eq!(
            extract_semver("2.1.296 (Claude Code)").as_deref(),
            Some("2.1.296")
        );
        assert_eq!(
            extract_semver("codex-cli 0.163.0").as_deref(),
            Some("0.163.0")
        );
        assert_eq!(extract_semver("v1.19.3").as_deref(), Some("1.19.3"));
        assert_eq!(
            extract_semver("kimi, version 2.2.0").as_deref(),
            Some("2.2.0")
        );
        assert_eq!(
            extract_semver("2026.10.01-e373342").as_deref(),
            Some("2026.10.01-e373342")
        );
        assert_eq!(extract_semver("latest"), None);
    }

    #[test]
    fn detects_self_and_package_manager_update_paths() {
        assert_eq!(
            detect_install_method(
                "claude",
                Path::new(r"C:\Users\me\.local\bin\claude.exe"),
                Some("2.1.332"),
            ),
            (
                InstallMethod::SelfUpdater,
                Some("@anthropic-ai/claude-code".into()),
                Some("claude update".into()),
            )
        );
        assert_eq!(
            detect_install_method(
                "opencode",
                Path::new(r"C:\Users\me\AppData\Roaming\npm\node_modules\opencode-ai\bin\opencode"),
                Some("1.19.3"),
            ),
            (
                InstallMethod::Npm,
                Some("opencode-ai".into()),
                Some("npm install -g opencode-ai@latest".into()),
            )
        );
        assert_eq!(
            detect_install_method(
                "opencode",
                Path::new(r"C:\Users\me\.opencode\bin\opencode.exe"),
                Some("2.1.0"),
            ),
            (
                InstallMethod::SelfUpdater,
                Some("@opencode/cli".into()),
                Some("opencode upgrade".into()),
            )
        );
        assert_eq!(
            detect_install_method(
                "opencode",
                Path::new(r"C:\Users\me\.opencode\bin\opencode.exe"),
                None,
            ),
            (
                InstallMethod::SelfUpdater,
                None,
                Some("opencode upgrade".into()),
            )
        );
        assert_eq!(
            detect_install_method(
                "omp",
                Path::new(r"C:\Users\me\AppData\Local\omp\omp.exe"),
                Some("18.12.4"),
            ),
            (
                InstallMethod::SelfUpdater,
                Some("@oh-my-pi/pi-coding-agent".into()),
                Some("omp update".into()),
            )
        );
        assert_eq!(
            detect_install_method(
                "omp",
                Path::new(r"C:\Users\me\.bun\bin\omp.exe"),
                Some("18.12.4"),
            )
            .0,
            InstallMethod::Bun
        );
        assert_eq!(
            detect_install_method(
                "grok-build",
                Path::new(r"C:\Users\me\.grok\bin\grok.exe"),
                Some("1.0.62"),
            ),
            (InstallMethod::SelfUpdater, None, Some("grok update".into()),)
        );
        assert_eq!(
            detect_install_method(
                "kimi",
                Path::new(r"C:\Users\me\.local\bin\kimi.exe"),
                Some("1.2.0"),
            ),
            (
                InstallMethod::Uv,
                Some("kimi-cli".into()),
                Some("uv tool upgrade kimi-cli".into()),
            )
        );
        assert_eq!(
            detect_install_method(
                "qwen",
                Path::new(r"C:\Users\me\scoop\apps\nodejs\current\bin\qwen.cmd"),
                Some("0.27.0"),
            ),
            (
                InstallMethod::Npm,
                Some("@qwen-code/qwen-code".into()),
                Some("npm install -g @qwen-code/qwen-code@latest".into()),
            )
        );
        assert_eq!(
            detect_install_method(
                "dsh",
                Path::new(r"C:\Program Files\nodejs\dsh.cmd"),
                Some("0.2.1"),
            ),
            (
                InstallMethod::Npm,
                Some("@deepseek-ai/dsh".into()),
                Some("npm install -g @deepseek-ai/dsh@latest".into()),
            )
        );
        assert_eq!(
            detect_install_method(
                "hermes",
                Path::new(r"C:\Users\me\AppData\Roaming\npm\node_modules\hermes-agent\bin\hermes"),
                Some("0.1.0"),
            ),
            (InstallMethod::Unknown, None, None)
        );
    }

    #[test]
    fn resolves_server_side_update_command_with_package_name_precedence() {
        let pi_spec = resolve_update_command(
            "pi",
            Path::new(r"C:\Users\me\.bun\bin\pi.exe"),
            Some("1.3.0"),
            Some("@earendil-works/pi-coding-agent"),
        )
        .unwrap();
        assert_eq!(
            pi_spec.display,
            "bun add -g @earendil-works/pi-coding-agent@latest"
        );
        assert_eq!(
            pi_spec.args,
            vec!["add", "-g", "@earendil-works/pi-coding-agent@latest"]
        );

        let claude_path = Path::new(r"C:\Users\me\.local\bin\claude.exe");
        let claude_spec =
            resolve_update_command("claude", claude_path, Some("2.1.332"), None).unwrap();
        assert_eq!(claude_spec.program, claude_path.to_string_lossy());
        assert_eq!(claude_spec.args, vec!["update"]);
        assert_eq!(claude_spec.display, "claude update");

        assert!(
            resolve_update_command("hermes", Path::new(r"C:\bin\hermes.exe"), None, None).is_none()
        );
    }

    #[test]
    fn cached_view_uses_cached_npm_version_and_probed_fallback_for_primary_executable() {
        let cache = UpdateCheckCache::default();
        let mut entries = cache.entries.lock().unwrap();
        entries.insert(
            "@anthropic-ai/claude-code".into(),
            CacheEntry {
                latest_version: Some("2.2.0".into()),
                checked_at: Some("2026-11-25T00:00:00Z".into()),
                checked_at_epoch: Some(1_795_564_800),
                expires_at: Some(Instant::now() + SUCCESS_TTL),
                in_flight: false,
            },
        );
        drop(entries);

        let path = r"C:\Users\me\.local\bin\claude.exe";
        cache.record_probed_version(Path::new(path), Some("2.1.332".into()));
        let items = [executable("claude", path, None)];

        let view = cache.cached_view(&items);

        assert_eq!(view.checked_at.as_deref(), Some("2026-11-25T00:00:00Z"));
        assert_eq!(view.items[0].installed_version.as_deref(), Some("2.1.332"));
        assert_eq!(view.items[0].latest_version.as_deref(), Some("2.2.0"));
        assert!(view.items[0].update_available);
        assert_eq!(view.items[0].install_method, InstallMethod::SelfUpdater);
        assert_eq!(
            view.items[0].update_command.as_deref(),
            Some("claude update")
        );

        cache.invalidate_package("@anthropic-ai/claude-code");
        cache.invalidate_executable(Path::new(path));
        let cleared = cache.cached_view(&items);
        assert_eq!(cleared.items[0].installed_version, None);
        assert_eq!(cleared.items[0].latest_version, None);
    }

    #[test]
    fn sanitizes_ansi_and_redacts_accidental_tokens_in_output() {
        let raw = b"\x1b[32mUpdated\x1b[0m Authorization: Bearer supersecrettoken123456 https://user:pass@registry.example.com/pkg npm_1234567890abcdef";
        let clean = sanitize_update_output(raw);
        assert!(!clean.contains("supersecrettoken123456"));
        assert!(!clean.contains("user:pass"));
        assert!(!clean.contains("npm_1234567890abcdef"));
        assert!(clean.contains("Updated"));
        assert!(clean.contains("Authorization: Bearer [REDACTED]"));
    }
}
