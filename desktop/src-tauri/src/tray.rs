//! System tray icon with pure-Rust status dot compositing, dynamic DPI icon
//! refresh, live status menu, persistent close behavior, always-on-top toggle,
//! and silent application exit.

use std::{
    fmt,
    fs::OpenOptions,
    io::Write,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use tauri::{
    AppHandle, Manager, WebviewWindow,
    image::Image,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent},
};

use crate::{
    close_behavior::{CloseBehavior, CloseBehaviorStore},
    ipc::{DesktopShellState, PrefsChangedPayload, emit_to_local_main},
    window_close::WindowClose,
};

const TRAY_ID: &str = "prismlab-tray";
const MENU_STATUS: &str = "tray-status";
const MENU_TOGGLE_WINDOW: &str = "tray-toggle-window";
const MENU_ALWAYS_ON_TOP: &str = "tray-always-on-top";
const MENU_CLOSE_TO_TRAY: &str = "tray-close-to-tray";
const MENU_CLOSE_ASK: &str = "tray-close-ask";
const MENU_CLOSE_QUIT: &str = "tray-close-quit";
const MENU_QUIT: &str = "tray-quit";
const HINT_MARKER: &str = "desktop-tray-hint-shown";

// Amber (#d97706) for urgent pending items / failures, emerald (#10b981) for active agents.
const URGENT_FILL: [u8; 3] = [0xd9, 0x77, 0x06];
const URGENT_RING: [u8; 3] = [0x78, 0x35, 0x0f];
const RUNNING_FILL: [u8; 3] = [0x10, 0xb9, 0x81];
const RUNNING_RING: [u8; 3] = [0x06, 0x5f, 0x46];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrayStatus {
    pub active_agents: u32,
    pub attention_count: u32,
    pub urgent: bool,
    pub failures: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DotState {
    Idle,
    Running,
    Urgent,
}

struct BaseIcon {
    rgba: Vec<u8>,
    width: u32,
    height: u32,
}

struct AppliedTray {
    base_icon: BaseIcon,
    dot: Option<DotState>,
    status_text: Option<String>,
}

struct TrayInner {
    tray: TrayIcon,
    status_item: MenuItem<tauri::Wry>,
    pin_item: CheckMenuItem<tauri::Wry>,
    behavior_items: [CheckMenuItem<tauri::Wry>; 3],
    applied: Mutex<AppliedTray>,
    #[cfg(windows)]
    hint_toast: Mutex<Option<windows::UI::Notifications::ToastNotification>>,
}

pub struct TrayController {
    always_on_top: Arc<AtomicBool>,
    hint_marker: PathBuf,
    hint_shown: AtomicBool,
    inner: Option<TrayInner>,
}

impl fmt::Debug for TrayController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TrayController")
            .field("available", &self.inner.is_some())
            .field("always_on_top", &self.always_on_top.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl TrayController {
    pub fn disabled(private_state: PathBuf) -> Self {
        Self {
            always_on_top: Arc::new(AtomicBool::new(false)),
            hint_marker: private_state.join(HINT_MARKER),
            hint_shown: AtomicBool::new(true),
            inner: None,
        }
    }

    pub fn install(
        app: &AppHandle,
        private_state: PathBuf,
        closing: Arc<WindowClose>,
        behavior: Arc<CloseBehaviorStore>,
    ) -> Self {
        let hint_marker = private_state.join(HINT_MARKER);
        let hint_shown = hint_marker.exists();
        let always_on_top = Arc::new(AtomicBool::new(false));

        let inner = build_tray(app, closing, behavior, always_on_top.clone());

        Self {
            always_on_top,
            hint_marker,
            hint_shown: AtomicBool::new(hint_shown),
            inner,
        }
    }

    pub fn is_available(&self) -> bool {
        self.inner.is_some()
    }

    pub fn sync_close_behavior(&self, behavior: CloseBehavior) {
        if let Some(inner) = &self.inner {
            for (item, choice) in inner.behavior_items.iter().zip([
                CloseBehavior::Ask,
                CloseBehavior::Tray,
                CloseBehavior::Quit,
            ]) {
                let _ = item.set_checked(behavior == choice);
            }
        }
    }

    pub fn sync_always_on_top(&self, enabled: bool) {
        let changed = self.always_on_top.swap(enabled, Ordering::SeqCst) != enabled;
        if changed && let Some(inner) = &self.inner {
            let _ = inner.pin_item.set_checked(enabled);
        }
    }

    pub fn update_status(&self, status: TrayStatus) {
        let Some(inner) = &self.inner else {
            return;
        };
        let (dot, label, tooltip) = format_status(status);
        let Ok(mut applied) = inner.applied.lock() else {
            return;
        };

        if applied.dot != Some(dot) {
            let icon = render_icon(&applied.base_icon, dot);
            if inner.tray.set_icon(Some(icon)).is_ok() {
                applied.dot = Some(dot);
            }
        }
        if applied.status_text.as_deref() != Some(label.as_str()) {
            let menu_ok = inner.status_item.set_text(&label).is_ok();
            let _ = inner.tray.set_tooltip(Some(tooltip));
            if menu_ok {
                applied.status_text = Some(label);
            }
        }
    }

    /// Reload and re-composite the tray icon when monitor DPI scaling changes.
    pub fn refresh_dpi(&self, scale_factor: f64) {
        let Some(inner) = &self.inner else {
            return;
        };
        let target_size = tray_icon_size_for_scale(scale_factor);
        let Ok(mut applied) = inner.applied.lock() else {
            return;
        };
        if applied.base_icon.width == target_size {
            return;
        }
        let next_base = tray_base_icon_for_scale(scale_factor);
        let dot = applied.dot.unwrap_or(DotState::Idle);
        let icon = render_icon(&next_base, dot);
        if inner.tray.set_icon(Some(icon)).is_ok() {
            applied.base_icon = next_base;
        }
    }

    pub fn hide_to_tray(&self, window: &WebviewWindow) {
        let _ = window.hide();
        crate::webview_settings::set_memory_target_low(window, true);
        if self.hint_shown.load(Ordering::SeqCst) {
            return;
        }
        let created = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&self.hint_marker)
            .and_then(|mut file| file.write_all(b"1\n"))
            .is_ok();
        self.hint_shown.store(true, Ordering::SeqCst);
        if created {
            self.show_first_hide_toast(window);
        }
    }

    pub fn cleanup(&self) {
        if let Some(inner) = &self.inner {
            let _ = inner.tray.set_visible(false);
        }
    }

    #[cfg(windows)]
    fn show_first_hide_toast(&self, window: &WebviewWindow) {
        use windows::{
            Data::Xml::Dom::XmlDocument,
            Foundation::TypedEventHandler,
            UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager},
            core::HSTRING,
        };

        let Ok(notifier) = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(
            "org.prismlab.desktop",
        )) else {
            return;
        };
        if notifier.Setting().ok() != Some(NotificationSetting::Enabled) {
            return;
        }
        let Ok(xml) = XmlDocument::new() else {
            return;
        };
        let payload = "<toast><visual><binding template=\"ToastGeneric\"><text>PrismLab</text><text>PrismLab 已最小化到系统托盘，点击托盘图标可随时恢复窗口。</text></binding></visual><audio silent=\"true\"/></toast>";
        if xml.LoadXml(&HSTRING::from(payload)).is_err() {
            return;
        }
        let Ok(toast) = ToastNotification::CreateToastNotification(&xml) else {
            return;
        };
        let _ = toast.SetTag(&HSTRING::from("tray-hint"));
        let click_window = window.clone();
        let _ = toast.Activated(&TypedEventHandler::new(move |_, _| {
            show_main_window(&click_window);
            Ok(())
        }));
        if notifier.Show(&toast).is_ok()
            && let Some(inner) = &self.inner
            && let Ok(mut slot) = inner.hint_toast.lock()
        {
            *slot = Some(toast);
        }
    }

    #[cfg(not(windows))]
    #[cfg(not(target_os = "macos"))]
    fn show_first_hide_toast(&self, _window: &WebviewWindow) {}

    #[cfg(target_os = "macos")]
    fn show_first_hide_toast(&self, window: &WebviewWindow) {
        use tauri_plugin_notification::NotificationExt;

        let _ = window
            .app_handle()
            .notification()
            .builder()
            .id(0x5052_4953)
            .title("PrismLab")
            .body("PrismLab 已最小化到菜单栏，点击通知或程序坞图标可恢复窗口。")
            .extra("prismlab", serde_json::json!({ "kind": "tray_hint" }))
            .show();
    }
}

