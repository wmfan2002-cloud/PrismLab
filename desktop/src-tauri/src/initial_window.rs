//! Single first-reveal gate. Hidden restoration never calls maximize/show.
//! Normally React calls `desktop_app_ready`; a bounded fallback timer reveals the
//! window if the frontend fails to boot before `READY_TIMEOUT`.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use tauri::Manager;

pub const READY_TIMEOUT: Duration = Duration::from_millis(1800);
const FALLBACK_STEP: Duration = Duration::from_millis(50);

#[derive(Debug, Default)]
pub struct InitialWindow {
    pub should_maximize: AtomicBool,
    pub revealed: AtomicBool,
}

pub fn schedule_reveal_fallback(
    window: tauri::WebviewWindow,
    initial: Arc<InitialWindow>,
    exiting: Arc<AtomicBool>,
) {
    if initial.revealed.load(Ordering::SeqCst) || exiting.load(Ordering::SeqCst) {
        return;
    }
    thread::spawn(move || {
        let deadline = Instant::now() + READY_TIMEOUT;
        while Instant::now() < deadline {
            if initial.revealed.load(Ordering::SeqCst) || exiting.load(Ordering::SeqCst) {
                return;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            thread::sleep(remaining.min(FALLBACK_STEP));
        }
        if initial.revealed.load(Ordering::SeqCst) || exiting.load(Ordering::SeqCst) {
            return;
        }
        let handle = window.app_handle().clone();
        let _ = handle.run_on_main_thread(move || {
            crate::reveal_initial_window(&window, &initial, &exiting);
        });
    });
}
