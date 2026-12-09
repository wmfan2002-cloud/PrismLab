use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::json;

use crate::{
    Result,
    config::{Options, fresh_id},
    connection::{Connection, InstallationMatch, explicit_exit_recorded, normal_exit_recorded},
    upgrade::{self, Resolution},
};

pub const START_TIMEOUT: Duration = Duration::from_secs(30);
pub const EXIT_TIMEOUT: Duration = Duration::from_secs(15);
pub const MAX_RESTARTS_PER_WINDOW: usize = 2;
pub const RESTART_WINDOW: Duration = Duration::from_secs(300);
const POLL: Duration = Duration::from_millis(100);
const FAST_POLL: Duration = Duration::from_millis(15);
const MEDIUM_POLL: Duration = Duration::from_millis(50);
const ATTACHED_HEARTBEAT: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub enum Control {
    /// The native window is already hidden. Stop only our owned sidecar, then exit.
    ShutdownAndExit,
    NavigationFailed,
    Loaded,
    InstallationChoice {
        prompt_id: String,
        use_existing: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionMode {
    Owned,
    Existing,
    ExistingUnverified,
}

impl ConnectionMode {
    pub fn window_title(self) -> String {
        let version = env!("CARGO_PKG_VERSION");
        match self {
            Self::Owned => format!("PrismLab {version}"),
            Self::Existing => format!("PrismLab {version} — 已连接现有后台"),
            Self::ExistingUnverified => format!("PrismLab {version} — 使用版本未匹配的现有后台"),
        }
    }
}

#[derive(Debug)]
pub enum Event {
    Connected(Connection, ConnectionMode),
    InstallationCheck {
        prompt_id: String,
        matched: InstallationMatch,
    },
    Message(&'static str, String),
    ServiceEnded {
        service_id: String,
        code: i32,
    },
    /// Lifecycle completion, including silent native shutdown.
    Exit(i32),
}

#[derive(Debug, Default)]
pub struct RestartBudget {
    restarts: VecDeque<Instant>,
}

impl RestartBudget {
    pub fn allow(&mut self) -> bool {
        self.allow_at(Instant::now())
    }

    pub fn allow_at(&mut self, now: Instant) -> bool {
        while let Some(&oldest) = self.restarts.front() {
            if now.saturating_duration_since(oldest) >= RESTART_WINDOW {
                self.restarts.pop_front();
            } else {
                break;
            }
        }
        if self.restarts.len() >= MAX_RESTARTS_PER_WINDOW {
            return false;
        }
        self.restarts.push_back(now);
        true
    }
}

#[derive(Debug)]
pub struct Assets {
    pub backend: PathBuf,
    pub web: PathBuf,
}

#[derive(Debug)]
struct Owned {
    child: Child,
    connection: Connection,
}

impl Drop for Owned {
    fn drop(&mut self) {
        // EOF invokes the service's durable pause/closure path even if the UI
        // encounters an error. Never signal a PID obtained from a record.
        self.child.stdin.take();
    }
}

fn spawn(options: &Options, assets: &Assets, ready: &Path) -> Result<Child> {
    let mut command = Command::new(&assets.backend);
    command
        .args(["--workspace"])
        .arg(&options.workspace)
        .arg("--private-state")
        .arg(&options.private_state)
        .args(["--project", &options.project])
        .arg("--web-dir")
        .arg(&assets.web)
        .args(["--port", "0"])
        .arg("--ready-file")
        .arg(ready)
        .arg("--parent-stdin")
        .arg("--agent-config-root")
        .arg(&options.agent_config)
        .current_dir(&options.workspace)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(target_os = "macos")]
    command.env("PATH", macos_process_path());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
        .spawn()
        .map_err(|_| "无法启动已打包的本地服务；请检查程序与桥接程序是否完整。".into())
}

#[cfg(any(target_os = "macos", test))]
const MACOS_MINIMAL_SYSTEM_DIRS: [&str; 4] = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];

#[cfg(any(target_os = "macos", test))]
fn is_minimal_launchd_path(inherited: &[PathBuf]) -> bool {
    inherited.iter().all(|path| {
        MACOS_MINIMAL_SYSTEM_DIRS
            .iter()
            .any(|dir| path == Path::new(dir))
    })
}

#[cfg(any(target_os = "macos", test))]
fn compose_macos_path_entries(
    inherited: Vec<PathBuf>,
    preferred: Vec<PathBuf>,
    system: Vec<PathBuf>,
) -> Vec<PathBuf> {
    use std::collections::BTreeSet;

    let mut result = Vec::with_capacity(inherited.len() + preferred.len() + system.len());
    let mut seen = BTreeSet::new();
    let mut push_unique = |path: PathBuf| {
        if seen.insert(path.clone()) {
            result.push(path);
        }
    };

    if is_minimal_launchd_path(&inherited) {
        for path in preferred {
            push_unique(path);
        }
        for path in inherited {
            push_unique(path);
        }
    } else {
        for path in inherited {
            push_unique(path);
        }
        for path in preferred {
            push_unique(path);
        }
    }
    for path in system {
        push_unique(path);
    }
    result
}

#[cfg(any(target_os = "macos", test))]
fn parse_semver_key(name: &str) -> Option<(u64, u64, u64, bool)> {
    let trimmed = name.trim();
    let stripped = trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed);
    let without_build = stripped.split('+').next().unwrap_or(stripped);
    let is_stable = !without_build.contains('-');
    let core = without_build.split('-').next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = match parts.next() {
        Some(part) => part.parse::<u64>().ok()?,
        None => 0,
    };
    let patch = match parts.next() {
        Some(part) => part.parse::<u64>().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch, is_stable))
}