fn build_tray(
    app: &AppHandle,
    closing: Arc<WindowClose>,
    behavior: Arc<CloseBehaviorStore>,
    always_on_top: Arc<AtomicBool>,
) -> Option<TrayInner> {
    let base_icon = tray_base_icon(app);

    let status_item =
        MenuItem::with_id(app, MENU_STATUS, "PrismLab · 空闲", false, None::<&str>).ok()?;
    let toggle_item = MenuItem::with_id(
        app,
        MENU_TOGGLE_WINDOW,
        "显示 / 隐藏窗口",
        true,
        None::<&str>,
    )
    .ok()?;
    let pin_item = CheckMenuItem::with_id(
        app,
        MENU_ALWAYS_ON_TOP,
        "窗口置顶",
        true,
        false,
        None::<&str>,
    )
    .ok()?;
    let selected = behavior.snapshot().behavior;
    let behavior_items = [
        CheckMenuItem::with_id(
            app,
            MENU_CLOSE_ASK,
            "关闭时询问",
            true,
            selected == CloseBehavior::Ask,
            None::<&str>,
        )
        .ok()?,
        CheckMenuItem::with_id(
            app,
            MENU_CLOSE_TO_TRAY,
            "关闭时最小化到托盘",
            true,
            selected == CloseBehavior::Tray,
            None::<&str>,
        )
        .ok()?,
        CheckMenuItem::with_id(
            app,
            MENU_CLOSE_QUIT,
            "关闭时直接退出",
            true,
            selected == CloseBehavior::Quit,
            None::<&str>,
        )
        .ok()?,
    ];
    let separator = PredefinedMenuItem::separator(app).ok()?;
    let quit_item = MenuItem::with_id(app, MENU_QUIT, "退出 PrismLab", true, None::<&str>).ok()?;

    let menu = Menu::with_items(
        app,
        &[
            &status_item,
            &toggle_item,
            &pin_item,
            &behavior_items[0],
            &behavior_items[1],
            &behavior_items[2],
            &separator,
            &quit_item,
        ],
    )
    .ok()?;

    let menu_pin = pin_item.clone();
    let menu_behaviors = behavior_items.clone();
    let initial_icon = Image::new_owned(base_icon.rgba.clone(), base_icon.width, base_icon.height);

    let tray = TrayIconBuilder::with_id(TRAY_ID)
        .icon(initial_icon)
        .tooltip("PrismLab")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |handle, event| {
            if closing.is_exiting() {
                return;
            }
            match event.id().as_ref() {
                MENU_TOGGLE_WINDOW => {
                    if let Some(window) = handle.get_webview_window("main") {
                        let visible = window.is_visible().unwrap_or(false);
                        let minimized = window.is_minimized().unwrap_or(false);
                        if visible && !minimized && closing.retains_workbench() {
                            let _ = window.hide();
                            crate::webview_settings::set_memory_target_low(&window, true);
                        } else {
                            show_main_window(&window);
                        }
                    }
                }
                MENU_ALWAYS_ON_TOP => {
                    let prev = always_on_top.load(Ordering::SeqCst);
                    let next = menu_pin.is_checked().unwrap_or(!prev);
                    always_on_top.store(next, Ordering::SeqCst);
                    if let Some(shell) = handle.try_state::<Arc<DesktopShellState>>() {
                        shell.set_always_on_top_state(next);
                    }
                    if let Some(window) = handle.get_webview_window("main") {
                        let _ = window.set_always_on_top(next);
                        emit_to_local_main(
                            &window,
                            "desktop:prefs-changed",
                            &PrefsChangedPayload {
                                always_on_top: Some(next),
                                close_behavior: None,
                                revision: None,
                            },
                        );
                    }
                }
                MENU_CLOSE_ASK | MENU_CLOSE_TO_TRAY | MENU_CLOSE_QUIT => {
                    let next = match event.id().as_ref() {
                        MENU_CLOSE_TO_TRAY => CloseBehavior::Tray,
                        MENU_CLOSE_QUIT => CloseBehavior::Quit,
                        _ => CloseBehavior::Ask,
                    };
                    match behavior.set(next) {
                        Ok(()) => closing.cancel_prompt(handle),
                        Err(error) => {
                            eprintln!("PrismLab Desktop: could not save close preference: {error}")
                        }
                    }
                    let snap = behavior.snapshot();
                    for (item, choice) in menu_behaviors.iter().zip([
                        CloseBehavior::Ask,
                        CloseBehavior::Tray,
                        CloseBehavior::Quit,
                    ]) {
                        let _ = item.set_checked(snap.behavior == choice);
                    }
                    if let Some(window) = handle.get_webview_window("main") {
                        emit_to_local_main(
                            &window,
                            "desktop:prefs-changed",
                            &PrefsChangedPayload {
                                always_on_top: None,
                                close_behavior: Some(snap.behavior),
                                revision: Some(snap.revision),
                            },
                        );
                    }
                }
                MENU_QUIT => {
                    closing.perform_clean_quit(handle);
                }
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            let activate = matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            );
            if activate && let Some(window) = tray.app_handle().get_webview_window("main") {
                show_main_window(&window);
            }
        })
        .build(app)
        .ok()?;

    Some(TrayInner {
        tray,
        status_item,
        pin_item,
        behavior_items,
        applied: Mutex::new(AppliedTray {
            base_icon,
            dot: Some(DotState::Idle),
            status_text: Some("PrismLab · 空闲".to_owned()),
        }),
        #[cfg(windows)]
        hint_toast: Mutex::new(None),
    })
}

