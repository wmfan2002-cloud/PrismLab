//! Native close controller: event-driven Web prompt via `desktop:close-requested`
//! with `desktop_ack_close` / `desktop_respond_close`, bounded 1500ms `rfd` fallback
//! timer, immediate hide on quit, and silent lifecycle-owned shutdown.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use serde::Serialize;
use tauri::Manager;

use crate::{
    close_behavior::{CloseBehavior, CloseBehaviorStore},
    closing::{
        BridgeReply, CloseAction, CloseAttempt, CloseContext, CloseDecision, ClosePhase,
        CloseRequest, GenerationStamp, Ownership,
    },
    config::fresh_id,
    connection::Connection,
    ipc::{PrefsChangedPayload, emit_to_local_main},
    lifecycle::{ConnectionMode, Control},
};

pub const ACK_TIMEOUT: Duration = Duration::from_millis(1500);

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct CloseCancelledPayload {
    request_id: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecisionSource {
    WebPrompt,
    NativeFallback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ResolvedDecision {
    decision: CloseDecision,
    source: DecisionSource,
}

pub fn decision_allowed_for_page(source: DecisionSource, page_valid: bool) -> bool {
    match source {
        DecisionSource::WebPrompt => page_valid,
        DecisionSource::NativeFallback => true,
    }
}

#[derive(Debug)]
struct ActiveAttempt {
    attempt: CloseAttempt,
    started_at: Instant,
    cancel_timer: Option<mpsc::Sender<()>>,
}

impl ActiveAttempt {
    fn cancel_timeout(&mut self) {
        if let Some(tx) = self.cancel_timer.take() {
            let _ = tx.send(());
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RequestPlan {
    Ignore,
    QuitWithoutContext,
    AskWeb {
        generation: GenerationStamp,
        request: CloseRequest,
    },
    EscapeToFallback {
        generation: GenerationStamp,
        request: CloseRequest,
        cancel_previous: Option<String>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DecisionGate {
    Execute,
    Reject,
}

#[derive(Debug, Default)]
struct State {
    context: Option<CloseContext>,
    attempt: Option<ActiveAttempt>,
    origin: Option<String>,
    mode: Option<ConnectionMode>,
    connection_generation: u64,
    document_generation: u64,
    smoke: bool,
}

#[derive(Debug)]
pub struct WindowClose {
    state: Mutex<State>,
    active_agents: AtomicU32,
    controls: mpsc::Sender<Control>,
    pub intent: Arc<AtomicBool>,
    exiting: Arc<AtomicBool>,
    exit_ready: AtomicBool,
    pending_choice: Arc<Mutex<Option<String>>>,
}

impl WindowClose {
    pub fn new(
        controls: mpsc::Sender<Control>,
        exiting: Arc<AtomicBool>,
        pending_choice: Arc<Mutex<Option<String>>>,
    ) -> Self {
        Self {
            state: Mutex::new(State::default()),
            active_agents: AtomicU32::new(0),
            controls,
            intent: Arc::new(AtomicBool::new(false)),
            exiting,
            exit_ready: AtomicBool::new(false),
            pending_choice,
        }
    }

    pub fn is_exiting(&self) -> bool {
        self.exiting.load(Ordering::SeqCst)
    }

    pub fn may_exit(&self) -> bool {
        self.exit_ready.load(Ordering::SeqCst)
    }

    pub fn set_smoke(&self, smoke: bool) {
        if let Ok(mut state) = self.state.lock() {
            state.smoke = smoke;
        }
    }

    pub fn set_active_agents(&self, count: u32) {
        self.active_agents.store(count, Ordering::SeqCst);
    }

    pub fn active_agents(&self) -> u32 {
        self.active_agents.load(Ordering::SeqCst)
    }

    pub fn connected(&self, connection: &Connection, mode: ConnectionMode) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if self.is_exiting() {
            return false;
        }
        if let Some(mut old) = state.attempt.take() {
            old.cancel_timeout();
        }
        state.connection_generation += 1;
        state.context = Some(CloseContext {
            generation: GenerationStamp {
                connection_generation: state.connection_generation,
                document_generation: state.document_generation,
            },
            service_id: connection.service_id.clone(),
            ownership: if mode == ConnectionMode::Owned {
                Ownership::Owned
            } else {
                Ownership::Attached
            },
        });
        state.origin = Some(connection.origin());
        state.mode = Some(mode);
        true
    }

    pub fn document_changed(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.document_generation += 1;
            let generation = state.document_generation;
            if let Some(context) = &mut state.context {
                context.generation.document_generation = generation;
            }
            if let Some(mut old) = state.attempt.take() {
                old.cancel_timeout();
            }
        }
    }

    pub fn retains_workbench(&self) -> bool {
        self.state
            .lock()
            .is_ok_and(|state| state.origin.is_some() && !state.smoke)
    }

    pub fn status_title(&self, message: &str) -> Option<String> {
        self.state
            .lock()
            .ok()?
            .mode
            .map(|mode| status_window_title(mode, message))
    }

    pub fn service_ended(&self, service_id: &str, _code: i32) -> bool {
        self.state.lock().is_ok_and(|state| {
            state
                .context
                .as_ref()
                .is_some_and(|c| c.service_id == service_id)
        })
    }

    pub fn cancel_prompt(&self, app: &tauri::AppHandle) {
        let cancelled = self.state.lock().ok().and_then(|mut state| {
            let mut active = state.attempt.take()?;
            active.cancel_timeout();
            Some(active.attempt.request.request_id)
        });
        if let Some(request_id) = cancelled
            && let Some(window) = app.get_webview_window("main")
        {
            emit_to_local_main(
                &window,
                "desktop:close-cancelled",
                &CloseCancelledPayload { request_id },
            );
        }
    }

    pub(crate) fn begin_request_at(
        &self,
        now: Instant,
        active_agents: u32,
        tray_available: bool,
    ) -> RequestPlan {
        let Ok(mut state) = self.state.lock() else {
            return RequestPlan::Ignore;
        };
        if self.is_exiting() {
            return RequestPlan::Ignore;
        }
        let Some(context) = state.context.clone() else {
            return RequestPlan::QuitWithoutContext;
        };

        let mut cancel_previous = None;
        let escape_to_fallback = if let Some(active) = state.attempt.as_mut() {
            if matches!(
                active.attempt.phase,
                ClosePhase::AwaitingReply | ClosePhase::Presented
            ) && now.saturating_duration_since(active.started_at) >= ACK_TIMEOUT
            {
                active.cancel_timeout();
                cancel_previous = Some(active.attempt.request.request_id.clone());
                true
            } else {
                return RequestPlan::Ignore;
            }
        } else {
            false
        };

        let Ok(request_id) = fresh_id() else {
            if escape_to_fallback {
                state.attempt = None;
            }
            return RequestPlan::Ignore;
        };
        let request = CloseRequest {
            request_id,
            ownership: context.ownership,
            active_agents,
            tray_available,
        };
        let phase = if escape_to_fallback {
            ClosePhase::Fallback
        } else {
            ClosePhase::AwaitingReply
        };
        state.attempt = Some(ActiveAttempt {
            attempt: CloseAttempt {
                generation: context.generation,
                request: request.clone(),
                phase,
            },
            started_at: now,
            cancel_timer: None,
        });

        if escape_to_fallback {
            RequestPlan::EscapeToFallback {
                generation: context.generation,
                request,
                cancel_previous,
            }
        } else {
            RequestPlan::AskWeb {
                generation: context.generation,
                request,
            }
        }
    }

    pub fn request(self: &Arc<Self>, app: &tauri::AppHandle) {
        if self.is_exiting() {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.hide();
            }
            return;
        }
        let tray = app.try_state::<Arc<crate::tray::TrayController>>();
        let available = tray.as_ref().is_some_and(|tray| tray.is_available());
        let behavior = app
            .try_state::<Arc<CloseBehaviorStore>>()
            .map_or(CloseBehavior::Ask, |store| store.snapshot().behavior);
        let action = close_route(self.retains_workbench(), available, behavior);
        match action {
            CloseRoute::Quit => {
                self.perform_clean_quit(app);
                return;
            }
            CloseRoute::Tray => {
                if let (Some(tray), Some(window)) = (tray, app.get_webview_window("main")) {
                    tray.hide_to_tray(&window);
                }
                return;
            }
            CloseRoute::Ask => {}
        }

        let active_agents = self.active_agents();
        match self.begin_request_at(Instant::now(), active_agents, available) {
            RequestPlan::Ignore => {}
            RequestPlan::QuitWithoutContext => self.perform_clean_quit(app),
            RequestPlan::AskWeb {
                generation,
                request,
            } => {
                let Some(window) = app.get_webview_window("main") else {
                    self.clear_attempt(generation, &request.request_id);
                    return;
                };
                crate::tray::show_main_window(&window);
                if !is_valid_local_window(&window) {
                    let this = self.clone();
                    let app = app.clone();
                    thread::spawn(move || {
                        this.run_invalid_page_fallback(&app, &window, generation, &request)
                    });
                    return;
                }
                let (cancel_tx, cancel_rx) = mpsc::channel();
                if !self.attach_timer(generation, &request.request_id, cancel_tx) {
                    return;
                }
                emit_to_local_main(&window, "desktop:close-requested", &request);
                let this = self.clone();
                let app = app.clone();
                thread::spawn(move || {
                    match cancel_rx.recv_timeout(ACK_TIMEOUT) {
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    if !this.enter_timeout_fallback(generation, &request.request_id) {
                        return;
                    }
                    if let Some(window) = app.get_webview_window("main") {
                        emit_to_local_main(
                            &window,
                            "desktop:close-cancelled",
                            &CloseCancelledPayload {
                                request_id: request.request_id.clone(),
                            },
                        );
                        let decision = fallback(&window, &request);
                        this.resolve(
                            &app,
                            generation,
                            &request,
                            ResolvedDecision {
                                decision,
                                source: DecisionSource::NativeFallback,
                            },
                        );
                    } else {
                        this.clear_attempt(generation, &request.request_id);
                    }
                });
            }
            RequestPlan::EscapeToFallback {
                generation,
                request,
                cancel_previous,
            } => {
                if let Some(window) = app.get_webview_window("main") {
                    if let Some(old_id) = cancel_previous {
                        emit_to_local_main(
                            &window,
                            "desktop:close-cancelled",
                            &CloseCancelledPayload { request_id: old_id },
                        );
                    }
                    crate::tray::show_main_window(&window);
                }
                let this = self.clone();
                let app = app.clone();
                thread::spawn(move || this.run_fallback(&app, generation, &request));
            }
        }
    }

    pub fn ack_close(&self, request_id: &str) -> bool {
        if self.is_exiting() {
            return false;
        }
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let Some(generation) = state.context.as_ref().map(|ctx| ctx.generation) else {
            return false;
        };
        let Some(active) = state.attempt.as_mut() else {
            return false;
        };
        if !active.attempt.matches(generation, request_id)
            || matches!(
                active.attempt.phase,
                ClosePhase::Fallback | ClosePhase::Decided
            )
        {
            return false;
        }
        active.attempt.observe(BridgeReply::Acknowledged);
        active.cancel_timeout();
        true
    }

    pub fn respond_close(
        self: &Arc<Self>,
        app: &tauri::AppHandle,
        request_id: &str,
        decision: CloseDecision,
    ) -> bool {
        if self.is_exiting() {
            return false;
        }
        let accepted = {
            let Ok(mut state) = self.state.lock() else {
                return false;
            };
            let Some(generation) = state.context.as_ref().map(|ctx| ctx.generation) else {
                return false;
            };
            let Some(active) = state.attempt.as_mut() else {
                return false;
            };
            if !active.attempt.matches(generation, request_id) {
                return false;
            }
            let Some(decided) = active.attempt.observe(BridgeReply::Decided(decision)) else {
                return false;
            };
            active.cancel_timeout();
            Some((generation, active.attempt.request.clone(), decided))
        };
        let Some((generation, request, decided)) = accepted else {
            return false;
        };
        self.resolve(
            app,
            generation,
            &request,
            ResolvedDecision {
                decision: decided,
                source: DecisionSource::WebPrompt,
            },
        );
        true
    }

    fn attach_timer(
        &self,
        generation: GenerationStamp,
        request_id: &str,
        cancel_timer: mpsc::Sender<()>,
    ) -> bool {
        if self.is_exiting() {
            return false;
        }
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if let Some(active) = state.attempt.as_mut()
            && active.attempt.matches(generation, request_id)
            && active.attempt.phase == ClosePhase::AwaitingReply
        {
            active.cancel_timer = Some(cancel_timer);
            true
        } else {
            false
        }
    }

    fn enter_timeout_fallback(&self, generation: GenerationStamp, request_id: &str) -> bool {
        if self.is_exiting() {
            return false;
        }
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        state.attempt.as_mut().is_some_and(|active| {
            active.attempt.matches(generation, request_id) && active.attempt.ack_timeout()
        })
    }

    fn current(&self, generation: GenerationStamp, request_id: &str) -> bool {
        !self.is_exiting()
            && self.state.lock().is_ok_and(|state| {
                state
                    .attempt
                    .as_ref()
                    .is_some_and(|active| active.attempt.matches(generation, request_id))
            })
    }

    pub(crate) fn enter_fallback(&self, generation: GenerationStamp, request_id: &str) -> bool {
        if self.is_exiting() {
            return false;
        }
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let Some(active) = state.attempt.as_mut() else {
            return false;
        };
        if !active.attempt.matches(generation, request_id)
            || matches!(
                active.attempt.phase,
                ClosePhase::Fallback | ClosePhase::Decided
            )
        {
            return false;
        }
        active.cancel_timeout();
        active.attempt.phase = ClosePhase::Fallback;
        true
    }

    #[cfg(test)]
    pub(crate) fn observe_reply(
        &self,
        generation: GenerationStamp,
        request_id: &str,
        reply: BridgeReply,
    ) -> Option<CloseDecision> {
        self.state.lock().ok().and_then(|mut state| {
            state
                .attempt
                .as_mut()
                .filter(|active| active.attempt.matches(generation, request_id))
                .and_then(|active| active.attempt.observe(reply))
        })
    }

    pub(crate) fn consume_decision(
        &self,
        generation: GenerationStamp,
        request_id: &str,
        source: DecisionSource,
        page_valid: bool,
    ) -> DecisionGate {
        if self.is_exiting() {
            return DecisionGate::Reject;
        }
        let Ok(mut state) = self.state.lock() else {
            return DecisionGate::Reject;
        };
        if !state
            .attempt
            .as_ref()
            .is_some_and(|active| active.attempt.matches(generation, request_id))
        {
            return DecisionGate::Reject;
        }
        if let Some(mut active) = state.attempt.take() {
            active.cancel_timeout();
        }
        if !decision_allowed_for_page(source, page_valid) {
            return DecisionGate::Reject;
        }
        DecisionGate::Execute
    }

    fn run_fallback(
        self: &Arc<Self>,
        app: &tauri::AppHandle,
        generation: GenerationStamp,
        request: &CloseRequest,
    ) {
        if !self.current(generation, &request.request_id) {
            return;
        }
        let Some(window) = app.get_webview_window("main") else {
            self.clear_attempt(generation, &request.request_id);
            return;
        };
        let decision = fallback(&window, request);
        self.resolve(
            app,
            generation,
            request,
            ResolvedDecision {
                decision,
                source: DecisionSource::NativeFallback,
            },
        );
    }

    fn run_invalid_page_fallback(
        self: &Arc<Self>,
        app: &tauri::AppHandle,
        window: &tauri::WebviewWindow,
        generation: GenerationStamp,
        request: &CloseRequest,
    ) {
        if !self.enter_fallback(generation, &request.request_id) {
            return;
        }
        let decision = fallback(window, request);
        self.resolve(
            app,
            generation,
            request,
            ResolvedDecision {
                decision,
                source: DecisionSource::NativeFallback,
            },
        );
    }

    fn clear_attempt(&self, generation: GenerationStamp, request_id: &str) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if !state
            .attempt
            .as_ref()
            .is_some_and(|active| active.attempt.matches(generation, request_id))
        {
            return false;
        }
        if let Some(mut active) = state.attempt.take() {
            active.cancel_timeout();
        }
        true
    }

    fn resolve(
        self: &Arc<Self>,
        app: &tauri::AppHandle,
        generation: GenerationStamp,
        request: &CloseRequest,
        resolved: ResolvedDecision,
    ) {
        let this = self.clone();
        let handle = app.clone();
        let request = request.clone();
        let request_id = request.request_id.clone();
        if app
            .run_on_main_thread(move || {
                this.apply_decision(&handle, generation, &request, resolved)
            })
            .is_err()
        {
            self.clear_attempt(generation, &request_id);
        }
    }

    fn apply_decision(
        &self,
        app: &tauri::AppHandle,
        generation: GenerationStamp,
        request: &CloseRequest,
        resolved: ResolvedDecision,
    ) {
        let Some(window) = app.get_webview_window("main") else {
            self.clear_attempt(generation, &request.request_id);
            return;
        };
        let page_valid = is_valid_local_window(&window);
        if self.consume_decision(generation, &request.request_id, resolved.source, page_valid)
            != DecisionGate::Execute
        {
            return;
        }
        if resolved.source == DecisionSource::NativeFallback && page_valid {
            emit_to_local_main(
                &window,
                "desktop:close-cancelled",
                &CloseCancelledPayload {
                    request_id: request.request_id.clone(),
                },
            );
        }
        if let Some(behavior) = resolved.decision.remembered_behavior()
            && let Some(store) = app.try_state::<Arc<CloseBehaviorStore>>()
        {
            match store.set(behavior) {
                Ok(()) => {
                    let snap = store.snapshot();
                    if page_valid {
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
                    if let Some(tray) = app.try_state::<Arc<crate::tray::TrayController>>() {
                        tray.sync_close_behavior(behavior);
                    }
                }
                Err(error) => {
                    eprintln!("PrismLab Desktop: could not save close preference: {error}")
                }
            }
        }
        match resolved.decision.action {
            CloseAction::Tray => {
                if let Some(tray) = app.try_state::<Arc<crate::tray::TrayController>>()
                    && tray.is_available()
                    && !self.is_exiting()
                {
                    tray.hide_to_tray(&window);
                } else {
                    self.perform_clean_quit(app);
                }
            }
            CloseAction::Quit => self.perform_clean_quit(app),
            CloseAction::Cancel => {}
        }
    }

    /// Mark exit before scheduling UI cleanup so queued ready/notification callbacks
    /// cannot reveal the window while shutdown is in progress.
    pub fn perform_clean_quit(&self, app: &tauri::AppHandle) {
        if self.exiting.swap(true, Ordering::SeqCst) {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.hide();
            }
            return;
        }
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.hide();
        }
        let attached = self.state.lock().is_ok_and(|mut state| {
            if let Some(mut active) = state.attempt.take() {
                active.cancel_timeout();
            }
            state.mode.is_some_and(|mode| mode != ConnectionMode::Owned)
        });
        if let Ok(mut pending) = self.pending_choice.lock() {
            *pending = None;
        }
        let controls = self.controls.clone();
        let intent = self.intent.clone();
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            cleanup_before_exit(&handle);
            intent.store(true, Ordering::SeqCst);
            if controls.send(Control::ShutdownAndExit).is_err() || attached {
                // Attached services remain running; an ended supervisor has nothing to stop.
                if let Some(close) = handle.try_state::<Arc<WindowClose>>() {
                    close.finish_exit(&handle, 0);
                }
            }
        });
    }

    pub fn finish_exit(&self, app: &tauri::AppHandle, code: i32) {
        self.exiting.store(true, Ordering::SeqCst);
        if self.exit_ready.swap(true, Ordering::SeqCst) {
            return;
        }
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            cleanup_before_exit(&handle);
            handle.exit(code);
        });
    }

    pub fn bootstrap_exit(&self, app: &tauri::AppHandle, code: i32) {
        if self.is_exiting() || !self.retains_workbench() {
            self.finish_exit(app, code);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseRoute {
    Ask,
    Tray,
    Quit,
}

pub fn close_route(workbench: bool, tray: bool, behavior: CloseBehavior) -> CloseRoute {
    if !workbench || !tray {
        return CloseRoute::Quit;
    }
    match behavior {
        CloseBehavior::Ask => CloseRoute::Ask,
        CloseBehavior::Tray => CloseRoute::Tray,
        CloseBehavior::Quit => CloseRoute::Quit,
    }
}

fn cleanup_before_exit(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    if let Some(tray) = app.try_state::<Arc<crate::tray::TrayController>>() {
        tray.cleanup();
    }
    if let Some(awake) = app.try_state::<Arc<crate::keep_awake::KeepAwakeController>>() {
        awake.stop();
    }
    if let Some(tracker) = app.try_state::<Arc<crate::window_state::WindowStateTracker>>() {
        tracker.flush();
    }
}

fn is_valid_local_window(window: &tauri::WebviewWindow) -> bool {
    window.label() == "main"
        && window
            .url()
            .is_ok_and(|url| crate::is_local_tauri_url(&url))
}

pub fn status_window_title(mode: ConnectionMode, message: &str) -> String {
    let base = if mode == ConnectionMode::ExistingUnverified {
        mode.window_title()
    } else {
        ConnectionMode::Owned.window_title()
    };
    format!("{base} — {message}")
}

pub fn establishes_workbench(already_retained: bool, navigation_accepted: bool) -> bool {
    already_retained || navigation_accepted
}

#[cfg(any(windows, target_os = "macos"))]
fn fallback(window: &tauri::WebviewWindow, request: &CloseRequest) -> CloseDecision {
    use rfd::{MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
    let description = if request.ownership == Ownership::Owned {
        "最小化到托盘后，后台助手继续运行。直接退出将停止本桌面启动的本地服务。"
    } else {
        "最小化到托盘后，可随时恢复窗口。直接退出只关闭桌面，外部服务继续运行。"
    };
    let dialog = MessageDialog::new();
    #[cfg(windows)]
    let dialog = dialog.set_parent(window);
    #[cfg(target_os = "macos")]
    let _ = window;
    let result = dialog
        .set_title("关闭 PrismLab")
        .set_description(description)
        .set_level(MessageLevel::Info)
        .set_buttons(MessageButtons::YesNoCancelCustom(
            "最小化到托盘".into(),
            "直接退出".into(),
            "取消".into(),
        ))
        .show();
    let action = match result {
        MessageDialogResult::Custom(label) if label == "最小化到托盘" => CloseAction::Tray,
        MessageDialogResult::Custom(label) if label == "直接退出" => CloseAction::Quit,
        _ => CloseAction::Cancel,
    };
    CloseDecision {
        action,
        remember: false,
    }
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn fallback(_window: &tauri::WebviewWindow, _request: &CloseRequest) -> CloseDecision {
    CloseDecision {
        action: CloseAction::Quit,
        remember: false,
    }
}