#[cfg(any(target_os = "macos", test))]
fn compare_semver_desc(a: &str, b: &str) -> std::cmp::Ordering {
    parse_semver_key(b)
        .cmp(&parse_semver_key(a))
        .then_with(|| b.cmp(a))
}

#[cfg(any(target_os = "macos", test))]
fn sorted_version_subdirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut named: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            path.is_dir().then(|| {
                let name = entry.file_name().to_string_lossy().into_owned();
                (name, path)
            })
        })
        .collect();
    named.sort_by(|(a, _), (b, _)| compare_semver_desc(a, b));
    named.into_iter().map(|(_, path)| path).collect()
}

#[cfg(any(target_os = "macos", test))]
fn match_nvm_version_target(target: &str, sorted_versions: &[PathBuf]) -> Option<PathBuf> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return None;
    }
    if matches!(trimmed, "node" | "stable") {
        return sorted_versions.first().cloned();
    }
    let normalized = trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed);
    if let Some(found) = sorted_versions.iter().find(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                let name_norm = name.strip_prefix(['v', 'V']).unwrap_or(name);
                name == trimmed || name_norm == normalized
            })
    }) {
        return Some(found.clone());
    }
    if normalized
        .split('.')
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
    {
        let prefix = format!("{normalized}.");
        return sorted_versions
            .iter()
            .find(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        let name_norm = name.strip_prefix(['v', 'V']).unwrap_or(name);
                        name_norm.starts_with(&prefix)
                    })
            })
            .cloned();
    }
    None
}

#[cfg(any(target_os = "macos", test))]
fn resolve_nvm_default_version_dir(nvm_dir: &Path, sorted_versions: &[PathBuf]) -> Option<PathBuf> {
    let mut target = std::fs::read_to_string(nvm_dir.join("alias/default"))
        .ok()?
        .trim()
        .to_owned();
    let alias_root = nvm_dir.join("alias");
    for _ in 0..8 {
        if target.is_empty() {
            return None;
        }
        if let Some(matched) = match_nvm_version_target(&target, sorted_versions) {
            return Some(matched);
        }
        if target.starts_with('/')
            || target.contains('\\')
            || target
                .split('/')
                .any(|seg| seg.is_empty() || seg == "." || seg == "..")
        {
            return None;
        }
        let next = std::fs::read_to_string(alias_root.join(&target)).ok()?;
        let next = next.trim().to_owned();
        if next == target {
            return None;
        }
        target = next;
    }
    None
}