pub(crate) fn tray_icon_size_for_scale(scale: f64) -> u32 {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    match (16.0 * scale).round() as u32 {
        0..=17 => 16,
        18..=21 => 20,
        22..=25 => 24,
        26..=29 => 28,
        _ => 32,
    }
}

fn tray_base_icon_for_scale(scale: f64) -> BaseIcon {
    macro_rules! embed_tray_png {
        ($path:literal) => {{
            // Track the source PNG as well as Tauri's decoded compile-time image.
            const _: &[u8] = include_bytes!(concat!("../", $path));
            tauri::include_image!($path)
        }};
    }

    let icon = match tray_icon_size_for_scale(scale) {
        16 => embed_tray_png!("icons/tray-16.png"),
        20 => embed_tray_png!("icons/tray-20.png"),
        24 => embed_tray_png!("icons/tray-24.png"),
        28 => embed_tray_png!("icons/tray-28.png"),
        _ => embed_tray_png!("icons/tray-32.png"),
    };
    BaseIcon {
        rgba: icon.rgba().to_vec(),
        width: icon.width(),
        height: icon.height(),
    }
}

fn tray_base_icon(app: &AppHandle) -> BaseIcon {
    let scale = app
        .primary_monitor()
        .ok()
        .flatten()
        .map_or(1.0, |monitor| monitor.scale_factor());
    tray_base_icon_for_scale(scale)
}

