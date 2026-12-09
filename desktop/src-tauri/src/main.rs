#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use tauri::{
    Manager, WebviewUrl, WebviewWindowBuilder,
    webview::{NewWindowResponse, PageLoadEvent},
    window::Color,
};
use tauri_plugin_opener::OpenerExt;
use url::Url;

mod appearance;
mod badge;
mod close_behavior;
mod closing;
mod config;
mod connection;
mod drag_drop;
mod initial_window;
mod ipc;
mod keep_awake;
mod lifecycle;
mod notifications;
#[cfg(windows)]
mod snap_layouts;
mod titlebar;
mod tray;
mod upgrade;
#[cfg(windows)]
mod webview_recovery;
mod webview_settings;
mod window_close;
mod window_state;

#[cfg(test)]
#[path = "tests/closing.rs"]
mod closing_tests;
#[cfg(test)]
#[path = "tests/desktop.rs"]
mod tests;
#[cfg(all(test, windows))]
#[path = "tests/webview_recovery.rs"]
mod webview_recovery_tests;
#[cfg(test)]
#[path = "tests/window_close.rs"]
mod window_close_tests;

type Result<T> = std::result::Result<T, String>;

const CANVAS_LIGHT: Color = Color(0xfc, 0xfc, 0xfd, 0xff);
const CANVAS_DARK: Color = Color(0x0e, 0x0e, 0x10, 0xff);
pub(crate) const MAX_EXTERNAL_LINKS_PER_WINDOW: usize = 3;
pub(crate) const EXTERNAL_LINK_WINDOW: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub(crate) struct ExternalLinkLimiter {
    max_launches: usize,
    window: Duration,
    launches: VecDeque<Instant>,
}

impl Default for ExternalLinkLimiter {
    fn default() -> Self {
        Self::new(MAX_EXTERNAL_LINKS_PER_WINDOW, EXTERNAL_LINK_WINDOW)
    }
}

impl ExternalLinkLimiter {
    pub(crate) fn new(max_launches: usize, window: Duration) -> Self {
        Self {
            max_launches,
            window,
            launches: VecDeque::with_capacity(max_launches),
        }
    }

    pub(crate) fn allow(&mut self) -> bool {
        self.allow_at(Instant::now())
    }

    pub(crate) fn allow_at(&mut self, now: Instant) -> bool {
        while let Some(&oldest) = self.launches.front() {
            if now.saturating_duration_since(oldest) >= self.window {
                self.launches.pop_front();
            } else {
                break;
            }
        }
        if self.launches.len() >= self.max_launches {
            return false;
        }
        self.launches.push_back(now);
        true
    }
}

pub(crate) fn reveal_initial_window(
    window: &tauri::WebviewWindow,
    initial: &initial_window::InitialWindow,
    exiting: &AtomicBool,
) {
    // All callers run on the UI thread. Exit and first reveal therefore cannot
    // interleave into a late ShowWindow after the quit path has hidden it.
    if exiting.load(Ordering::SeqCst) || initial.revealed.swap(true, Ordering::SeqCst) {
        return;
    }
    if initial.should_maximize.load(Ordering::SeqCst) {
        let _ = window.maximize();
    }
    let _ = window.show();
    let _ = window.set_focus();
    titlebar::sync_state(window);
}