#[cfg(any(target_os = "macos", test))]
fn collect_nvm_bins(nvm: &Path) -> Vec<PathBuf> {
    let mut bins = Vec::new();
    let current_bin = nvm.join("current/bin");
    if current_bin.is_dir() {
        bins.push(current_bin);
    }
    let sorted_versions = sorted_version_subdirs(&nvm.join("versions/node"));
    if let Some(default_dir) = resolve_nvm_default_version_dir(nvm, &sorted_versions) {
        let bin = default_dir.join("bin");
        if bin.is_dir() {
            bins.push(bin);
        }
    }
    for version in sorted_versions.into_iter().take(64) {
        let bin = version.join("bin");
        if bin.is_dir() {
            bins.push(bin);
        }
    }
    bins
}

#[cfg(any(target_os = "macos", test))]
fn collect_fnm_bins(root: &Path) -> Vec<PathBuf> {
    let mut bins = Vec::new();
    let default_bin = root.join("aliases/default/bin");
    if default_bin.is_dir() {
        bins.push(default_bin);
    }
    for version in sorted_version_subdirs(&root.join("node-versions"))
        .into_iter()
        .take(64)
    {
        let bin = version.join("installation/bin");
        if bin.is_dir() {
            bins.push(bin);
        }
    }
    bins
}

/// Finder-launched apps inherit a minimal launchd PATH (`/usr/bin:/bin:/usr/sbin:/sbin`),
/// unlike interactive shells. When only those system directories are present, place Homebrew
/// and user toolchain/version-manager directories ahead of them; otherwise preserve the
/// inherited shell PATH first and append any missing standard locations.
#[cfg(target_os = "macos")]
fn macos_process_path() -> std::ffi::OsString {
    use std::env;

    let inherited = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|path| path.is_absolute())
        .collect::<Vec<_>>();
    let mut preferred = Vec::new();
    let mut push_preferred = |path: PathBuf| {
        if path.is_absolute() && path.is_dir() {
            preferred.push(path);
        }
    };
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());

    for path in [
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
        "/usr/local/bin",
        "/usr/local/sbin",
    ] {
        push_preferred(PathBuf::from(path));
    }
    if let Some(home) = home.as_ref() {
        for relative in [
            ".local/bin",
            ".cargo/bin",
            ".bun/bin",
            ".volta/bin",
            ".yarn/bin",
            ".asdf/shims",
            ".local/share/mise/shims",
            ".mise/shims",
            "Library/pnpm",
            "Library/npm/bin",
        ] {
            push_preferred(home.join(relative));
        }
    }
    if let Some(nvm) = env::var_os("NVM_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| home.as_ref().map(|h| h.join(".nvm")))
    {
        for bin in collect_nvm_bins(&nvm) {
            push_preferred(bin);
        }
    }
    for root in [
        env::var_os("FNM_DIR").map(PathBuf::from),
        home.as_ref().map(|h| h.join(".local/share/fnm")),
        home.as_ref()
            .map(|h| h.join("Library/Application Support/fnm")),
    ]
    .into_iter()
    .flatten()
    .filter(|path| path.is_absolute())
    {
        for bin in collect_fnm_bins(&root) {
            push_preferred(bin);
        }
    }
    for name in [
        "PNPM_HOME",
        "BUN_INSTALL",
        "VOLTA_HOME",
        "CARGO_HOME",
        "UV_TOOL_BIN_DIR",
        "PIPX_BIN_DIR",
    ] {
        if let Some(root) = env::var_os(name).map(PathBuf::from) {
            push_preferred(
                if matches!(name, "BUN_INSTALL" | "VOLTA_HOME" | "CARGO_HOME") {
                    root.join("bin")
                } else {
                    root
                },
            );
        }
    }
    if let Some(prefix) = env::var_os("NPM_CONFIG_PREFIX").map(PathBuf::from) {
        push_preferred(prefix.join("bin"));
    }
    if let Some(global) = env::var_os("YARN_GLOBAL_FOLDER").map(PathBuf::from) {
        push_preferred(global.join("global/node_modules/.bin"));
        push_preferred(global.join("bin"));
    }

    let system = MACOS_MINIMAL_SYSTEM_DIRS
        .into_iter()
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_dir())
        .collect::<Vec<_>>();

    let paths = compose_macos_path_entries(inherited, preferred, system);
    env::join_paths(paths).unwrap_or_default()
}