pub fn show_main_window(window: &WebviewWindow) {
    let window = window.clone();
    let app = window.app_handle().clone();
    let _ = app.run_on_main_thread(move || {
        if window
            .app_handle()
            .try_state::<Arc<WindowClose>>()
            .is_some_and(|close| close.is_exiting())
        {
            return;
        }
        if window
            .app_handle()
            .try_state::<Arc<crate::initial_window::InitialWindow>>()
            .is_some_and(|initial| !initial.revealed.load(Ordering::SeqCst))
        {
            return;
        }
        crate::webview_settings::set_memory_target_low(&window, false);
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        crate::titlebar::sync_state(&window);
    });
}

fn format_status(status: TrayStatus) -> (DotState, String, String) {
    let pending_urgent = if status.urgent {
        status.attention_count.max(1).max(status.failures)
    } else {
        status.failures
    };
    if pending_urgent > 0 {
        let label = format!("PrismLab · {pending_urgent} 项待处理");
        let tooltip = format!("PrismLab — {pending_urgent} 项待处理");
        (DotState::Urgent, label, tooltip)
    } else if status.active_agents > 0 {
        let label = format!("PrismLab · {} 个助手运行中", status.active_agents);
        let tooltip = format!("PrismLab — {} 个助手运行中", status.active_agents);
        (DotState::Running, label, tooltip)
    } else {
        (
            DotState::Idle,
            "PrismLab · 空闲".to_owned(),
            "PrismLab".to_owned(),
        )
    }
}

