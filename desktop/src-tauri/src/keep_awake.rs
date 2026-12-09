//! Opt-in keep-awake controller (default `Off`).
//!
//! All platforms share a single dedicated lightweight worker thread parked on a `(Mutex, Condvar)`
//! with grace-period debouncing:
//!
//! - **Windows**: calls Win32 `SetThreadExecutionState` directly
//!   (`ES_CONTINUOUS | ES_SYSTEM_REQUIRED` while active, `ES_CONTINUOUS` when inactive or shutting
//!   down). Because `SetThreadExecutionState` is scoped to the calling thread, running every call
//!   on one reusable worker thread guarantees reliable acquire/release with zero child processes
//!   and sub-microsecond transitions. Only that single FFI wrapper relaxes `unsafe_code = "deny"`.
//! - **macOS**: spawns `/usr/bin/caffeinate -i -w <pid>` bound to the desktop process PID while
//!   active (preventing idle system sleep and exiting automatically if the parent exits) and
//!   terminates/reaps the child when inactive or shutting down, with zero `unsafe` code.
//! - **Other platforms**: reports unavailable (`is_available() == false`) and performs no action.

use std::{
    fmt,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const AUTO_RELEASE_GRACE: Duration = Duration::from_secs(8);

type ApplyFn = Arc<dyn Fn(bool) -> bool + Send + Sync>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KeepAwakeMode {
    #[default]
    Off,
    Auto,
    On,
}

impl KeepAwakeMode {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("on" | "always") => Self::On,
            Some("auto" | "active") => Self::Auto,
            _ => Self::Off,
        }
    }
}

#[derive(Default)]
struct State {
    desired_active: bool,
    release_at: Option<Instant>,
    applied_active: bool,
    transitioning: bool,
    stopped: bool,
    worker_running: bool,
}

struct Shared {
    available: AtomicBool,
    state: Mutex<State>,
    notify: Condvar,
    applied_changed: Condvar,
    grace: Duration,
    apply: ApplyFn,
}

pub struct KeepAwakeController {
    shared: Arc<Shared>,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
}

impl fmt::Debug for KeepAwakeController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeepAwakeController")
            .field("available", &self.shared.available.load(Ordering::SeqCst))
            .finish_non_exhaustive()
    }
}

impl Default for KeepAwakeController {
    fn default() -> Self {
        Self::new()
    }
}

impl KeepAwakeController {
    pub fn new() -> Self {
        #[cfg(windows)]
        {
            Self::with_config(
                true,
                AUTO_RELEASE_GRACE,
                Arc::new(set_thread_execution_state),
            )
        }
        #[cfg(target_os = "macos")]
        {
            Self::with_config(
                true,
                AUTO_RELEASE_GRACE,
                Arc::new(macos_caffeinate_assertion()),
            )
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            Self::with_config(
                false,
                AUTO_RELEASE_GRACE,
                Arc::new(set_thread_execution_state),
            )
        }
    }

    fn with_config(available: bool, grace: Duration, apply: ApplyFn) -> Self {
        Self {
            shared: Arc::new(Shared {
                available: AtomicBool::new(available),
                state: Mutex::new(State::default()),
                notify: Condvar::new(),
                applied_changed: Condvar::new(),
                grace,
                apply,
            }),
            worker: Mutex::new(None),
        }
    }

    pub fn is_available(&self) -> bool {
        self.shared.available.load(Ordering::SeqCst)
    }

    pub fn update(&self, mode: KeepAwakeMode, active_agents: u32) {
        let should_hold =
            mode == KeepAwakeMode::On || (mode == KeepAwakeMode::Auto && active_agents > 0);

        let need_spawn = {
            let Ok(mut state) = self.shared.state.lock() else {
                return;
            };
            if state.stopped {
                return;
            }

            if !should_hold {
                if mode == KeepAwakeMode::Auto && (state.desired_active || state.applied_active) {
                    let was_none = state.release_at.is_none();
                    let deadline = *state
                        .release_at
                        .get_or_insert_with(|| Instant::now() + self.shared.grace);
                    if Instant::now() >= deadline {
                        state.desired_active = false;
                        state.release_at = None;
                        self.shared.notify.notify_one();
                    } else if was_none {
                        self.shared.notify.notify_one();
                    }
                    return;
                }
                let changed = state.desired_active || state.release_at.is_some();
                state.desired_active = false;
                state.release_at = None;
                if changed {
                    self.shared.notify.notify_one();
                }
                return;
            }

            if !self.shared.available.load(Ordering::SeqCst) {
                return;
            }

            let changed = !state.desired_active || state.release_at.is_some();
            state.desired_active = true;
            state.release_at = None;
            let need_spawn = !state.worker_running;
            if changed && !need_spawn {
                self.shared.notify.notify_one();
            }
            need_spawn
        };

        if need_spawn {
            self.ensure_worker_started();
        }
    }