fn stop_child(child: &mut Child, deadline: Instant) -> bool {
    child.stdin.take();
    let force_at = deadline
        .checked_sub(Duration::from_millis(500))
        .unwrap_or(deadline);
    while Instant::now() < force_at {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return false;
        }
        thread::sleep(POLL);
    }
    // The held Child is our spawn, not a discovered or attached service.
    let _ = child.kill();
    while Instant::now() < deadline {
        if matches!(child.try_wait(), Ok(Some(_))) {
            break;
        }
        thread::sleep(POLL);
    }
    true
}

fn cancel_requested(controls: &Receiver<Control>, intent: &AtomicBool) -> bool {
    loop {
        match controls.try_recv() {
            Ok(Control::ShutdownAndExit) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                intent.store(true, Ordering::SeqCst);
                return true;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => return intent.load(Ordering::SeqCst),
            _ => {}
        }
    }
}

/// Startup failure stays visible while waiting for the owned child. An explicit
/// quit switches to bounded cleanup after the native controller hides the window.
fn cancel_start(
    child: &mut Child,
    deadline: Instant,
    intent: &AtomicBool,
    notify: &impl Fn(Event),
) -> bool {
    child.stdin.take();
    let mut warned = false;
    loop {
        if intent.load(Ordering::SeqCst) {
            let forced = stop_child(child, Instant::now() + EXIT_TIMEOUT);
            return !forced && matches!(child.try_wait(), Ok(Some(status)) if status.success());
        }
        match child.try_wait() {
            Ok(Some(status)) => return status.success() && !warned,
            _ if !warned && Instant::now() >= deadline => {
                warned = true;
                notify(Event::Message("退出状态需要核对", "取消启动后，服务尚未确认结束。窗口继续等待自己的服务，不强制结束进程，也不把未知结果当作正常退出。".into()));
            }
            _ => {}
        }
        thread::sleep(POLL);
    }
}

fn start(
    options: &Options,
    assets: &Assets,
    controls: &Receiver<Control>,
    intent: &AtomicBool,
    notify: &impl Fn(Event),
) -> Result<Option<Owned>> {
    if cancel_requested(controls, intent) {
        return Ok(None);
    }
    let ready = options
        .private_state
        .join(format!("web-ready-desktop-{}.json", fresh_id()?));
    let mut child = spawn(options, assets, &ready)?;
    let deadline = Instant::now() + START_TIMEOUT;
    let mut attempt: u32 = 0;
    let result = loop {
        if cancel_requested(controls, intent) {
            break Ok(None);
        }
        match Connection::read(&ready, options, None) {
            Ok(Some(connection)) => match connection.status(options, Duration::from_secs(1)) {
                Ok(Some(_)) => break Ok(Some(connection)),
                Ok(None) => {}
                Err(error) => break Err(error),
            },
            Ok(None) => {}
            // Publication is not atomic; a partial write is only retried while
            // this exact, owned child is starting within its deadline.
            Err(_) if Instant::now() < deadline => {}
            Err(error) => break Err(error),
        }
        if let Ok(Some(status)) = child.try_wait() {
            break Err(format!(
                "本地服务在就绪前结束（退出码 {}）；工作区可能由其他启动器持有，或私有目录无法打开。",
                status.code().map_or("未知".into(), |v| v.to_string())
            ));
        }
        if Instant::now() >= deadline {
            break Err("本地服务未在 30 秒内完成启动。".into());
        }
        let sleep_for = if attempt < 20 {
            FAST_POLL
        } else if attempt < 40 {
            MEDIUM_POLL
        } else {
            POLL
        };
        attempt = attempt.saturating_add(1);
        thread::sleep(sleep_for);
    };
    let result = if cancel_requested(controls, intent) {
        if let Ok(Some(connection)) = result {
            let _ = shutdown(&mut Owned { child, connection }, options);
            return Ok(None);
        }
        Ok(None)
    } else {
        result
    };
    match result {
        Ok(Some(connection)) => Ok(Some(Owned { child, connection })),
        result => {
            let confirmed = if intent.load(Ordering::SeqCst) {
                // No authenticated connection exists yet. Closing parent stdin
                // is the startup equivalent of the normal shutdown handshake.
                let _ = stop_child(&mut child, Instant::now() + EXIT_TIMEOUT);
                return Ok(None);
            } else if options.smoke {
                !stop_child(&mut child, Instant::now() + Duration::from_secs(5))
                    && matches!(child.try_wait(), Ok(Some(status)) if status.success())
            } else {
                cancel_start(
                    &mut child,
                    Instant::now() + Duration::from_secs(5),
                    intent,
                    notify,
                )
            };
            if !confirmed {
                return Err("启动取消或失败后的服务退出未完整确认。".into());
            }
            result.map(|_| None)
        }
    }
}