fn render_icon(base: &BaseIcon, dot: DotState) -> Image<'static> {
    let mut rgba = base.rgba.clone();
    let (fill, ring) = match dot {
        DotState::Idle => return Image::new_owned(rgba, base.width, base.height),
        DotState::Running => (RUNNING_FILL, RUNNING_RING),
        DotState::Urgent => (URGENT_FILL, URGENT_RING),
    };

    let width = base.width as usize;
    let height = base.height as usize;
    // Preserve the existing 8px status dot at 32px and scale it across native DPI sizes.
    let unit = width.min(height) as f32 / 32.0;
    let inner_radius = 4.0 * unit;
    let outer_radius = inner_radius + unit;
    let margin = 0.96 * unit;
    let cx = (width as f32) - outer_radius - margin;
    let cy = (height as f32) - outer_radius - margin;

    // Keep the badge separate from the lower-right segment.
    let clear_radius = outer_radius + 1.65 * unit;
    let x_start = (cx - clear_radius - 0.5).floor().max(0.0) as usize;
    let x_end = (cx + clear_radius + 0.5).ceil().min(width as f32) as usize;
    let y_start = (cy - clear_radius - 0.5).floor().max(0.0) as usize;
    let y_end = (cy + clear_radius + 0.5).ceil().min(height as f32) as usize;

    for y in y_start..y_end {
        for x in x_start..x_end {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let keep = (dist - clear_radius + 0.5).clamp(0.0, 1.0);
            if keep < 1.0 {
                let alpha = &mut rgba[(y * width + x) * 4 + 3];
                *alpha = (f32::from(*alpha) * keep).round() as u8;
            }
            let coverage = (outer_radius + 0.5 - dist).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let ring_mix = (dist - (inner_radius - 0.5)).clamp(0.0, 1.0);
            let sr = lerp_u8(fill[0], ring[0], ring_mix);
            let sg = lerp_u8(fill[1], ring[1], ring_mix);
            let sb = lerp_u8(fill[2], ring[2], ring_mix);
            blend_pixel(&mut rgba, width, x, y, [sr, sg, sb], coverage);
        }
    }

    Image::new_owned(rgba, base.width, base.height)
}

fn lerp_u8(from: u8, to: u8, t: f32) -> u8 {
    let value = f32::from(from) + (f32::from(to) - f32::from(from)) * t;
    value.round().clamp(0.0, 255.0) as u8
}

fn blend_pixel(rgba: &mut [u8], width: usize, x: usize, y: usize, rgb: [u8; 3], src_alpha: f32) {
    let idx = (y * width + x) * 4;
    if idx + 3 >= rgba.len() {
        return;
    }
    let sa = src_alpha.clamp(0.0, 1.0);
    let da = f32::from(rgba[idx + 3]) / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.0 {
        return;
    }
    for channel in 0..3 {
        let sc = f32::from(rgb[channel]) / 255.0;
        let dc = f32::from(rgba[idx + channel]) / 255.0;
        let out_c = (sc * sa + dc * da * (1.0 - sa)) / out_a;
        rgba[idx + channel] = (out_c * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    rgba[idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

#[cfg(test)]
mod tests {
    use super::tray_icon_size_for_scale;

    #[test]
    fn maps_dpi_scale_factors_to_exact_embedded_tray_icon_buckets() {
        assert_eq!(tray_icon_size_for_scale(1.0), 16);
        assert_eq!(tray_icon_size_for_scale(1.25), 20);
        assert_eq!(tray_icon_size_for_scale(1.5), 24);
        assert_eq!(tray_icon_size_for_scale(1.75), 28);
        assert_eq!(tray_icon_size_for_scale(2.0), 32);
        assert_eq!(tray_icon_size_for_scale(3.0), 32);
        assert_eq!(tray_icon_size_for_scale(f64::NAN), 16);
        assert_eq!(tray_icon_size_for_scale(0.0), 16);
    }
}