fn main() {
    if let Err(error) = run() {
        eprintln!("PrismLab Desktop: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let (send, receive) = mpsc::channel();
    let exiting = Arc::new(AtomicBool::new(false));
    let pending_choice = Arc::new(Mutex::new(None));
    let closing = Arc::new(window_close::WindowClose::new(
        send.clone(),
        exiting.clone(),
        pending_choice.clone(),
    ));
    let setup_closing = closing.clone();
    let setup_send = send.clone();
    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder.plugin(tauri_plugin_notification::init());
    let app = builder
        .manage(closing.clone())
        .invoke_handler(tauri::generate_handler![
            ipc::desktop_bootstrap_state,
            ipc::desktop_app_ready,
            ipc::desktop_choose_existing_service,
            ipc::desktop_set_appearance,
            ipc::desktop_set_shell_metrics,
            ipc::desktop_set_window_prefs,
            ipc::desktop_send_notification,
            ipc::desktop_ack_close,
            ipc::desktop_respond_close,
            ipc::desktop_set_drop_context,
            ipc::desktop_set_snap_maximize_rect,
            ipc::desktop_pick_directory,
            ipc::desktop_pick_executable,
            titlebar::prismlab_window_minimize,
            titlebar::prismlab_window_toggle_maximize,
            titlebar::prismlab_window_close,
            titlebar::prismlab_window_start_dragging,
            titlebar::prismlab_window_is_maximized,
        ])
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .setup(move |app| {
            let options =
                config::Options::parse(std::env::args_os().skip(1), app.path().local_data_dir()?)
                    .map_err(std::io::Error::other)?;
            let smoke = options.smoke;
            setup_closing.set_smoke(smoke);
            let close_behavior = Arc::new(close_behavior::CloseBehaviorStore::new(
                options.private_state.join(close_behavior::FILE_NAME),
            ));
            app.manage(close_behavior.clone());
            let appearance_path = options.private_state.join(appearance::FILE_NAME);
            let saved_appearance = appearance::SavedAppearance::load(&appearance_path);
            let initial_window = Arc::new(initial_window::InitialWindow::default());
            app.manage(initial_window.clone());

            let allowed_api_origin = Arc::new(Mutex::new(String::new()));
            let legacy_nav_origin: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
            let active_connection: Arc<Mutex<Option<connection::Connection>>> =
                Arc::new(Mutex::new(None));
            let document_generation = Arc::new(AtomicU64::new(0));

            #[cfg(target_os = "macos")]
            if let Err(error) = notifications::install_mac_action_handler(
                app.handle(),
                document_generation.clone(),
            ) {
                eprintln!("PrismLab Desktop: {error}");
            }

            let keep_awake_ctrl = Arc::new(keep_awake::KeepAwakeController::new());
            app.manage(keep_awake_ctrl.clone());
            let tray_ctrl = Arc::new(if !smoke {
                tray::TrayController::install(
                    app.handle(),
                    options.private_state.clone(),
                    setup_closing.clone(),
                    close_behavior.clone(),
                )
            } else {
                tray::TrayController::disabled(options.private_state.clone())
            });
            app.manage(tray_ctrl.clone());

            let drop_handler = if !smoke {
                Some(Arc::new(drag_drop::DragDropHandler::new(
                    document_generation.clone(),
                    active_connection.clone(),
                    exiting.clone(),
                )))
            } else {
                None
            };

            let nav_legacy = legacy_nav_origin.clone();
            let navigation_generation = document_generation.clone();
            let navigation_close = setup_closing.clone();
            let nav_drop = drop_handler.clone();
            let link_origin = allowed_api_origin.clone();
            let link_limiter = Arc::new(Mutex::new(ExternalLinkLimiter::default()));
            let links = app.handle().clone();
            let close_request = setup_closing.clone();
            let close_app = app.handle().clone();

            let window_builder = WebviewWindowBuilder::new(
                app,
                "main",
                WebviewUrl::App("index.html".into()),
            )
            .title("PrismLab")
            .inner_size(1280.0, 800.0)
            .min_inner_size(390.0, 540.0)
            .center()
            .prevent_overflow()
            .background_color(saved_appearance.canvas())
            .theme(saved_appearance.theme())
            .visible(false);
            #[cfg(target_os = "windows")]
            // Windows uses the Web titlebar; smoke keeps the native chrome.
            let window_builder = window_builder.decorations(smoke);
            #[cfg(target_os = "macos")]
            // Transparent uses the canvas for the native bar and preserves dragging; Overlay
            // would need a custom drag region in the web frontend.
            let window_builder = window_builder
                .title_bar_style(tauri::TitleBarStyle::Transparent)
                .hidden_title(true);

            let window = window_builder
                .data_directory(options.private_state.join("desktop-webview"))
                .on_navigation(move |url| {
                    let allowed = is_local_tauri_url(url)
                        || nav_legacy.lock().is_ok_and(|legacy| {
                            legacy.as_deref() == Some(url.origin().ascii_serialization().as_str())
                        });
                    if allowed {
                        navigation_generation.fetch_add(1, Ordering::SeqCst);
                        navigation_close.document_changed();
                        if let Some(handler) = &nav_drop {
                            handler.set_context(None);
                        }
                    }
                    allowed
                })
                .on_new_window(move |url, _| {
                    let active_origin = link_origin.lock().ok().map(|v| v.clone());
                    if external_link(&url, active_origin.as_deref()) {
                        let allowed = link_limiter
                            .lock()
                            .is_ok_and(|mut limiter| limiter.allow());
                        if !allowed {
                            eprintln!("PrismLab Desktop: rate-limited external link open.");
                        } else if links.opener().open_url(url.as_str(), None::<&str>).is_err() {
                            eprintln!(
                                "PrismLab Desktop: could not open external link in the system browser."
                            );
                        }
                    }
                    NewWindowResponse::Deny
                })
                .on_page_load(move |window, payload| {
                    if payload.event() != PageLoadEvent::Finished {
                        return;
                    }
                    if !smoke && is_local_tauri_url(payload.url()) {
                        titlebar::sync_state(&window);
                    }
                })
                .build()?;

            webview_settings::apply(&window, allowed_api_origin.clone(), smoke);
            let _ = window.set_zoom(saved_appearance.zoom());

            let state_tracker = if !smoke {
                let tracker = Arc::new(window_state::WindowStateTracker::new(
                    options.private_state.join(window_state::FILE_NAME),
                ));
                initial_window
                    .should_maximize
                    .store(tracker.restore(&window), Ordering::SeqCst);
                app.manage(tracker.clone());
                Some(tracker)
            } else {
                None
            };

            #[cfg(windows)]
            let snap_layouts = if !smoke {
                match snap_layouts::SnapLayouts::install(&window, document_generation.clone()) {
                    Ok(snap) => Some(snap),
                    Err(error) => {
                        eprintln!("PrismLab Desktop: {error}");
                        None
                    }
                }
            } else {
                None
            };

            #[cfg(windows)]
            if let Err(error) = webview_recovery::install(
                &window,
                active_connection.clone(),
                exiting.clone(),
                options.private_state.join(webview_recovery::LOG_FILE_NAME),
            ) {
                eprintln!("PrismLab Desktop: {error}");
            }

            let shell_state = Arc::new(ipc::DesktopShellState::new(ipc::ShellInit {
                smoke,
                controls: setup_send.clone(),
                pending_choice: pending_choice.clone(),
                appearance_path,
                saved_appearance,
                tray: tray_ctrl.clone(),
                keep_awake: keep_awake_ctrl,
                close_behavior,
                closing: setup_closing.clone(),
                initial_window: initial_window.clone(),
                exiting: exiting.clone(),
                document_generation,
                drop_handler: drop_handler.clone(),
                #[cfg(windows)]
                snap_layouts,
            }));
            app.manage(shell_state.clone());

            // Keep the custom titlebar's maximize/focus state in sync with Snap and keyboard changes.
            let titlebar_watcher = if !smoke {
                Some(titlebar::StateWatcher::start(window.clone()))
            } else {
                None
            };

            if smoke {
                window.show()?;
            } else {
                initial_window::schedule_reveal_fallback(
                    window.clone(),
                    initial_window.clone(),
                    exiting.clone(),
                );
            }

            let event_window = window.clone();
            let event_tray = tray_ctrl.clone();
            let was_minimized = Arc::new(AtomicBool::new(false));
            window.on_window_event(move |event| {
                match event {
                    tauri::WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        close_request.request(&close_app);
                        return;
                    }
                    tauri::WindowEvent::Focused(focused) => {
                        let maximized = event_window.is_maximized().unwrap_or(false);
                        titlebar::emit_state(&event_window, maximized, *focused);
                        if *focused
                            && !event_window.is_minimized().unwrap_or(false)
                            && was_minimized.swap(false, Ordering::SeqCst)
                        {
                            webview_settings::set_memory_target_low(&event_window, false);
                        }
                    }
                    tauri::WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                        event_tray.refresh_dpi(*scale_factor);
                        if let Some(watcher) = &titlebar_watcher {
                            watcher.notify();
                        }
                    }
                    tauri::WindowEvent::Resized(size) => {
                        let minimized = (size.width == 0 && size.height == 0)
                            || event_window.is_minimized().unwrap_or(false);
                        if minimized {
                            if !was_minimized.swap(true, Ordering::SeqCst) {
                                webview_settings::set_memory_target_low(&event_window, true);
                            }
                        } else if was_minimized.swap(false, Ordering::SeqCst)
                            && event_window.is_visible().unwrap_or(true)
                        {
                            webview_settings::set_memory_target_low(&event_window, false);
                        }
                        if let Some(watcher) = &titlebar_watcher {
                            watcher.notify();
                        }
                    }
                    tauri::WindowEvent::Moved(_) => {
                        if let Some(watcher) = &titlebar_watcher {
                            watcher.notify();
                        }
                    }
                    _ => {}
                }
                if let Some(tracker) = &state_tracker {
                    tracker.on_event(&event_window, event);
                }
                if let Some(handler) = &drop_handler
                    && let tauri::WindowEvent::DragDrop(drag_event) = event
                {
                    handler.handle(&event_window, drag_event);
                }
            });

            let assets = find_assets(app.path().resource_dir()?);
            let handle = app.handle().clone();
            let close = setup_closing.clone();
            let intent = close.intent.clone();
            let completed_close = close.clone();
            let completed_app = handle.clone();
            let last_error_message: Mutex<Option<String>> = Mutex::new(None);
            thread::spawn(move || {
                lifecycle::supervise_with_intent(
                    options,
                    assets,
                    receive,
                    intent,
                    move |event| {
                        if close.is_exiting() {
                            if let lifecycle::Event::Exit(_) = event {
                                close.finish_exit(&handle, 0);
                            }
                            return;
                        }
                        match event {
                            lifecycle::Event::Connected(connection, mode) => {
                                if let Ok(mut pending) = pending_choice.lock() {
                                    *pending = None;
                                }
                                if let Ok(mut last_err) = last_error_message.lock() {
                                    *last_err = None;
                                }
                                let legacy_fallback = mode
                                    == lifecycle::ConnectionMode::ExistingUnverified
                                    && !connection.supports_desktop_cors(Duration::from_secs(2));
                                let previous_origin = allowed_api_origin
                                    .lock()
                                    .ok()
                                    .map(|mut value| {
                                        std::mem::replace(&mut *value, connection.origin())
                                    });
                                let previous_connection = active_connection
                                    .lock()
                                    .ok()
                                    .map(|mut conn| conn.replace(connection.clone()));

                                if !legacy_fallback {
                                    if let Ok(mut legacy) = legacy_nav_origin.lock() {
                                        *legacy = None;
                                    }
                                    close.connected(&connection, mode);
                                    let next_state = ipc::DesktopConnectionState::Connected {
                                        api_origin: connection.origin(),
                                        token: connection.token().to_owned(),
                                        service_id: connection.service_id.clone(),
                                        mode: ipc::DesktopConnectionMode::from(mode),
                                    };
                                    shell_state.set_connection_state(next_state.clone());
                                    if let Some(window) = handle.get_webview_window("main") {
                                        let _ = window.set_title(&clean_native_window_title(
                                            &mode.window_title(),
                                        ));
                                        ipc::emit_to_local_main(
                                            &window,
                                            "desktop:connection",
                                            &next_state,
                                        );
                                    }
                                } else {
                                    let previous_legacy = legacy_nav_origin
                                        .lock()
                                        .ok()
                                        .map(|mut value| value.replace(connection.origin()));
                                    let retained = close.retains_workbench();
                                    if retained {
                                        close.connected(&connection, mode);
                                    }
                                    let nav_window = handle.get_webview_window("main");
                                    let accepted = if let Some(window) = &nav_window {
                                        #[cfg(target_os = "windows")]
                                        let _ = window.set_decorations(true);
                                        let _ = window.set_title(&clean_native_window_title(
                                            &mode.window_title(),
                                        ));
                                        match window.navigate(connection.launch_url()) {
                                            Ok(()) => true,
                                            Err(error) => {
                                                let detail = error.to_string();
                                                let safe = detail
                                                    .split("http://")
                                                    .next()
                                                    .unwrap_or(&detail)
                                                    .split("token=")
                                                    .next()
                                                    .unwrap_or(&detail)
                                                    .trim();
                                                eprintln!(
                                                    "PrismLab Desktop: legacy workbench navigation failed: {}",
                                                    if safe.is_empty() {
                                                        "navigation error"
                                                    } else {
                                                        safe
                                                    }
                                                );
                                                false
                                            }
                                        }
                                    } else {
                                        eprintln!(
                                            "PrismLab Desktop: main window unavailable during legacy navigation."
                                        );
                                        false
                                    };
                                    if window_close::establishes_workbench(retained, accepted)
                                        && !retained
                                    {
                                        close.connected(&connection, mode);
                                    }
                                    if accepted {
                                        if let Some(window) = nav_window {
                                            let initial = initial_window.clone();
                                            let exiting = exiting.clone();
                                            let _ = handle.run_on_main_thread(move || {
                                                reveal_initial_window(&window, &initial, &exiting)
                                            });
                                        }
                                    } else {
                                        if let Some(previous) = previous_legacy
                                            && let Ok(mut value) = legacy_nav_origin.lock()
                                        {
                                            *value = previous;
                                        }
                                        if let Some(previous) = previous_origin
                                            && let Ok(mut value) = allowed_api_origin.lock()
                                        {
                                            *value = previous;
                                        }
                                        if !retained
                                            && let Some(previous) = previous_connection
                                            && let Ok(mut conn) = active_connection.lock()
                                        {
                                            *conn = previous;
                                        }
                                        if let Some(window) = nav_window {
                                            let initial = initial_window.clone();
                                            let exiting = exiting.clone();
                                            let _ = handle.run_on_main_thread(move || {
                                                reveal_initial_window(&window, &initial, &exiting)
                                            });
                                        }
                                        let _ = setup_send.send(lifecycle::Control::NavigationFailed);
                                    }
                                }
                            }
                            lifecycle::Event::InstallationCheck { prompt_id, matched } => {
                                if let Ok(mut pending) = pending_choice.lock() {
                                    *pending = Some(prompt_id.clone());
                                }
                                let reason = if matched == connection::InstallationMatch::Different {
                                    "现有后台的程序版本或页面资源与此安装包不同。"
                                } else {
                                    "无法核对现有后台的版本；它可能来自较早的安装或其他启动入口。"
                                };
                                let message = format!(
                                    "{reason} 当前安装为 PrismLab {}。安装新文件不会替换仍在运行的后台。为保护任务，本窗口不会自动停止它。可以打开现有工作台，通过窗口 X 查看退出选择；较早页面不支持时仍需使用原有退出入口。有待核对事项时保留记录，不要重放输入。",
                                    env!("CARGO_PKG_VERSION")
                                );
                                let matched_kind =
                                    if matched == connection::InstallationMatch::Different {
                                        ipc::InstallationMatchedKind::Different
                                    } else {
                                        ipc::InstallationMatchedKind::Unverified
                                    };
                                let next_state = ipc::DesktopConnectionState::InstallationCheck {
                                    prompt_id,
                                    title: "后台版本需要核对".to_owned(),
                                    message,
                                    matched: matched_kind,
                                    version: Some(env!("CARGO_PKG_VERSION").to_owned()),
                                };
                                shell_state.set_connection_state(next_state.clone());
                                if let Some(window) = handle.get_webview_window("main") {
                                    let _ = window.set_title("PrismLab — 后台版本需要核对");
                                    ipc::emit_to_local_main(
                                        &window,
                                        "desktop:connection",
                                        &next_state,
                                    );
                                    let initial = initial_window.clone();
                                    let exiting = exiting.clone();
                                    let _ = handle.run_on_main_thread(move || {
                                        reveal_initial_window(&window, &initial, &exiting)
                                    });
                                }
                            }
                            lifecycle::Event::Message(title, message) => {
                                if let Ok(mut pending) = pending_choice.lock() {
                                    *pending = None;
                                }
                                let next_state = if title == "正在恢复本地服务" {
                                    let previous_service_id = active_connection
                                        .lock()
                                        .ok()
                                        .and_then(|conn| conn.as_ref().map(|c| c.service_id.clone()));
                                    ipc::DesktopConnectionState::Recovering {
                                        previous_service_id,
                                        title: title.to_owned(),
                                        message,
                                    }
                                } else if title == "正在打开工作台" {
                                    ipc::DesktopConnectionState::Connecting {
                                        title: title.to_owned(),
                                        message,
                                    }
                                } else {
                                    if let Ok(mut last_err) = last_error_message.lock() {
                                        *last_err = Some(message.clone());
                                    }
                                    ipc::DesktopConnectionState::Error {
                                        title: title.to_owned(),
                                        message,
                                    }
                                };
                                shell_state.set_connection_state(next_state.clone());
                                if let Some(window) = handle.get_webview_window("main") {
                                    if close.retains_workbench()
                                        && let Some(status) = close.status_title(title)
                                    {
                                        let _ = window.set_title(&clean_native_window_title(&status));
                                    }
                                    ipc::emit_to_local_main(
                                        &window,
                                        "desktop:connection",
                                        &next_state,
                                    );
                                    let initial = initial_window.clone();
                                    let exiting = exiting.clone();
                                    let _ = handle.run_on_main_thread(move || {
                                        reveal_initial_window(&window, &initial, &exiting)
                                    });
                                }
                            }
                            lifecycle::Event::ServiceEnded { service_id, code } => {
                                let cleared = if let Ok(mut conn) = active_connection.lock()
                                    && conn.as_ref().is_some_and(|c| c.service_id == service_id)
                                {
                                    *conn = None;
                                    true
                                } else {
                                    false
                                };
                                if cleared && let Ok(mut origin) = allowed_api_origin.lock() {
                                    origin.clear();
                                }
                                if close.retains_workbench() {
                                    if close.service_ended(&service_id, code) {
                                        let fallback_message = if code == 0 {
                                            "本地服务已正常结束。当前页面内容保留，可关闭窗口或重新打开工作台。"
                                                .to_owned()
                                        } else {
                                            last_error_message
                                                .lock()
                                                .ok()
                                                .and_then(|mut err| err.take())
                                                .unwrap_or_else(|| {
                                                    "本地服务已结束。当前页面内容保留，请先核对未提交内容。"
                                                        .to_owned()
                                                })
                                        };
                                        let next_state = ipc::DesktopConnectionState::Ended {
                                            service_id: Some(service_id),
                                            code: Some(code.to_string()),
                                            title: "后台已结束，页面保留".to_owned(),
                                            message: fallback_message,
                                        };
                                        shell_state.set_connection_state(next_state.clone());
                                        if let Some(window) = handle.get_webview_window("main") {
                                            if let Some(title) =
                                                close.status_title("后台已结束，页面保留")
                                            {
                                                let _ = window
                                                    .set_title(&clean_native_window_title(&title));
                                            }
                                            ipc::emit_to_local_main(
                                                &window,
                                                "desktop:connection",
                                                &next_state,
                                            );
                                        }
                                    }
                                } else {
                                    close.bootstrap_exit(&handle, 1);
                                }
                            }
                            lifecycle::Event::Exit(code) => {
                                if let Ok(mut pending) = pending_choice.lock() {
                                    *pending = None;
                                }
                                close.bootstrap_exit(&handle, code);
                            }
                        }
                    },
                );
                // The owned process can end between the quit signal and its
                // next receive. Completion still releases the hidden shell.
                if completed_close.is_exiting() {
                    completed_close.finish_exit(&completed_app, 0);
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .map_err(|_| {
            #[cfg(windows)]
            {
                "无法创建桌面窗口；请确认已安装 WebView2 Runtime，且桌面资源完整。".to_owned()
            }
            #[cfg(target_os = "macos")]
            {
                "无法创建桌面窗口；请确认 macOS WebKit 运行环境正常，且桌面资源完整。".to_owned()
            }
            #[cfg(all(not(windows), not(target_os = "macos")))]
            {
                "无法创建桌面窗口；请确认已安装 WebKitGTK / GTK Runtime，且桌面资源完整。".to_owned()
            }
        })?;
    app.run(move |handle, event| match event {
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen {
            has_visible_windows,
            ..
        } => {
            if !has_visible_windows
                && !closing.is_exiting()
                && let Some(window) = handle.get_webview_window("main")
            {
                tray::show_main_window(&window);
            }
        }
        tauri::RunEvent::ExitRequested { api, .. } => {
            if !closing.may_exit() {
                api.prevent_exit();
                closing.perform_clean_quit(handle);
            }
        }
        tauri::RunEvent::Exit => {
            if let Some(keep_awake) = handle.try_state::<Arc<keep_awake::KeepAwakeController>>() {
                keep_awake.release();
            }
            if let Some(tray) = handle.try_state::<Arc<tray::TrayController>>() {
                tray.cleanup();
            }
            if let Some(tracker) = handle.try_state::<Arc<window_state::WindowStateTracker>>() {
                tracker.flush();
            }
        }
        _ => {}
    });
    Ok(())
}

pub(crate) fn is_local_tauri_url(url: &Url) -> bool {
    url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && (url.scheme() == "tauri" && url.host_str() == Some("localhost")
            || matches!(url.scheme(), "http" | "https")
                && url.host_str() == Some("tauri.localhost"))
}

#[cfg(any(windows, test))]
pub(crate) fn local_app_url() -> Url {
    #[cfg(windows)]
    {
        Url::parse("http://tauri.localhost/index.html").expect("static local app URL")
    }
    #[cfg(not(windows))]
    {
        Url::parse("tauri://localhost/index.html").expect("static local app URL")
    }
}

fn fragment_has_token(fragment: &str) -> bool {
    fragment.split('&').any(|part| {
        let candidate = part.rsplit_once('?').map_or(part, |(_, after)| after);
        candidate
            .split_once('=')
            .is_some_and(|(key, _)| key.eq_ignore_ascii_case("token"))
    })
}

pub(crate) fn external_link(url: &Url, active_api_origin: Option<&str>) -> bool {
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || is_local_tauri_url(url)
    {
        return false;
    }
    if let Some(active) = active_api_origin
        && !active.is_empty()
        && url
            .origin()
            .ascii_serialization()
            .eq_ignore_ascii_case(active)
    {
        return false;
    }
    url.fragment().is_none_or(|frag| !fragment_has_token(frag))
}

fn clean_native_window_title(title: &str) -> String {
    title.replacen(
        &format!("PrismLab {}", env!("CARGO_PKG_VERSION")),
        "PrismLab",
        1,
    )
}

fn is_regular_non_reparse_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_file() && !connection::is_symlink_or_reparse(&metadata))
}

fn is_regular_non_reparse_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_dir() && !connection::is_symlink_or_reparse(&metadata))
}

pub(crate) fn find_assets_in(binary_dir: &Path, resources: &Path) -> Result<lifecycle::Assets> {
    const MISSING_ASSETS: &str =
        "桌面服务或 Web 资源缺失，请先运行 npm --prefix desktop run prepare:app。";
    let suffix = std::env::consts::EXE_SUFFIX;
    let backend = binary_dir.join(format!("prismlab-web{suffix}"));
    let bridge = binary_dir.join(format!("prismlab-bridge{suffix}"));
    let web = resources.join("web");
    let web_index = web.join("index.html");
    if !is_regular_non_reparse_file(&backend)
        || !is_regular_non_reparse_file(&bridge)
        || !is_regular_non_reparse_dir(&web)
        || !is_regular_non_reparse_file(&web_index)
    {
        return Err(MISSING_ASSETS.into());
    }
    let canon_bin = std::fs::canonicalize(binary_dir).map_err(|_| MISSING_ASSETS.to_owned())?;
    let canon_res = std::fs::canonicalize(resources).map_err(|_| MISSING_ASSETS.to_owned())?;
    let canon_backend = std::fs::canonicalize(&backend).map_err(|_| MISSING_ASSETS.to_owned())?;
    let canon_bridge = std::fs::canonicalize(&bridge).map_err(|_| MISSING_ASSETS.to_owned())?;
    let canon_web = std::fs::canonicalize(&web).map_err(|_| MISSING_ASSETS.to_owned())?;
    let canon_web_index =
        std::fs::canonicalize(&web_index).map_err(|_| MISSING_ASSETS.to_owned())?;
    if !canon_backend.starts_with(&canon_bin)
        || !canon_bridge.starts_with(&canon_bin)
        || !canon_web.starts_with(&canon_res)
        || !canon_web_index.starts_with(&canon_web)
    {
        return Err(MISSING_ASSETS.into());
    }
    Ok(lifecycle::Assets { backend, web })
}

fn find_assets(resources: PathBuf) -> Result<lifecycle::Assets> {
    let binary_dir = std::env::current_exe()
        .ok()
        .and_then(|v| v.parent().map(ToOwned::to_owned))
        .ok_or("无法定位桌面程序目录。")?;
    find_assets_in(&binary_dir, &resources)
}
