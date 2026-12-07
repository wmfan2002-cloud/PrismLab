//! Windows WebView2 `ProcessFailed` diagnostics and bounded auto-recovery.
//!
//! Transient renderer/browser crashes (such as Edge `STATUS_OUT_OF_MEMORY` / error 39)
//! would otherwise strand the user on a blank or sad-tab error surface. This module
//! records non-sensitive diagnostics and automatically reloads the live workbench (or
//! bootstrap page before connection) under a strict sliding-window rate limit.
//!
//! Only the narrow `#[cfg(windows)]` COM interop helpers relax `unsafe_code = "deny"`.

use std::{
    collections::VecDeque,
    fmt,
    fs::{self, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use url::Url;

#[cfg_attr(not(windows), allow(dead_code))]
pub const LOG_FILE_NAME: &str = "desktop-webview-recovery.log";
#[cfg_attr(not(windows), allow(dead_code))]
pub const MAX_LOG_BYTES: usize = 64 * 1024;
pub const MAX_RELOADS_PER_WINDOW: usize = 3;
pub const GPU_RELOAD_THRESHOLD: usize = 2;
pub const THROTTLE_WINDOW: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessFailedKind {
    BrowserProcessExited,
    RenderProcessExited,
    RenderProcessUnresponsive,
    FrameRenderProcessExited,
    UtilityProcessExited,
    SandboxHelperProcessExited,
    GpuProcessExited,
    PpapiPluginProcessExited,
    PpapiBrokerProcessExited,
    UnknownProcessExited,
    Other(i32),
}

impl ProcessFailedKind {
    /// Main renderer/browser exits and unresponsive renderers strand the top-level
    /// document and require a bounded reload. Single non-OOM GPU exits and
    /// utility/subframe exits are normally restarted by WebView2 on its own.
    pub fn should_auto_reload(self) -> bool {
        matches!(
            self,
            Self::RenderProcessExited
                | Self::BrowserProcessExited
                | Self::RenderProcessUnresponsive
        )
    }
}

impl fmt::Display for ProcessFailedKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::BrowserProcessExited => f.write_str("BrowserProcessExited"),
            Self::RenderProcessExited => f.write_str("RenderProcessExited"),
            Self::RenderProcessUnresponsive => f.write_str("RenderProcessUnresponsive"),
            Self::FrameRenderProcessExited => f.write_str("FrameRenderProcessExited"),
            Self::UtilityProcessExited => f.write_str("UtilityProcessExited"),
            Self::SandboxHelperProcessExited => f.write_str("SandboxHelperProcessExited"),
            Self::GpuProcessExited => f.write_str("GpuProcessExited"),
            Self::PpapiPluginProcessExited => f.write_str("PpapiPluginProcessExited"),
            Self::PpapiBrokerProcessExited => f.write_str("PpapiBrokerProcessExited"),
            Self::UnknownProcessExited => f.write_str("UnknownProcessExited"),
            Self::Other(code) => write!(f, "Other({code})"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessFailedReason {
    Unexpected,
    Unresponsive,
    Terminated,
    Crashed,
    LaunchFailed,
    OutOfMemory,
    ProfileDeleted,
    Other(i32),
}

impl fmt::Display for ProcessFailedReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Unexpected => f.write_str("Unexpected"),
            Self::Unresponsive => f.write_str("Unresponsive"),
            Self::Terminated => f.write_str("Terminated"),
            Self::Crashed => f.write_str("Crashed"),
            Self::LaunchFailed => f.write_str("LaunchFailed"),
            Self::OutOfMemory => f.write_str("OutOfMemory"),
            Self::ProfileDeleted => f.write_str("ProfileDeleted"),
            Self::Other(code) => write!(f, "Other({code})"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThrottleOutcome {
    pub allowed: bool,
    pub recent_reloads: usize,
    pub max_reloads: usize,
}

/// Sliding-window rate limiter preventing infinite reload loops on persistent crashes.
#[derive(Debug)]
pub struct RecoveryThrottle {
    max_reloads: usize,
    window: Duration,
    reloads: VecDeque<Instant>,
    gpu_exits: VecDeque<Instant>,
}

impl Default for RecoveryThrottle {
    fn default() -> Self {
        Self::new(MAX_RELOADS_PER_WINDOW, THROTTLE_WINDOW)
    }
}

impl RecoveryThrottle {
    pub fn new(max_reloads: usize, window: Duration) -> Self {
        Self {
            max_reloads,
            window,
            reloads: VecDeque::with_capacity(max_reloads),
            gpu_exits: VecDeque::with_capacity(GPU_RELOAD_THRESHOLD),
        }
    }

    fn prune_window(entries: &mut VecDeque<Instant>, window: Duration, now: Instant) {
        while let Some(&oldest) = entries.front() {
            if now.saturating_duration_since(oldest) >= window {
                entries.pop_front();
            } else {
                break;
            }
        }
    }

    pub fn record_gpu_exit_at(&mut self, now: Instant) -> usize {
        Self::prune_window(&mut self.gpu_exits, self.window, now);
        self.gpu_exits.push_back(now);
        while self.gpu_exits.len() > GPU_RELOAD_THRESHOLD {
            self.gpu_exits.pop_front();
        }
        self.gpu_exits.len()
    }

    pub fn record_at(&mut self, now: Instant) -> ThrottleOutcome {
        Self::prune_window(&mut self.reloads, self.window, now);
        if self.reloads.len() >= self.max_reloads {
            return ThrottleOutcome {
                allowed: false,
                recent_reloads: self.reloads.len(),
                max_reloads: self.max_reloads,
            };
        }
        self.reloads.push_back(now);
        ThrottleOutcome {
            allowed: true,
            recent_reloads: self.reloads.len(),
            max_reloads: self.max_reloads,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryDecision {
    SkipExiting,
    LogOnly,
    Reload {
        recent_reloads: usize,
        max_reloads: usize,
    },
    Throttled {
        recent_reloads: usize,
        max_reloads: usize,
    },
}

pub fn decide_recovery(
    kind: ProcessFailedKind,
    reason: Option<ProcessFailedReason>,
    exiting: bool,
    throttle: &mut RecoveryThrottle,
    now: Instant,
) -> RecoveryDecision {
    if exiting {
        return RecoveryDecision::SkipExiting;
    }
    let should_reload = if kind.should_auto_reload() {
        true
    } else if kind == ProcessFailedKind::GpuProcessExited {
        let recent_gpu_exits = throttle.record_gpu_exit_at(now);
        reason == Some(ProcessFailedReason::OutOfMemory) || recent_gpu_exits >= GPU_RELOAD_THRESHOLD
    } else {
        false
    };
    if !should_reload {
        return RecoveryDecision::LogOnly;
    }
    let outcome = throttle.record_at(now);
    if outcome.allowed {
        RecoveryDecision::Reload {
            recent_reloads: outcome.recent_reloads,
            max_reloads: outcome.max_reloads,
        }
    } else {
        RecoveryDecision::Throttled {
            recent_reloads: outcome.recent_reloads,
            max_reloads: outcome.max_reloads,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecoveryTarget {
    Workbench(Url),
    Bootstrap(Url),
}

impl RecoveryTarget {
    pub fn action_label(&self) -> &'static str {
        match self {
            Self::Workbench(_) => "reloading_workbench",
            Self::Bootstrap(_) => "reloading_bootstrap",
        }
    }

    pub fn into_url(self) -> Url {
        match self {
            Self::Workbench(url) | Self::Bootstrap(url) => url,
        }
    }
}

/// Always reload the local Tauri app URL without ever embedding `#token=` in a URL.
/// After reload, React invokes `desktop_bootstrap_state` and reconnects automatically.
pub fn select_recovery_target(has_active_connection: bool) -> RecoveryTarget {
    let url = crate::local_app_url();
    if has_active_connection {
        RecoveryTarget::Workbench(url)
    } else {
        RecoveryTarget::Bootstrap(url)
    }
}

pub fn format_utc_timestamp(now: SystemTime) -> String {
    let secs = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    // Howard Hinnant's civil-from-days algorithm (UTC, Gregorian proleptic).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

pub fn format_diagnostic_line(
    now: SystemTime,
    kind: ProcessFailedKind,
    reason: Option<ProcessFailedReason>,
    exit_code: Option<i32>,
    action: &str,
    reloads: Option<(usize, usize)>,
) -> String {
    let mut line = format!(
        "{} webview2_process_failed kind={kind}",
        format_utc_timestamp(now)
    );
    if let Some(reason) = reason {
        line.push_str(&format!(" reason={reason}"));
    }
    if let Some(code) = exit_code {
        line.push_str(&format!(" exit_code={code}"));
    }
    line.push_str(&format!(" action={action}"));
    if let Some((recent, max)) = reloads {
        line.push_str(&format!(" reloads={recent}/{max}"));
    }
    line
}

#[cfg_attr(not(windows), allow(dead_code))]
pub fn format_event_error_line(now: SystemTime, event: &str, stage: &str, detail: &str) -> String {
    let clean: String = detail
        .split("http://")
        .next()
        .unwrap_or(detail)
        .split("https://")
        .next()
        .unwrap_or(detail)
        .split("token=")
        .next()
        .unwrap_or(detail)
        .chars()
        .map(|ch| if matches!(ch, '\r' | '\n') { ' ' } else { ch })
        .take(200)
        .collect();
    let trimmed = clean.trim();
    let detail_text = if trimmed.is_empty() {
        "unknown"
    } else {
        trimmed
    };
    format!(
        "{} {event} stage={stage} detail={detail_text}",
        format_utc_timestamp(now)
    )
}

fn is_symlink_or_reparse(metadata: &fs::Metadata) -> bool {
    crate::connection::is_symlink_or_reparse(metadata)
}

/// Append a single non-sensitive diagnostic line to `path`, keeping the file at or
/// below `max_bytes` by trimming oldest complete lines when needed.
pub fn append_bounded_log(path: &Path, line: &str, max_bytes: usize) -> io::Result<()> {
    if max_bytes == 0 {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }

    let sanitized: String = line
        .chars()
        .map(|ch| if matches!(ch, '\r' | '\n') { ' ' } else { ch })
        .collect();
    let mut entry = sanitized.into_bytes();
    entry.push(b'\n');

    let existing_len = match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if !metadata.is_file() || is_symlink_or_reparse(&metadata) {
                return Err(io::Error::other(
                    "recovery log target is not a supported regular file",
                ));
            }
            metadata.len()
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
        Err(error) => return Err(error),
    };

    if existing_len.saturating_add(entry.len() as u64) <= max_bytes as u64 {
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        return file.write_all(&entry);
    }

    let mut combined = Vec::new();
    if existing_len > 0
        && let Ok(mut file) = fs::File::open(path)
    {
        let start = existing_len.saturating_sub(max_bytes as u64);
        if file.seek(SeekFrom::Start(start)).is_ok() {
            let _ = file.take(max_bytes as u64).read_to_end(&mut combined);
        }
    }
    combined.extend_from_slice(&entry);

    let trimmed = if combined.len() <= max_bytes {
        combined
    } else {
        let min_drop = combined.len() - max_bytes;
        let search_from = min_drop.saturating_sub(1);
        match combined[search_from..].iter().position(|&b| b == b'\n') {
            Some(offset) if search_from + offset + 1 < combined.len() => {
                combined[search_from + offset + 1..].to_vec()
            }
            _ => truncate_single_line(&entry, max_bytes),
        }
    };

    write_bytes_atomic(path, &trimmed)
}

fn truncate_single_line(entry: &[u8], max_bytes: usize) -> Vec<u8> {
    if entry.len() <= max_bytes {
        return entry.to_vec();
    }
    let text = String::from_utf8_lossy(entry);
    let body = text.trim_end_matches('\n');
    let budget = max_bytes.saturating_sub(1);
    let mut end = budget.min(body.len());
    while end > 0 && !body.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = body.as_bytes()[..end].to_vec();
    if max_bytes >= 1 {
        out.push(b'\n');
    }
    out
}

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    crate::close_behavior::write_bytes_atomic_safe(path, bytes)
}

#[cfg(windows)]
mod platform {
    use std::{
        path::PathBuf,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        time::{Instant, SystemTime},
    };

    use tauri::WebviewWindow;
    use webview2_com::{
        Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_PROCESS_FAILED_KIND,
            COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_PPAPI_BROKER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_PPAPI_PLUGIN_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE,
            COREWEBVIEW2_PROCESS_FAILED_KIND_SANDBOX_HELPER_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_UNKNOWN_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_KIND_UTILITY_PROCESS_EXITED,
            COREWEBVIEW2_PROCESS_FAILED_REASON, COREWEBVIEW2_PROCESS_FAILED_REASON_CRASHED,
            COREWEBVIEW2_PROCESS_FAILED_REASON_LAUNCH_FAILED,
            COREWEBVIEW2_PROCESS_FAILED_REASON_OUT_OF_MEMORY,
            COREWEBVIEW2_PROCESS_FAILED_REASON_PROFILE_DELETED,
            COREWEBVIEW2_PROCESS_FAILED_REASON_TERMINATED,
            COREWEBVIEW2_PROCESS_FAILED_REASON_UNEXPECTED,
            COREWEBVIEW2_PROCESS_FAILED_REASON_UNRESPONSIVE, ICoreWebView2,
            ICoreWebView2Controller, ICoreWebView2ProcessFailedEventArgs,
            ICoreWebView2ProcessFailedEventArgs2, ICoreWebView2ProcessFailedEventHandler,
        },
        ProcessFailedEventHandler,
    };
    use windows::core::Interface;

    use super::{
        MAX_LOG_BYTES, ProcessFailedKind, ProcessFailedReason, RecoveryDecision, RecoveryThrottle,
        append_bounded_log, decide_recovery, format_diagnostic_line, format_event_error_line,
        select_recovery_target,
    };

    fn map_kind(raw: COREWEBVIEW2_PROCESS_FAILED_KIND) -> ProcessFailedKind {
        match raw {
            COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => {
                ProcessFailedKind::BrowserProcessExited
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => {
                ProcessFailedKind::RenderProcessExited
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => {
                ProcessFailedKind::RenderProcessUnresponsive
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_FRAME_RENDER_PROCESS_EXITED => {
                ProcessFailedKind::FrameRenderProcessExited
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_UTILITY_PROCESS_EXITED => {
                ProcessFailedKind::UtilityProcessExited
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_SANDBOX_HELPER_PROCESS_EXITED => {
                ProcessFailedKind::SandboxHelperProcessExited
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED => {
                ProcessFailedKind::GpuProcessExited
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_PPAPI_PLUGIN_PROCESS_EXITED => {
                ProcessFailedKind::PpapiPluginProcessExited
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_PPAPI_BROKER_PROCESS_EXITED => {
                ProcessFailedKind::PpapiBrokerProcessExited
            }
            COREWEBVIEW2_PROCESS_FAILED_KIND_UNKNOWN_PROCESS_EXITED => {
                ProcessFailedKind::UnknownProcessExited
            }
            other => ProcessFailedKind::Other(other.0),
        }
    }

    fn map_reason(raw: COREWEBVIEW2_PROCESS_FAILED_REASON) -> ProcessFailedReason {
        match raw {
            COREWEBVIEW2_PROCESS_FAILED_REASON_UNEXPECTED => ProcessFailedReason::Unexpected,
            COREWEBVIEW2_PROCESS_FAILED_REASON_UNRESPONSIVE => ProcessFailedReason::Unresponsive,
            COREWEBVIEW2_PROCESS_FAILED_REASON_TERMINATED => ProcessFailedReason::Terminated,
            COREWEBVIEW2_PROCESS_FAILED_REASON_CRASHED => ProcessFailedReason::Crashed,
            COREWEBVIEW2_PROCESS_FAILED_REASON_LAUNCH_FAILED => ProcessFailedReason::LaunchFailed,
            COREWEBVIEW2_PROCESS_FAILED_REASON_OUT_OF_MEMORY => ProcessFailedReason::OutOfMemory,
            COREWEBVIEW2_PROCESS_FAILED_REASON_PROFILE_DELETED => {
                ProcessFailedReason::ProfileDeleted
            }
            other => ProcessFailedReason::Other(other.0),
        }
    }

    #[allow(unsafe_code)]
    fn core_webview2(controller: &ICoreWebView2Controller) -> windows::core::Result<ICoreWebView2> {
        // SAFETY: `controller` is a valid live COM interface supplied by Tauri on the UI thread.
        unsafe { controller.CoreWebView2() }
    }

    #[allow(unsafe_code)]
    fn add_process_failed(
        webview: &ICoreWebView2,
        handler: &ICoreWebView2ProcessFailedEventHandler,
    ) -> windows::core::Result<i64> {
        let mut token = 0i64;
        // SAFETY: `webview` and `handler` are valid COM interfaces on WebView2's UI thread;
        // `token` is writable stack storage used only during this registration call.
        unsafe {
            webview.add_ProcessFailed(handler, &mut token)?;
        }
        Ok(token)
    }

    #[allow(unsafe_code)]
    fn reload_controller(controller: &ICoreWebView2Controller) -> windows::core::Result<()> {
        let webview = core_webview2(controller)?;
        // SAFETY: `webview` is a valid COM interface on the UI thread.
        unsafe { webview.Reload() }
    }

    #[allow(unsafe_code)]
    fn read_event_info(
        args: Option<&ICoreWebView2ProcessFailedEventArgs>,
    ) -> (ProcessFailedKind, Option<ProcessFailedReason>, Option<i32>) {
        let Some(args) = args else {
            return (ProcessFailedKind::UnknownProcessExited, None, None);
        };
        let mut raw_kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
        // SAFETY: `args` is a live COM event argument supplied by WebView2 during `Invoke`;
        // out-pointers reference local stack variables for the duration of each call.
        let kind = match unsafe { args.ProcessFailedKind(&mut raw_kind) } {
            Ok(()) => map_kind(raw_kind),
            Err(_) => ProcessFailedKind::UnknownProcessExited,
        };
        let (reason, exit_code) =
            if let Ok(args2) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                let mut raw_reason = COREWEBVIEW2_PROCESS_FAILED_REASON::default();
                let reason = unsafe { args2.Reason(&mut raw_reason) }
                    .ok()
                    .map(|()| map_reason(raw_reason));
                let mut raw_code = 0i32;
                let exit_code = unsafe { args2.ExitCode(&mut raw_code) }
                    .ok()
                    .map(|()| raw_code);
                (reason, exit_code)
            } else {
                (None, None)
            };
        (kind, reason, exit_code)
    }

    fn emit_diagnostic(log_lock: &Mutex<()>, log_path: &std::path::Path, line: &str) {
        eprintln!("PrismLab Desktop: {line}");
        if let Ok(_guard) = log_lock.lock() {
            let _ = append_bounded_log(log_path, line, MAX_LOG_BYTES);
        }
    }

    /// Attach a Windows WebView2 `ProcessFailed` handler to the main `WebviewWindow`.
    pub fn install(
        window: &WebviewWindow,
        active_connection: Arc<Mutex<Option<crate::connection::Connection>>>,
        exiting: Arc<AtomicBool>,
        log_path: PathBuf,
    ) -> Result<(), String> {
        let recovery_window = window.clone();
        let log_lock = Arc::new(Mutex::new(()));
        let install_log_lock = log_lock.clone();
        let install_log_path = log_path.clone();
        window
            .with_webview(move |platform_webview| {
                let controller = platform_webview.controller();
                let webview = match core_webview2(&controller) {
                    Ok(webview) => webview,
                    Err(error) => {
                        let line = format_event_error_line(
                            SystemTime::now(),
                            "webview2_recovery_install_failed",
                            "core_webview2",
                            &error.to_string(),
                        );
                        emit_diagnostic(&log_lock, &log_path, &line);
                        return;
                    }
                };
                let throttle = Arc::new(Mutex::new(RecoveryThrottle::default()));
                let handler_log_lock = log_lock.clone();
                let handler_log_path = log_path.clone();
                let handler = ProcessFailedEventHandler::create(Box::new(move |_sender, args| {
                    let (kind, reason, exit_code) = read_event_info(args.as_ref());
                    let decision = match throttle.lock() {
                        Ok(mut guard) => decide_recovery(
                            kind,
                            reason,
                            exiting.load(Ordering::SeqCst),
                            &mut guard,
                            Instant::now(),
                        ),
                        Err(_) => RecoveryDecision::LogOnly,
                    };

                    match decision {
                        RecoveryDecision::SkipExiting => {}
                        RecoveryDecision::LogOnly => {
                            let line = format_diagnostic_line(
                                SystemTime::now(),
                                kind,
                                reason,
                                exit_code,
                                "logged_only",
                                None,
                            );
                            emit_diagnostic(&handler_log_lock, &handler_log_path, &line);
                        }
                        RecoveryDecision::Throttled {
                            recent_reloads,
                            max_reloads,
                        } => {
                            let line = format_diagnostic_line(
                                SystemTime::now(),
                                kind,
                                reason,
                                exit_code,
                                "throttled",
                                Some((recent_reloads, max_reloads)),
                            );
                            emit_diagnostic(&handler_log_lock, &handler_log_path, &line);
                        }
                        RecoveryDecision::Reload {
                            recent_reloads,
                            max_reloads,
                        } => {
                            let has_connection =
                                active_connection.lock().is_ok_and(|value| value.is_some());
                            let preview_target = select_recovery_target(has_connection);
                            let line = format_diagnostic_line(
                                SystemTime::now(),
                                kind,
                                reason,
                                exit_code,
                                preview_target.action_label(),
                                Some((recent_reloads, max_reloads)),
                            );
                            emit_diagnostic(&handler_log_lock, &handler_log_path, &line);

                            // Post navigation to the UI message loop so the COM ProcessFailed
                            // callback unwinds cleanly before triggering WebView2 navigation.
                            let nav_window = recovery_window.clone();
                            let nav_connection = active_connection.clone();
                            let nav_exiting = exiting.clone();
                            let nav_log_lock = handler_log_lock.clone();
                            let nav_log_path = handler_log_path.clone();
                            if let Err(dispatch_error) =
                                recovery_window.run_on_main_thread(move || {
                                    if nav_exiting.load(Ordering::SeqCst) {
                                        return;
                                    }
                                    let latest_connected =
                                        nav_connection.lock().is_ok_and(|value| value.is_some());
                                    let target = select_recovery_target(latest_connected);
                                    if let Err(nav_error) = nav_window.navigate(target.into_url()) {
                                        let nav_detail = format_event_error_line(
                                            SystemTime::now(),
                                            "webview2_recovery_error",
                                            "navigate",
                                            &nav_error.to_string(),
                                        );
                                        emit_diagnostic(&nav_log_lock, &nav_log_path, &nav_detail);
                                        let fallback_window = nav_window.clone();
                                        let reload_log_lock = nav_log_lock.clone();
                                        let reload_log_path = nav_log_path.clone();
                                        if let Err(schedule_error) =
                                            nav_window.with_webview(move |wv| {
                                                let action =
                                                    match reload_controller(&wv.controller()) {
                                                        Ok(()) => "navigate_failed_reload_ok",
                                                        Err(reload_error) => {
                                                            let reload_detail =
                                                                format_event_error_line(
                                                                    SystemTime::now(),
                                                                    "webview2_recovery_error",
                                                                    "reload",
                                                                    &reload_error.to_string(),
                                                                );
                                                            emit_diagnostic(
                                                                &reload_log_lock,
                                                                &reload_log_path,
                                                                &reload_detail,
                                                            );
                                                            "navigate_failed_reload_failed"
                                                        }
                                                    };
                                                let reload_line = format_diagnostic_line(
                                                    SystemTime::now(),
                                                    kind,
                                                    reason,
                                                    exit_code,
                                                    action,
                                                    Some((recent_reloads, max_reloads)),
                                                );
                                                emit_diagnostic(
                                                    &reload_log_lock,
                                                    &reload_log_path,
                                                    &reload_line,
                                                );
                                                drop(fallback_window);
                                            })
                                        {
                                            let schedule_detail = format_event_error_line(
                                                SystemTime::now(),
                                                "webview2_recovery_error",
                                                "with_webview_reload",
                                                &schedule_error.to_string(),
                                            );
                                            emit_diagnostic(
                                                &nav_log_lock,
                                                &nav_log_path,
                                                &schedule_detail,
                                            );
                                            let fallback_line = format_diagnostic_line(
                                                SystemTime::now(),
                                                kind,
                                                reason,
                                                exit_code,
                                                "navigate_failed",
                                                Some((recent_reloads, max_reloads)),
                                            );
                                            emit_diagnostic(
                                                &nav_log_lock,
                                                &nav_log_path,
                                                &fallback_line,
                                            );
                                        }
                                    }
                                })
                            {
                                let dispatch_detail = format_event_error_line(
                                    SystemTime::now(),
                                    "webview2_recovery_error",
                                    "run_on_main_thread",
                                    &dispatch_error.to_string(),
                                );
                                emit_diagnostic(
                                    &handler_log_lock,
                                    &handler_log_path,
                                    &dispatch_detail,
                                );
                                let dispatch_line = format_diagnostic_line(
                                    SystemTime::now(),
                                    kind,
                                    reason,
                                    exit_code,
                                    "recovery_dispatch_failed",
                                    Some((recent_reloads, max_reloads)),
                                );
                                emit_diagnostic(
                                    &handler_log_lock,
                                    &handler_log_path,
                                    &dispatch_line,
                                );
                            }
                        }
                    }
                    Ok(())
                }));
                if let Err(error) = add_process_failed(&webview, &handler) {
                    let line = format_event_error_line(
                        SystemTime::now(),
                        "webview2_recovery_install_failed",
                        "add_process_failed",
                        &error.to_string(),
                    );
                    emit_diagnostic(&log_lock, &log_path, &line);
                }
            })
            .map_err(|error| {
                let line = format_event_error_line(
                    SystemTime::now(),
                    "webview2_recovery_install_failed",
                    "with_webview",
                    &error.to_string(),
                );
                emit_diagnostic(&install_log_lock, &install_log_path, &line);
                format!("could not schedule WebView2 crash recovery: {error}")
            })
    }
}

#[cfg(windows)]
pub use platform::install;