pub fn remaining(deadline: Instant, maximum: Duration) -> Option<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|v| !v.is_zero())
        .map(|v| v.min(maximum))
}

fn shutdown(owned: &mut Owned, options: &Options) -> bool {
    let deadline = Instant::now() + EXIT_TIMEOUT;
    let graceful_deadline = deadline - Duration::from_secs(3);
    let command = fresh_id().unwrap_or_else(|_| "desktop-close".into());
    let mut unconfirmed = Vec::new();
    let mut needs_attention = false;
    while let Some(timeout) = remaining(graceful_deadline, Duration::from_secs(1)) {
        if matches!(owned.child.try_wait(), Ok(Some(status)) if status.success()) {
            return true;
        }
        let Ok(Some(status)) = owned.connection.status(options, timeout) else {
            break;
        };
        match status.phase.as_str() {
            "running" => {
                let _ = owned.connection.begin_shutdown(&status, &command, timeout);
            }
            "ready_to_exit" => {
                let Some(command) = status
                    .shutdown
                    .as_ref()
                    .and_then(|v| v["command_id"].as_str())
                else {
                    break;
                };
                let _ = owned.connection.post(
                    &format!("/api/v1/service/shutdown/{command}/finish"),
                    json!({
                        "service_id": owned.connection.service_id, "acknowledge_unconfirmed": false,
                    }),
                    timeout,
                );
            }
            "needs_attention" => {
                needs_attention = true;
                unconfirmed = status.shutdown.and_then(|v| v["projects"].as_array().cloned()).unwrap_or_default()
                    .into_iter().filter(|v| v["closure"] != "confirmed" || v["paused"] != true).map(|v| json!({
                        "project_id": v["project_id"], "conversation_id": v["conversation_id"], "error_code": v["error_code"],
                    })).collect();
                break;
            }
            _ => {}
        }
        thread::sleep(POLL);
    }
    let forced = stop_child(&mut owned.child, deadline);
    let success = !forced
        && !needs_attention
        && matches!(owned.child.try_wait(), Ok(Some(status)) if status.success());
    if !success {
        // No URLs, headers, tokens, native configuration or raw child output.
        let report = json!({"service_id": owned.connection.service_id, "forced": forced,
            "message": "桌面拥有的服务未完整确认正常退出；请重新打开后核对中断任务。", "unconfirmed": unconfirmed});
        if let Ok(bytes) = serde_json::to_vec_pretty(&report) {
            let _ = crate::close_behavior::write_bytes_atomic_safe(
                &options.private_state.join("desktop-last-exit.json"),
                &bytes,
            );
        }
    }
    success
}

#[cfg(test)]
pub fn supervise(
    options: Options,
    assets: Result<Assets>,
    controls: Receiver<Control>,
    notify: impl Fn(Event),
) {
    supervise_with_intent(
        options,
        assets,
        controls,
        Arc::new(AtomicBool::new(false)),
        notify,
    );
}

