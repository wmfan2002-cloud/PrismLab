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

/// Finder-launched apps inherit a short launchd PATH, unlike interactive shells.
/// Preserve it and append the standard macOS package-manager directories so
/// native agents and their `/usr/bin/env` shebangs resolve the same installations.
#[cfg(target_os = "macos")]
fn macos_process_path() -> std::ffi::OsString {
    use std::{collections::BTreeSet, env, path::PathBuf};

    let mut paths = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|path| path.is_absolute())
        .collect::<Vec<_>>();
    let mut seen = paths.iter().cloned().collect::<BTreeSet<_>>();
    let mut append = |path: PathBuf| {
        if path.is_absolute() && path.is_dir() && seen.insert(path.clone()) {
            paths.push(path);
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
        "/usr/bin",
        "/bin",
        "/usr/sbin",
        "/sbin",
    ] {
        append(PathBuf::from(path));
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
            append(home.join(relative));
        }
        let nvm = env::var_os("NVM_DIR")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| home.join(".nvm"));
        append(nvm.join("current/bin"));
        if let Ok(versions) = std::fs::read_dir(nvm.join("versions/node")) {
            for version in versions.flatten().take(64) {
                append(version.path().join("bin"));
            }
        }
        for root in [
            env::var_os("FNM_DIR").map(PathBuf::from),
            Some(home.join(".local/share/fnm")),
            Some(home.join("Library/Application Support/fnm")),
        ]
        .into_iter()
        .flatten()
        .filter(|path| path.is_absolute())
        {
            for child in [root.join("node-versions"), root.join("aliases/default")] {
                if let Ok(versions) = std::fs::read_dir(child) {
                    for version in versions.flatten().take(64) {
                        append(version.path().join("installation/bin"));
                    }
                }
            }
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
            append(
                if matches!(name, "BUN_INSTALL" | "VOLTA_HOME" | "CARGO_HOME") {
                    root.join("bin")
                } else {
                    root
                },
            );
        }
    }
    if let Some(prefix) = env::var_os("NPM_CONFIG_PREFIX").map(PathBuf::from) {
        append(prefix.join("bin"));
    }
    if let Some(global) = env::var_os("YARN_GLOBAL_FOLDER").map(PathBuf::from) {
        append(global.join("global/node_modules/.bin"));
        append(global.join("bin"));
    }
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