    pub fn stop(&self) {
        if let Ok(mut state) = self.shared.state.lock() {
            state.stopped = true;
            state.desired_active = false;
            state.release_at = None;
            self.shared.notify.notify_all();
        }
        let handle = self.worker.lock().ok().and_then(|mut slot| slot.take());
        if let Some(handle) = handle {
            let _ = handle.join();
            return;
        }
        if let Ok(mut state) = self.shared.state.lock() {
            while state.worker_running {
                let Ok(guard) = self.shared.applied_changed.wait(state) else {
                    return;
                };
                state = guard;
            }
        }
    }

    pub fn release(&self) {
        let Ok(mut state) = self.shared.state.lock() else {
            return;
        };
        state.desired_active = false;
        state.release_at = None;
        self.shared.notify.notify_one();
        while (state.applied_active || state.transitioning)
            && state.worker_running
            && !state.desired_active
        {
            let Ok(guard) = self.shared.applied_changed.wait(state) else {
                return;
            };
            state = guard;
        }
    }

    fn ensure_worker_started(&self) {
        let Ok(mut slot) = self.worker.lock() else {
            return;
        };
        if slot.is_some() {
            self.shared.notify.notify_one();
            return;
        }
        {
            let Ok(mut state) = self.shared.state.lock() else {
                return;
            };
            if state.stopped || !state.desired_active {
                return;
            }
            state.worker_running = true;
        }
        let shared = Arc::clone(&self.shared);
        match thread::Builder::new()
            .name("prismlab-keep-awake".into())
            .spawn(move || worker_loop(shared))
        {
            Ok(handle) => {
                *slot = Some(handle);
            }
            Err(_) => {
                if let Ok(mut state) = self.shared.state.lock() {
                    state.worker_running = false;
                    state.desired_active = false;
                    state.release_at = None;
                }
                self.shared.available.store(false, Ordering::SeqCst);
                self.shared.applied_changed.notify_all();
            }
        }
    }
}

impl Drop for KeepAwakeController {
    fn drop(&mut self) {
        self.stop();
    }
}

struct WorkerExitGuard {
    shared: Arc<Shared>,
    currently_active: bool,
}

impl Drop for WorkerExitGuard {
    fn drop(&mut self) {
        if self.currently_active {
            let _ = (self.shared.apply)(false);
            self.currently_active = false;
        }
        if let Ok(mut state) = self.shared.state.lock() {
            state.applied_active = false;
            state.transitioning = false;
            state.worker_running = false;
            self.shared.applied_changed.notify_all();
        }
    }
}