pub fn supervise_with_intent(
    options: Options,
    assets: Result<Assets>,
    controls: Receiver<Control>,
    close_intent: Arc<AtomicBool>,
    notify: impl Fn(Event),
) {
    let _keep_smoke_directory = &options.smoke_root;
    let assets = match assets {
        Ok(assets) => assets,
        Err(error) => {
            failed(&controls, &notify, options.smoke, error);
            return;
        }
    };
    match upgrade::resolve(&options, &assets, &controls, &notify) {
        Ok(Resolution::Attach(connection, mode)) => {
            attached(options, connection, mode, controls, notify);
            return;
        }
        Ok(Resolution::StartBundled) => {}
        Ok(Resolution::Closed) => {
            notify(Event::Exit(0));
            return;
        }
        Err(error) => {
            failed(&controls, &notify, options.smoke, error);
            return;
        }
    }
    let mut budget = RestartBudget::default();
    let mut previous_end: Option<String> = None;
    loop {
        let mut owned = match start(&options, &assets, &controls, &close_intent, &notify) {
            Ok(Some(owned)) => owned,
            Ok(None) => {
                if let Some(service_id) = previous_end {
                    notify(Event::ServiceEnded {
                        service_id,
                        code: 1,
                    });
                } else {
                    notify(Event::Exit(if options.smoke { 1 } else { 0 }));
                }
                return;
            }
            Err(error) => {
                if let Some(service_id) = previous_end {
                    notify(Event::Message("暂时无法打开工作台", error));
                    notify(Event::ServiceEnded {
                        service_id,
                        code: 1,
                    });
                    return;
                }
                if close_intent.load(Ordering::SeqCst) {
                    notify(Event::Message("退出状态需要核对", error));
                    notify(Event::Exit(1));
                    return;
                }
                // Another desktop/Web launch may have won WorkspaceLease.
                match upgrade::resolve(&options, &assets, &controls, &notify) {
                    Ok(Resolution::Attach(connection, mode)) => {
                        attached(options, connection, mode, controls, notify);
                        return;
                    }
                    Ok(Resolution::Closed) => {
                        notify(Event::Exit(0));
                        return;
                    }
                    Err(problem) => {
                        failed(&controls, &notify, options.smoke, problem);
                        return;
                    }
                    Ok(Resolution::StartBundled) => {
                        failed(&controls, &notify, options.smoke, error);
                        return;
                    }
                }
            }
        };
        // X can race the narrow return-from-start / publish-connection boundary.
        // A ready owned sidecar uses the same shutdown path before publication.
        if !options.smoke && close_intent.load(Ordering::SeqCst) {
            let _ = shutdown(&mut owned, &options);
            notify(Event::Exit(0));
            return;
        }
        notify(Event::Connected(
            owned.connection.clone(),
            ConnectionMode::Owned,
        ));
        if options.smoke {
            println!("smoke: owned sidecar ready; authenticated workspace identity verified");
        }
        let loaded_deadline = Instant::now() + START_TIMEOUT;
        let mut wait_error_reported = false;
        loop {
            match controls.recv_timeout(POLL) {
                Ok(Control::ShutdownAndExit) => {
                    let _ = shutdown(&mut owned, &options);
                    // shutdown records unconfirmed closure in desktop-last-exit.json.
                    // No status page or shutdown navigation is shown during exit.
                    notify(Event::Exit(0));
                    return;
                }
                Ok(Control::NavigationFailed) => {
                    notify(Event::Message(
                        "暂时无法打开工作台",
                        "页面导航失败；当前服务仍保留，窗口关闭不代替退出授权。".into(),
                    ));
                }
                Ok(Control::Loaded) if options.smoke => {
                    println!("smoke: WebView page loaded and React main/button rendered");
                    let success = shutdown(&mut owned, &options);
                    println!(
                        "smoke: owned sidecar shutdown {}",
                        if success { "confirmed" } else { "unconfirmed" }
                    );
                    notify(Event::Exit(if success { 0 } else { 1 }));
                    return;
                }
                Err(RecvTimeoutError::Disconnected) => {
                    if options.smoke {
                        shutdown(&mut owned, &options);
                    }
                    // Owner loss still closes parent stdin via Drop, but never
                    // force-kills through a connected interactive close path.
                    return;
                }
                _ => {}
            }
            if options.smoke && Instant::now() >= loaded_deadline {
                shutdown(&mut owned, &options);
                notify(Event::Exit(1));
                return;
            }
            match owned.child.try_wait() {
                Ok(Some(status))
                    if status.success()
                        || close_intent.load(Ordering::SeqCst)
                        || explicit_exit_recorded(&options, &owned.connection.service_id) =>
                {
                    notify(Event::ServiceEnded {
                        service_id: owned.connection.service_id.clone(),
                        code: if status.success() { 0 } else { 1 },
                    });
                    return;
                }
                Ok(Some(_)) if !options.smoke && budget.allow() => {
                    previous_end = Some(owned.connection.service_id.clone());
                    notify(Event::Message(
                        "正在恢复本地服务",
                        "服务意外结束，正在重新连接；已保存的工作保持暂停，等待核对。".into(),
                    ));
                    break;
                }
                Ok(Some(_)) => {
                    notify(Event::Message(
                        "暂时无法打开工作台",
                        "本地服务意外结束；自动恢复次数已用完。当前页面保留，请先核对未提交内容。"
                            .into(),
                    ));
                    notify(Event::ServiceEnded {
                        service_id: owned.connection.service_id.clone(),
                        code: 1,
                    });
                    return;
                }
                Err(_) if !wait_error_reported => {
                    wait_error_reported = true;
                    notify(Event::Message(
                        "退出状态需要核对",
                        "无法确认自有服务是否结束，当前页面与所有权继续保留。".into(),
                    ));
                }
                Ok(None) | Err(_) => {}
            }
        }
    }
}

