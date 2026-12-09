//! Typed local-origin Tauri IPC commands and event payloads bridging the
//! bundled React workbench on `http://tauri.localhost` / `tauri://localhost`
//! with the native PrismLab desktop shell.

#[cfg(windows)]
use std::thread;
use std::{
    fmt,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
        mpsc,
    },
};

use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager, WebviewWindow};

use crate::{
    Result,
    appearance::{AppearanceController, Preference, Resolved, SavedAppearance},
    badge::BadgeTracker,
    close_behavior::{CloseBehavior, CloseBehaviorStore},
    closing::{CloseAction, CloseDecision},
    drag_drop::{DragDropHandler, DropContext},
    initial_window::InitialWindow,
    keep_awake::{KeepAwakeController, KeepAwakeMode},
    lifecycle::{ConnectionMode, Control},
    notifications::{DeliveryMemory, Notice},
    tray::{TrayController, TrayStatus},
    window_close::WindowClose,
};

#[cfg(target_os = "windows")]
const PLATFORM: &str = "windows";
#[cfg(target_os = "macos")]
const PLATFORM: &str = "macos";
#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
const PLATFORM: &str = "linux";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DesktopConnectionMode {
    Owned,
    Existing,
    ExistingUnverified,
}

impl From<ConnectionMode> for DesktopConnectionMode {
    fn from(mode: ConnectionMode) -> Self {
        match mode {
            ConnectionMode::Owned => Self::Owned,
            ConnectionMode::Existing => Self::Existing,
            ConnectionMode::ExistingUnverified => Self::ExistingUnverified,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallationMatchedKind {
    Different,
    Unverified,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum DesktopConnectionState {
    #[serde(rename_all = "camelCase")]
    Connecting { title: String, message: String },
    #[serde(rename_all = "camelCase")]
    Recovering {
        #[serde(skip_serializing_if = "Option::is_none")]
        previous_service_id: Option<String>,
        title: String,
        message: String,
    },
    #[serde(rename_all = "camelCase")]
    Connected {
        api_origin: String,
        token: String,
        service_id: String,
        mode: DesktopConnectionMode,
    },
    #[serde(rename_all = "camelCase")]
    InstallationCheck {
        prompt_id: String,
        title: String,
        message: String,
        matched: InstallationMatchedKind,
        #[serde(skip_serializing_if = "Option::is_none")]
        version: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Ended {
        #[serde(skip_serializing_if = "Option::is_none")]
        service_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        code: Option<String>,
        title: String,
        message: String,
    },
    #[serde(rename_all = "camelCase")]
    Error { title: String, message: String },
}

impl fmt::Debug for DesktopConnectionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connecting { title, message } => f
                .debug_struct("Connecting")
                .field("title", title)
                .field("message", message)
                .finish(),
            Self::Recovering {
                previous_service_id,
                title,
                message,
            } => f
                .debug_struct("Recovering")
                .field("previous_service_id", previous_service_id)
                .field("title", title)
                .field("message", message)
                .finish(),
            Self::Connected {
                api_origin,
                service_id,
                mode,
                ..
            } => f
                .debug_struct("Connected")
                .field("api_origin", api_origin)
                .field("token", &"<redacted>")
                .field("service_id", service_id)
                .field("mode", mode)
                .finish(),
            Self::InstallationCheck {
                prompt_id,
                title,
                matched,
                version,
                ..
            } => f
                .debug_struct("InstallationCheck")
                .field("prompt_id", prompt_id)
                .field("title", title)
                .field("matched", matched)
                .field("version", version)
                .finish_non_exhaustive(),
            Self::Ended {
                service_id,
                code,
                title,
                message,
            } => f
                .debug_struct("Ended")
                .field("service_id", service_id)
                .field("code", code)
                .field("title", title)
                .field("message", message)
                .finish(),
            Self::Error { title, message } => f
                .debug_struct("Error")
                .field("title", title)
                .field("message", message)
                .finish(),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopCapabilities {
    pub titlebar: bool,
    pub tray: bool,
    pub pin: bool,
    pub keep_awake: bool,
    pub zoom: bool,
    pub drop: bool,
    pub notices: bool,
    pub close: bool,
    pub snap_layouts: bool,
    pub pickers: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloseBehaviorState {
    pub behavior: CloseBehavior,
    pub revision: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceState {
    pub preference: Preference,
    pub resolved: Resolved,
    pub zoom: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapState {
    pub capabilities: DesktopCapabilities,
    pub platform: &'static str,
    pub version: &'static str,
    pub smoke: bool,
    pub connection: DesktopConnectionState,
    pub close_behavior: CloseBehaviorState,
    pub appearance: AppearanceState,
    pub maximized: bool,
    pub always_on_top: bool,
    pub keep_awake: &'static str,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowPrefsResponse {
    pub always_on_top: bool,
    pub keep_awake: &'static str,
    pub close_behavior: CloseBehavior,
    pub revision: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrefsChangedPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub always_on_top: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub close_behavior: Option<CloseBehavior>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationResult {
    pub accepted: bool,
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickPathResponse {
    pub path: Option<String>,
}

pub struct DesktopShellState {
    smoke: bool,
    controls: mpsc::Sender<Control>,
    pending_choice: Arc<Mutex<Option<String>>>,
    connection_state: Mutex<DesktopConnectionState>,
    appearance: Mutex<AppearanceController>,
    always_on_top: AtomicBool,
    keep_awake_mode: Mutex<KeepAwakeMode>,
    active_agents: AtomicU32,
    badge: Mutex<BadgeTracker>,
    notices: Mutex<DeliveryMemory>,
    tray: Arc<TrayController>,
    keep_awake: Arc<KeepAwakeController>,
    close_behavior: Arc<CloseBehaviorStore>,
    closing: Arc<WindowClose>,
    initial_window: Arc<InitialWindow>,
    exiting: Arc<AtomicBool>,
    document_generation: Arc<AtomicU64>,
    drop_handler: Option<Arc<DragDropHandler>>,
    #[cfg(windows)]
    snap_layouts: Option<crate::snap_layouts::SnapLayouts>,
    smoke_loaded_sent: AtomicBool,
    #[cfg(any(windows, target_os = "macos"))]
    picker_open: AtomicBool,
}

impl fmt::Debug for DesktopShellState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DesktopShellState")
            .field("smoke", &self.smoke)
            .field("always_on_top", &self.always_on_top.load(Ordering::SeqCst))
            .field("active_agents", &self.active_agents.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub struct ShellInit {
    pub smoke: bool,
    pub controls: mpsc::Sender<Control>,
    pub pending_choice: Arc<Mutex<Option<String>>>,
    pub appearance_path: PathBuf,
    pub saved_appearance: SavedAppearance,
    pub tray: Arc<TrayController>,
    pub keep_awake: Arc<KeepAwakeController>,
    pub close_behavior: Arc<CloseBehaviorStore>,
    pub closing: Arc<WindowClose>,
    pub initial_window: Arc<InitialWindow>,
    pub exiting: Arc<AtomicBool>,
    pub document_generation: Arc<AtomicU64>,
    pub drop_handler: Option<Arc<DragDropHandler>>,
    #[cfg(windows)]
    pub snap_layouts: Option<crate::snap_layouts::SnapLayouts>,
}

impl DesktopShellState {
    pub fn new(init: ShellInit) -> Self {
        Self {
            smoke: init.smoke,
            controls: init.controls,
            pending_choice: init.pending_choice,
            connection_state: Mutex::new(DesktopConnectionState::Connecting {
                title: "正在打开工作台".to_owned(),
                message: "正在核对本地服务与工作区。".to_owned(),
            }),
            appearance: Mutex::new(AppearanceController::new(
                init.appearance_path,
                init.saved_appearance,
            )),
            always_on_top: AtomicBool::new(false),
            keep_awake_mode: Mutex::new(KeepAwakeMode::Off),
            active_agents: AtomicU32::new(0),
            badge: Mutex::new(BadgeTracker::default()),
            notices: Mutex::new(DeliveryMemory::default()),
            tray: init.tray,
            keep_awake: init.keep_awake,
            close_behavior: init.close_behavior,
            closing: init.closing,
            initial_window: init.initial_window,
            exiting: init.exiting,
            document_generation: init.document_generation,
            drop_handler: init.drop_handler,
            #[cfg(windows)]
            snap_layouts: init.snap_layouts,
            smoke_loaded_sent: AtomicBool::new(false),
            #[cfg(any(windows, target_os = "macos"))]
            picker_open: AtomicBool::new(false),
        }
    }

    pub fn set_connection_state(&self, next: DesktopConnectionState) {
        if let Ok(mut guard) = self.connection_state.lock() {
            *guard = next;
        }
    }

    pub fn connection_state(&self) -> DesktopConnectionState {
        self.connection_state
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_else(|_| DesktopConnectionState::Connecting {
                title: "正在打开工作台".to_owned(),
                message: "正在核对本地服务与工作区。".to_owned(),
            })
    }

    pub fn set_always_on_top_state(&self, enabled: bool) {
        self.always_on_top.store(enabled, Ordering::SeqCst);
    }

    fn keep_awake_mode_value(&self) -> KeepAwakeMode {
        self.keep_awake_mode
            .lock()
            .map(|guard| *guard)
            .unwrap_or(KeepAwakeMode::Off)
    }

    fn apply_keep_awake(&self, mode: KeepAwakeMode, active_agents: u32) {
        self.keep_awake.update(mode, active_agents);
    }
}

pub(crate) fn verify_local_main_window(window: &WebviewWindow) -> Result<()> {
    if window.label() != "main" {
        return Err("桌面命令仅限主窗口调用。".into());
    }
    let url = window
        .url()
        .map_err(|_| "无法核对当前桌面页面。".to_owned())?;
    if !crate::is_local_tauri_url(&url) {
        return Err("此桌面命令仅允许来自本地桌面页面。".into());
    }
    Ok(())
}

pub(crate) fn emit_to_local_main<S: Serialize + Clone>(
    window: &WebviewWindow,
    event: &str,
    payload: &S,
) {
    if window.label() != "main" {
        return;
    }
    if !window
        .url()
        .is_ok_and(|url| crate::is_local_tauri_url(&url))
    {
        return;
    }
    let _ = window.emit(event, payload.clone());
}

pub(crate) fn choice_allowed(url: &url::Url, prompt_id: &str, pending: Option<&str>) -> bool {
    crate::is_local_tauri_url(url)
        && prompt_id.len() == 32
        && prompt_id.bytes().all(|byte| byte.is_ascii_hexdigit())
        && pending == Some(prompt_id)
}

fn keep_awake_str(mode: KeepAwakeMode) -> &'static str {
    match mode {
        KeepAwakeMode::Off => "off",
        KeepAwakeMode::Auto => "auto",
        KeepAwakeMode::On => "on",
    }
}

fn parse_keep_awake_strict(raw: &str) -> Result<KeepAwakeMode> {
    match raw.trim() {
        "off" => Ok(KeepAwakeMode::Off),
        "auto" => Ok(KeepAwakeMode::Auto),
        "on" => Ok(KeepAwakeMode::On),
        _ => Err("不支持的防休眠模式。".into()),
    }
}

#[tauri::command(rename_all = "camelCase")]
pub fn desktop_bootstrap_state(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<DesktopShellState>>,
) -> Result<BootstrapState> {
    verify_local_main_window(&window)?;
    let close_snap = state.close_behavior.snapshot();
    let appearance = state
        .appearance
        .lock()
        .map(|guard| guard.current().clone())
        .unwrap_or_default();
    #[cfg(windows)]
    let snap_layouts = state.snap_layouts.is_some();
    #[cfg(not(windows))]
    let snap_layouts = false;
    Ok(BootstrapState {
        capabilities: DesktopCapabilities {
            titlebar: !state.smoke && cfg!(target_os = "windows"),
            tray: state.tray.is_available(),
            pin: true,
            keep_awake: state.keep_awake.is_available(),
            zoom: true,
            drop: state.drop_handler.is_some(),
            notices: crate::notifications::AVAILABLE,
            close: true,
            snap_layouts,
            pickers: cfg!(any(windows, target_os = "macos")),
        },
        platform: PLATFORM,
        version: env!("CARGO_PKG_VERSION"),
        smoke: state.smoke,
        connection: state.connection_state(),
        close_behavior: CloseBehaviorState {
            behavior: close_snap.behavior,
            revision: close_snap.revision,
        },
        appearance: AppearanceState {
            preference: appearance.preference(),
            resolved: appearance.resolved(),
            zoom: appearance.zoom(),
        },
        maximized: window.is_maximized().unwrap_or(false),
        always_on_top: state.always_on_top.load(Ordering::SeqCst),
        keep_awake: keep_awake_str(state.keep_awake_mode_value()),
    })
}

#[tauri::command(rename_all = "camelCase")]
pub fn desktop_app_ready(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<DesktopShellState>>,
    theme: String,
    theme_preference: String,
    ui_zoom: f64,
    smoke_dom_ready: Option<bool>,
) -> Result<()> {
    verify_local_main_window(&window)?;
    if let (Some(preference), Some(resolved)) = (
        Preference::parse(&theme_preference),
        Resolved::parse(&theme),
    ) && ui_zoom.is_finite()
        && let Ok(mut appearance) = state.appearance.lock()
    {
        let _ = appearance.apply(&window, preference, resolved, ui_zoom);
    } else if ui_zoom.is_finite() {
        let _ = window
            .set_zoom(ui_zoom.clamp(crate::appearance::ZOOM_MIN, crate::appearance::ZOOM_MAX));
    }

    if !state.smoke {
        let reveal_window = window.clone();
        let initial = state.initial_window.clone();
        let exiting = state.exiting.clone();
        let _ = window.app_handle().run_on_main_thread(move || {
            crate::reveal_initial_window(&reveal_window, &initial, &exiting);
        });
    } else if smoke_dom_ready == Some(true)
        && matches!(
            state.connection_state(),
            DesktopConnectionState::Connected { .. }
        )
        && !state.smoke_loaded_sent.swap(true, Ordering::SeqCst)
    {
        let _ = state.controls.send(Control::Loaded);
    }
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub fn desktop_choose_existing_service(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<DesktopShellState>>,
    prompt_id: String,
    use_existing: bool,
) -> Result<()> {
    verify_local_main_window(&window)?;
    let url = window
        .url()
        .map_err(|_| "无法核对当前桌面页面。".to_owned())?;
    let mut pending = state
        .pending_choice
        .lock()
        .map_err(|_| "无法核对当前选择。".to_owned())?;
    if !choice_allowed(&url, &prompt_id, pending.as_deref()) {
        return Err("此选择已失效，或并非来自当前桌面页面。".into());
    }
    *pending = None;
    drop(pending);

    let connecting = DesktopConnectionState::Connecting {
        title: "正在打开工作台".to_owned(),
        message: "正在核对本地服务与工作区。".to_owned(),
    };
    state.set_connection_state(connecting.clone());
    emit_to_local_main(&window, "desktop:connection", &connecting);

    state
        .controls
        .send(Control::InstallationChoice {
            prompt_id,
            use_existing,
        })
        .map_err(|_| "启动流程已经结束，请重新打开桌面。".into())
}

#[tauri::command(rename_all = "camelCase")]
pub fn desktop_set_appearance(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<DesktopShellState>>,
    preference: String,
    resolved: String,
    ui_zoom: f64,
) -> Result<()> {
    verify_local_main_window(&window)?;
    let preference =
        Preference::parse(&preference).ok_or_else(|| "不支持的主题偏好设置。".to_owned())?;
    let resolved = Resolved::parse(&resolved).ok_or_else(|| "不支持的主题模式。".to_owned())?;
    let mut appearance = state
        .appearance
        .lock()
        .map_err(|_| "无法更新外观状态。".to_owned())?;
    appearance.apply(&window, preference, resolved, ui_zoom)
}

#[tauri::command(rename_all = "camelCase")]
pub fn desktop_set_shell_metrics(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<DesktopShellState>>,
    active_agents: u32,
    attention_count: u32,
    attention_urgent: bool,
    attention_failures: u32,
) -> Result<()> {
    verify_local_main_window(&window)?;
    state.active_agents.store(active_agents, Ordering::SeqCst);
    state.closing.set_active_agents(active_agents);
    if let Ok(mut badge) = state.badge.lock() {
        badge.update(
            &window,
            attention_count,
            attention_urgent,
            active_agents,
            attention_failures,
        );
    }
    state.tray.update_status(TrayStatus {
        active_agents,
        attention_count,
        urgent: attention_urgent,
        failures: attention_failures,
    });
    let mode = state.keep_awake_mode_value();
    state.inner().apply_keep_awake(mode, active_agents);
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub fn desktop_set_window_prefs(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<DesktopShellState>>,
    always_on_top: Option<bool>,
    keep_awake: Option<String>,
    close_behavior: Option<String>,
) -> Result<WindowPrefsResponse> {
    verify_local_main_window(&window)?;
    if let Some(pin) = always_on_top {
        window
            .set_always_on_top(pin)
            .map_err(|_| "无法更新窗口置顶状态。".to_owned())?;
        state.always_on_top.store(pin, Ordering::SeqCst);
        state.tray.sync_always_on_top(pin);
    }
    if let Some(raw_awake) = keep_awake {
        let mode = parse_keep_awake_strict(&raw_awake)?;
        if let Ok(mut guard) = state.keep_awake_mode.lock() {
            *guard = mode;
        }
        let active_agents = state.active_agents.load(Ordering::SeqCst);
        state.inner().apply_keep_awake(mode, active_agents);
    }
    if let Some(raw_behavior) = close_behavior {
        let behavior =
            CloseBehavior::parse(&raw_behavior).ok_or_else(|| "不支持的关闭行为。".to_owned())?;
        state
            .close_behavior
            .set(behavior)
            .map_err(|_| "无法保存关闭偏好。".to_owned())?;
        state.tray.sync_close_behavior(behavior);
    }
    let close_snap = state.close_behavior.snapshot();
    Ok(WindowPrefsResponse {
        always_on_top: state.always_on_top.load(Ordering::SeqCst),
        keep_awake: keep_awake_str(state.keep_awake_mode_value()),
        close_behavior: close_snap.behavior,
        revision: close_snap.revision,
    })
}

#[tauri::command(rename_all = "camelCase")]
#[allow(clippy::too_many_arguments)]
pub fn desktop_send_notification(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<DesktopShellState>>,
    id: String,
    body: String,
    project_id: String,
    conversation_id: String,
    category: String,
    task_id: Option<String>,
) -> Result<NotificationResult> {
    verify_local_main_window(&window)?;
    let notice = Notice {
        id,
        body,
        project_id,
        conversation_id,
        category,
        task_id,
    };
    let captured = state.document_generation.load(Ordering::SeqCst);
    let mut memory = state
        .notices
        .lock()
        .map_err(|_| "无法访问通知状态。".to_owned())?;
    let accepted = crate::notifications::deliver(
        &window,
        &notice,
        state.document_generation.clone(),
        captured,
        &mut memory,
    );
    Ok(NotificationResult { accepted })
}

#[tauri::command(rename_all = "camelCase")]
pub fn desktop_ack_close(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<DesktopShellState>>,
    request_id: String,
) -> Result<()> {
    verify_local_main_window(&window)?;
    let _ = state.closing.ack_close(&request_id);
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub fn desktop_respond_close(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<DesktopShellState>>,
    request_id: String,
    action: String,
    remember: bool,
) -> Result<()> {
    verify_local_main_window(&window)?;
    let action = CloseAction::parse(&action).ok_or_else(|| "不支持的关闭操作。".to_owned())?;
    let decision = CloseDecision {
        action,
        remember: remember && action != CloseAction::Cancel,
    };
    let _ = state
        .closing
        .respond_close(window.app_handle(), &request_id, decision);
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub fn desktop_set_drop_context(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<DesktopShellState>>,
    context: Option<DropContext>,
) -> Result<()> {
    verify_local_main_window(&window)?;
    if let Some(handler) = &state.drop_handler {
        handler.set_context(context);
    }
    Ok(())
}

#[tauri::command(rename_all = "camelCase")]
pub fn desktop_set_snap_maximize_rect(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<DesktopShellState>>,
    enabled: bool,
    rect: Option<SnapRect>,
    viewport_width: f64,
    viewport_height: f64,
    scale: f64,
) -> Result<()> {
    verify_local_main_window(&window)?;
    #[cfg(windows)]
    if let Some(snap) = &state.snap_layouts {
        let generation = state.document_generation.load(Ordering::SeqCst);
        snap.update_geometry(
            enabled,
            rect,
            viewport_width,
            viewport_height,
            scale,
            generation,
        );
    }
    #[cfg(not(windows))]
    {
        let _ = (state, enabled, rect, viewport_width, viewport_height, scale);
    }
    Ok(())
}

#[cfg(any(windows, target_os = "macos"))]
struct PickerGuard {
    state: Arc<DesktopShellState>,
}

#[cfg(any(windows, target_os = "macos"))]
impl PickerGuard {
    fn try_acquire(state: &Arc<DesktopShellState>) -> Option<Self> {
        if state.picker_open.swap(true, Ordering::SeqCst) {
            return None;
        }
        Some(Self {
            state: Arc::clone(state),
        })
    }
}

#[cfg(any(windows, target_os = "macos"))]
impl Drop for PickerGuard {
    fn drop(&mut self) {
        self.state.picker_open.store(false, Ordering::SeqCst);
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn sanitize_dialog_title(title: Option<String>) -> Option<String> {
    title.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.chars().take(120).collect())
        }
    })
}

#[tauri::command(rename_all = "camelCase")]
pub async fn desktop_pick_directory(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<DesktopShellState>>,
    title: Option<String>,
) -> Result<PickPathResponse> {
    verify_local_main_window(&window)?;
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (state, title);
        Err("当前平台暂不支持原生目录选择器。".into())
    }
    #[cfg(windows)]
    {
        let Some(guard) = PickerGuard::try_acquire(state.inner()) else {
            return Ok(PickPathResponse { path: None });
        };
        let clean_title = sanitize_dialog_title(title);
        let path = tauri::async_runtime::spawn_blocking(move || {
            let _guard = guard;
            thread::spawn(move || {
                let mut dialog = rfd::FileDialog::new().set_parent(&window);
                if let Some(title) = clean_title {
                    dialog = dialog.set_title(title);
                }
                dialog
                    .pick_folder()
                    .map(|p| p.to_string_lossy().into_owned())
            })
            .join()
            .ok()
            .flatten()
        })
        .await
        .map_err(|_| "目录选择操作已中断。".to_owned())?;
        Ok(PickPathResponse { path })
    }
    #[cfg(target_os = "macos")]
    {
        let Some(_guard) = PickerGuard::try_acquire(state.inner()) else {
            return Ok(PickPathResponse { path: None });
        };
        let clean_title = sanitize_dialog_title(title);
        let path = run_macos_async_dialog(
            window,
            clean_title,
            "目录选择操作已中断。",
            rfd::AsyncFileDialog::pick_folder,
        )
        .await?;
        Ok(PickPathResponse { path })
    }
}

#[tauri::command(rename_all = "camelCase")]
pub async fn desktop_pick_executable(
    window: WebviewWindow,
    state: tauri::State<'_, Arc<DesktopShellState>>,
    title: Option<String>,
) -> Result<PickPathResponse> {
    verify_local_main_window(&window)?;
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = (state, title);
        Err("当前平台暂不支持原生文件选择器。".into())
    }
    #[cfg(windows)]
    {
        let Some(guard) = PickerGuard::try_acquire(state.inner()) else {
            return Ok(PickPathResponse { path: None });
        };
        let clean_title = sanitize_dialog_title(title);
        let path = tauri::async_runtime::spawn_blocking(move || {
            let _guard = guard;
            thread::spawn(move || {
                let mut dialog = rfd::FileDialog::new().set_parent(&window);
                if let Some(title) = clean_title {
                    dialog = dialog.set_title(title);
                }
                let dialog = dialog
                    .add_filter("可执行程序", &["exe", "cmd", "bat", "com", "ps1"])
                    .add_filter("所有文件", &["*"]);
                dialog.pick_file().map(|p| p.to_string_lossy().into_owned())
            })
            .join()
            .ok()
            .flatten()
        })
        .await
        .map_err(|_| "文件选择操作已中断。".to_owned())?;
        Ok(PickPathResponse { path })
    }
    #[cfg(target_os = "macos")]
    {
        let Some(_guard) = PickerGuard::try_acquire(state.inner()) else {
            return Ok(PickPathResponse { path: None });
        };
        let clean_title = sanitize_dialog_title(title);
        let path = run_macos_async_dialog(
            window,
            clean_title,
            "文件选择操作已中断。",
            rfd::AsyncFileDialog::pick_file,
        )
        .await?;
        Ok(PickPathResponse { path })
    }
}

#[cfg(target_os = "macos")]
async fn run_macos_async_dialog<F, Fut>(
    window: WebviewWindow,
    clean_title: Option<String>,
    interrupted_message: &'static str,
    start: F,
) -> Result<Option<String>>
where
    F: FnOnce(rfd::AsyncFileDialog) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Option<rfd::FileHandle>> + Send + 'static,
{
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let runner = window.clone();
    runner
        .run_on_main_thread(move || {
            let mut dialog = rfd::AsyncFileDialog::new().set_parent(&window);
            if let Some(title) = clean_title {
                dialog = dialog.set_title(title);
            }
            let _ = tx.send(start(dialog));
        })
        .map_err(|_| interrupted_message.to_owned())?;
    let future = tauri::async_runtime::spawn_blocking(move || rx.recv().ok())
        .await
        .map_err(|_| interrupted_message.to_owned())?
        .ok_or_else(|| interrupted_message.to_owned())?;
    Ok(future
        .await
        .map(|handle| handle.path().to_string_lossy().into_owned()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use url::Url;

    use super::{
        DesktopConnectionMode, DesktopConnectionState, InstallationMatchedKind,
        PrefsChangedPayload, choice_allowed,
    };
    use crate::close_behavior::CloseBehavior;

    #[test]
    fn connection_state_variants_serialize_with_exact_tags_and_camel_case_fields() {
        assert_eq!(
            serde_json::to_value(DesktopConnectionState::Connecting {
                title: "正在打开工作台".into(),
                message: "等待服务".into(),
            })
            .unwrap(),
            json!({
                "state": "connecting",
                "title": "正在打开工作台",
                "message": "等待服务",
            })
        );
        assert_eq!(
            serde_json::to_value(DesktopConnectionState::Recovering {
                previous_service_id: Some("svc-1".into()),
                title: "正在恢复本地服务".into(),
                message: "恢复中".into(),
            })
            .unwrap(),
            json!({
                "state": "recovering",
                "previousServiceId": "svc-1",
                "title": "正在恢复本地服务",
                "message": "恢复中",
            })
        );
        let connected = DesktopConnectionState::Connected {
            api_origin: "http://127.0.0.1:43210".into(),
            token: "secret-token-value".into(),
            service_id: "svc-2".into(),
            mode: DesktopConnectionMode::ExistingUnverified,
        };
        assert!(!format!("{connected:?}").contains("secret-token-value"));
        assert_eq!(
            serde_json::to_value(&connected).unwrap(),
            json!({
                "state": "connected",
                "apiOrigin": "http://127.0.0.1:43210",
                "token": "secret-token-value",
                "serviceId": "svc-2",
                "mode": "existing_unverified",
            })
        );
        assert_eq!(
            serde_json::to_value(DesktopConnectionState::InstallationCheck {
                prompt_id: "a".repeat(32),
                title: "后台版本需要核对".into(),
                message: "说明".into(),
                matched: InstallationMatchedKind::Different,
                version: Some("0.2.9".into()),
            })
            .unwrap(),
            json!({
                "state": "installation_check",
                "promptId": "a".repeat(32),
                "title": "后台版本需要核对",
                "message": "说明",
                "matched": "different",
                "version": "0.2.9",
            })
        );
        assert_eq!(
            serde_json::to_value(DesktopConnectionState::Ended {
                service_id: Some("svc-2".into()),
                code: Some("1".into()),
                title: "后台已结束，页面保留".into(),
                message: "结束说明".into(),
            })
            .unwrap(),
            json!({
                "state": "ended",
                "serviceId": "svc-2",
                "code": "1",
                "title": "后台已结束，页面保留",
                "message": "结束说明",
            })
        );
        assert_eq!(
            serde_json::to_value(DesktopConnectionState::Error {
                title: "暂时无法打开工作台".into(),
                message: "错误".into(),
            })
            .unwrap(),
            json!({
                "state": "error",
                "title": "暂时无法打开工作台",
                "message": "错误",
            })
        );
    }

    #[test]
    fn prefs_changed_omits_unset_fields() {
        assert_eq!(
            serde_json::to_value(PrefsChangedPayload {
                always_on_top: Some(true),
                close_behavior: None,
                revision: None,
            })
            .unwrap(),
            json!({ "alwaysOnTop": true })
        );
        assert_eq!(
            serde_json::to_value(PrefsChangedPayload {
                always_on_top: None,
                close_behavior: Some(CloseBehavior::Tray),
                revision: Some(3),
            })
            .unwrap(),
            json!({ "closeBehavior": "tray", "revision": 3 })
        );
    }

    #[test]
    fn installation_choice_requires_local_tauri_origin_and_exact_hex_nonce() {
        let nonce = "a".repeat(32);
        let local = crate::local_app_url();
        assert!(choice_allowed(&local, &nonce, Some(&nonce)));
        assert!(!choice_allowed(&local, &nonce, None));
        assert!(!choice_allowed(&local, &"b".repeat(32), Some(&nonce)));
        assert!(!choice_allowed(&local, "short", Some("short")));
        for remote in [
            "http://127.0.0.1:43210/",
            "https://tauri.localhost.attacker.example/index.html",
            "http://tauri.localhost:8080/index.html",
            "https://example.org/",
        ] {
            let url = Url::parse(remote).unwrap();
            assert!(!choice_allowed(&url, &nonce, Some(&nonce)));
        }
    }
}