fn worker_loop(shared: Arc<Shared>) {
    let mut guard = WorkerExitGuard {
        shared: Arc::clone(&shared),
        currently_active: false,
    };

    loop {
        let target: Option<bool> = {
            let Ok(mut state) = shared.state.lock() else {
                break;
            };
            loop {
                if state.stopped {
                    break None;
                }
                if let Some(deadline) = state.release_at
                    && Instant::now() >= deadline
                {
                    state.desired_active = false;
                    state.release_at = None;
                }
                if state.desired_active != guard.currently_active {
                    state.transitioning = true;
                    break Some(state.desired_active);
                }
                if let Some(deadline) = state.release_at {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        continue;
                    }
                    let Ok((next, _)) = shared.notify.wait_timeout(state, remaining) else {
                        break None;
                    };
                    state = next;
                } else {
                    let Ok(next) = shared.notify.wait(state) else {
                        break None;
                    };
                    state = next;
                }
            }
        };

        match target {
            Some(true) => {
                if (shared.apply)(true) {
                    guard.currently_active = true;
                    if let Ok(mut state) = shared.state.lock() {
                        state.applied_active = true;
                        state.transitioning = false;
                        shared.applied_changed.notify_all();
                    }
                } else {
                    shared.available.store(false, Ordering::SeqCst);
                    if let Ok(mut state) = shared.state.lock() {
                        state.desired_active = false;
                        state.release_at = None;
                        state.applied_active = false;
                        state.transitioning = false;
                        shared.applied_changed.notify_all();
                    }
                }
            }
            Some(false) => {
                let _ = (shared.apply)(false);
                guard.currently_active = false;
                if let Ok(mut state) = shared.state.lock() {
                    state.applied_active = false;
                    state.transitioning = false;
                    shared.applied_changed.notify_all();
                }
            }
            None => break,
        }
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn set_thread_execution_state(active: bool) -> bool {
    use windows::Win32::System::Power::{
        ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };

    let flags = if active {
        ES_CONTINUOUS | ES_SYSTEM_REQUIRED
    } else {
        ES_CONTINUOUS
    };
    // SAFETY: `SetThreadExecutionState` is a per-thread Win32 power-management API taking a
    // bitmask value and returning the previous state (or 0 on failure). This helper is invoked
    // exclusively from `KeepAwakeController`'s single dedicated worker thread.
    unsafe { SetThreadExecutionState(flags) }.0 != 0
}

#[cfg(target_os = "macos")]
fn macos_caffeinate_assertion() -> impl Fn(bool) -> bool + Send + Sync + 'static {
    use std::process::{Child, Command, Stdio};

    let assertion = Arc::new(Mutex::new(None::<Child>));
    move |active| {
        let Ok(mut current) = assertion.lock() else {
            return false;
        };
        if active {
            if let Some(child) = current.as_mut() {
                match child.try_wait() {
                    Ok(None) => return true,
                    Ok(Some(_)) | Err(_) => {
                        current.take();
                    }
                }
            }
            let parent = std::process::id().to_string();
            let Ok(mut child) = Command::new("/usr/bin/caffeinate")
                .args(["-i", "-w", &parent])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            else {
                return false;
            };
            match child.try_wait() {
                Ok(None) => {
                    *current = Some(child);
                    true
                }
                Ok(Some(_)) | Err(_) => false,
            }
        } else if let Some(mut child) = current.take() {
            let _ = child.kill();
            child.wait().is_ok()
        } else {
            true
        }
    }
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn set_thread_execution_state(_active: bool) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{Arc, Condvar, Mutex},
        thread,
        time::{Duration, Instant},
    };

    use super::{KeepAwakeController, KeepAwakeMode};

    #[derive(Default)]
    struct RecordedCalls {
        events: Mutex<Vec<(bool, thread::ThreadId)>>,
        changed: Condvar,
    }

    impl RecordedCalls {
        fn wait_for_len(
            &self,
            expected: usize,
            timeout: Duration,
        ) -> Vec<(bool, thread::ThreadId)> {
            let deadline = Instant::now() + timeout;
            let mut events = self.events.lock().unwrap();
            while events.len() < expected {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let (next, _) = self.changed.wait_timeout(events, remaining).unwrap();
                events = next;
            }
            events.clone()
        }
    }

    fn test_controller(
        grace: Duration,
        succeed: bool,
    ) -> (KeepAwakeController, Arc<RecordedCalls>) {
        let log = Arc::new(RecordedCalls::default());
        let writer = Arc::clone(&log);
        let controller = KeepAwakeController::with_config(
            true,
            grace,
            Arc::new(move |active| {
                let mut events = writer.events.lock().unwrap();
                events.push((active, thread::current().id()));
                writer.changed.notify_all();
                succeed
            }),
        );
        (controller, log)
    }

    #[test]
    fn mode_parsing_defaults_to_off() {
        assert_eq!(KeepAwakeMode::parse(None), KeepAwakeMode::Off);
        assert_eq!(KeepAwakeMode::parse(Some("")), KeepAwakeMode::Off);
        assert_eq!(KeepAwakeMode::parse(Some("off")), KeepAwakeMode::Off);
        assert_eq!(KeepAwakeMode::parse(Some(" on ")), KeepAwakeMode::On);
        assert_eq!(KeepAwakeMode::parse(Some("always")), KeepAwakeMode::On);
        assert_eq!(KeepAwakeMode::parse(Some("auto")), KeepAwakeMode::Auto);
        assert_eq!(KeepAwakeMode::parse(Some(" active ")), KeepAwakeMode::Auto);
    }

    #[test]
    fn on_and_off_toggle_on_single_worker_thread_without_duplicates() {
        let (controller, log) = test_controller(Duration::from_millis(40), true);
        assert!(controller.is_available());

        // Off never spawns or calls the native backend.
        controller.update(KeepAwakeMode::Off, 0);
        controller.update(KeepAwakeMode::Auto, 0);
        assert!(log.events.lock().unwrap().is_empty());

        // On activates once even across repeated updates.
        controller.update(KeepAwakeMode::On, 0);
        controller.update(KeepAwakeMode::On, 0);
        let events = log.wait_for_len(1, Duration::from_secs(2));
        assert_eq!(events.len(), 1);
        assert!(events[0].0);
        let worker_tid = events[0].1;
        assert_ne!(worker_tid, thread::current().id());

        // Off releases immediately on the same worker thread.
        controller.update(KeepAwakeMode::Off, 0);
        let events = log.wait_for_len(2, Duration::from_secs(2));
        assert_eq!(events.len(), 2);
        assert!(!events[1].0);
        assert_eq!(events[1].1, worker_tid);

        // Re-activating reuses the exact same worker thread.
        controller.update(KeepAwakeMode::On, 0);
        let events = log.wait_for_len(3, Duration::from_secs(2));
        assert_eq!(events.len(), 3);
        assert!(events[2].0);
        assert_eq!(events[2].1, worker_tid);

        // release() synchronously deactivates before returning.
        controller.release();
        let events = log.events.lock().unwrap().clone();
        assert_eq!(events.len(), 4);
        assert!(!events[3].0);
        assert_eq!(events[3].1, worker_tid);

        controller.stop();
        // Updates after stop() are ignored.
        controller.update(KeepAwakeMode::On, 1);
        thread::sleep(Duration::from_millis(20));
        assert_eq!(log.events.lock().unwrap().len(), 4);
    }

    #[test]
    fn auto_mode_honors_grace_period_and_cancels_on_reentry() {
        let (controller, log) = test_controller(Duration::from_millis(120), true);

        controller.update(KeepAwakeMode::Auto, 2);
        let events = log.wait_for_len(1, Duration::from_secs(2));
        assert_eq!(events.len(), 1);
        assert!(events[0].0);

        // Dropping to zero agents keeps awake during the grace window.
        controller.update(KeepAwakeMode::Auto, 0);
        thread::sleep(Duration::from_millis(35));
        assert_eq!(log.events.lock().unwrap().len(), 1);

        // Resuming activity before grace expires cancels release with zero flap.
        controller.update(KeepAwakeMode::Auto, 1);
        thread::sleep(Duration::from_millis(130));
        assert_eq!(log.events.lock().unwrap().len(), 1);

        // Going idle again releases automatically after the grace window without further polls.
        controller.update(KeepAwakeMode::Auto, 0);
        let events = log.wait_for_len(2, Duration::from_secs(2));
        assert_eq!(events.len(), 2);
        assert!(!events[1].0);
    }

    #[test]
    fn drop_releases_active_guard_and_joins_worker() {
        let (controller, log) = test_controller(Duration::from_secs(60), true);
        controller.update(KeepAwakeMode::On, 0);
        let events = log.wait_for_len(1, Duration::from_secs(2));
        assert_eq!(events.len(), 1);
        assert!(events[0].0);

        drop(controller);
        let events = log.events.lock().unwrap().clone();
        assert_eq!(events.len(), 2);
        assert!(!events[1].0);
    }

    #[test]
    fn backend_failure_marks_controller_unavailable() {
        let (controller, log) = test_controller(Duration::from_millis(20), false);
        controller.update(KeepAwakeMode::On, 0);
        let events = log.wait_for_len(1, Duration::from_secs(2));
        assert_eq!(events.len(), 1);
        controller.release();
        assert!(!controller.is_available());
    }
}