fn attached(
    options: Options,
    connection: Connection,
    mode: ConnectionMode,
    controls: Receiver<Control>,
    notify: impl Fn(Event),
) {
    notify(Event::Connected(connection.clone(), mode));
    let mut missed: u8 = 0;
    loop {
        match controls.recv_timeout(ATTACHED_HEARTBEAT) {
            Ok(Control::ShutdownAndExit) => {
                notify(Event::Exit(0));
                return;
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Ok(Control::NavigationFailed) => {
                notify(Event::Message(
                    "暂时无法打开工作台",
                    "页面导航失败，外部后台保持原有归属。".into(),
                ));
            }
            _ => {}
        }
        match connection.is_alive(&options, Duration::from_secs(1)) {
            // A live listener (including during 'exiting') is not proof of actual end.
            Ok(true) => missed = 0,
            Ok(false) if normal_exit_recorded(&options, &connection.service_id) => {
                notify(Event::ServiceEnded {
                    service_id: connection.service_id.clone(),
                    code: 0,
                });
                return;
            }
            Ok(false) => {
                missed = missed.saturating_add(1);
                if missed == 3 {
                    notify(Event::Message(
                        "暂时无法打开工作台",
                        "已连接的后台服务断开。当前页面保留；桌面不会重启或终止外部后台。".into(),
                    ));
                }
            }
            Err(error) => {
                if missed < 3 {
                    notify(Event::Message("暂时无法打开工作台", error));
                }
                missed = 3;
            }
        }
    }
}

fn failed(controls: &Receiver<Control>, notify: &impl Fn(Event), smoke: bool, error: String) {
    notify(Event::Message("暂时无法打开工作台", error));
    if !smoke {
        while let Ok(control) = controls.recv() {
            if matches!(control, Control::ShutdownAndExit) {
                notify(Event::Exit(0));
                return;
            }
        }
    }
    notify(Event::Exit(1));
}

#[cfg(test)]
#[path = "tests/lifecycle.rs"]
mod tests;

#[cfg(test)]
mod macos_path_tests {
    use std::{fs, path::PathBuf};

    use super::{
        collect_fnm_bins, collect_nvm_bins, compare_semver_desc, compose_macos_path_entries,
        is_minimal_launchd_path,
    };

    #[test]
    fn minimal_launchd_path_places_homebrew_and_user_tools_before_system_dirs() {
        let launchd = vec![
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
            PathBuf::from("/usr/sbin"),
            PathBuf::from("/sbin"),
        ];
        assert!(is_minimal_launchd_path(&launchd));
        assert!(is_minimal_launchd_path(&[]));

        let preferred = vec![
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/Users/dev/.local/bin"),
        ];
        let system = launchd.clone();

        let composed = compose_macos_path_entries(launchd, preferred, system);
        assert_eq!(
            composed,
            vec![
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/usr/local/bin"),
                PathBuf::from("/Users/dev/.local/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/bin"),
                PathBuf::from("/usr/sbin"),
                PathBuf::from("/sbin"),
            ]
        );
    }

    #[test]
    fn custom_terminal_path_preserves_inherited_order_and_appends_missing_dirs() {
        let inherited = vec![
            PathBuf::from("/Users/dev/custom/bin"),
            PathBuf::from("/usr/bin"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/bin"),
        ];
        assert!(!is_minimal_launchd_path(&inherited));

        let preferred = vec![
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
            PathBuf::from("/Users/dev/.cargo/bin"),
        ];
        let system = vec![
            PathBuf::from("/usr/bin"),
            PathBuf::from("/bin"),
            PathBuf::from("/usr/sbin"),
            PathBuf::from("/sbin"),
        ];

        let composed = compose_macos_path_entries(inherited, preferred, system);
        assert_eq!(
            composed,
            vec![
                PathBuf::from("/Users/dev/custom/bin"),
                PathBuf::from("/usr/bin"),
                PathBuf::from("/opt/homebrew/bin"),
                PathBuf::from("/bin"),
                PathBuf::from("/usr/local/bin"),
                PathBuf::from("/Users/dev/.cargo/bin"),
                PathBuf::from("/usr/sbin"),
                PathBuf::from("/sbin"),
            ]
        );
    }

    #[test]
    fn semver_sorting_orders_versions_descending_not_lexicographically() {
        let mut versions = [
            "v9.11.2",
            "v22.2.0",
            "v18.20.4",
            "custom",
            "v22.14.0-rc.1",
            "v22.14.0",
            "v22.14.0-rc.2",
            "v20.18.1",
        ];
        versions.sort_by(|a, b| compare_semver_desc(a, b));
        assert_eq!(
            versions,
            [
                "v22.14.0",
                "v22.14.0-rc.2",
                "v22.14.0-rc.1",
                "v22.2.0",
                "v20.18.1",
                "v18.20.4",
                "v9.11.2",
                "custom",
            ]
        );
    }

    #[test]
    fn fnm_bins_prefers_aliases_default_bin_then_descending_semver_node_versions() {
        let root = tempfile::tempdir().unwrap();
        let default_bin = root.path().join("aliases/default/bin");
        let v9 = root.path().join("node-versions/v9.11.2/installation/bin");
        let v20 = root.path().join("node-versions/v20.18.1/installation/bin");
        let v22_2 = root.path().join("node-versions/v22.2.0/installation/bin");
        let v22_14 = root.path().join("node-versions/v22.14.0/installation/bin");
        for dir in [&default_bin, &v9, &v20, &v22_2, &v22_14] {
            fs::create_dir_all(dir).unwrap();
        }

        let bins = collect_fnm_bins(root.path());
        assert_eq!(bins, vec![default_bin, v22_14, v22_2, v20, v9]);
    }

    #[test]
    fn nvm_bins_prefers_current_then_alias_default_then_descending_semver_versions() {
        let nvm = tempfile::tempdir().unwrap();
        let current_bin = nvm.path().join("current/bin");
        let v9 = nvm.path().join("versions/node/v9.11.2/bin");
        let v20_11 = nvm.path().join("versions/node/v20.11.0/bin");
        let v20_18 = nvm.path().join("versions/node/v20.18.1/bin");
        let v22_14 = nvm.path().join("versions/node/v22.14.0/bin");
        for dir in [&current_bin, &v9, &v20_11, &v20_18, &v22_14] {
            fs::create_dir_all(dir).unwrap();
        }
        let alias_dir = nvm.path().join("alias");
        fs::create_dir_all(alias_dir.join("lts")).unwrap();
        fs::write(alias_dir.join("default"), "lts/iron\n").unwrap();
        fs::write(alias_dir.join("lts/iron"), "20\n").unwrap();

        let bins = collect_nvm_bins(nvm.path());
        // Deduplication happens in compose_macos_path_entries; verify resolved default precedes newest fallback.
        let deduped = compose_macos_path_entries(Vec::new(), bins, Vec::new());
        assert_eq!(deduped, vec![current_bin, v20_18, v22_14, v20_11, v9]);
    }
}
