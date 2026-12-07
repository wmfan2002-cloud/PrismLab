//! Persist and safely restore the main desktop window's position, size, DPI scale factor,
//! and maximized state.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tauri::{
    LogicalSize, PhysicalPosition, PhysicalRect, PhysicalSize, WebviewWindow, WindowEvent,
};

pub const FILE_NAME: &str = "desktop-window-state.json";

const DEFAULT_WIDTH: f64 = 1280.0;
const DEFAULT_HEIGHT: f64 = 800.0;
const MIN_WIDTH: u32 = 640;
const MIN_HEIGHT: u32 = 480;
const MAX_WIDTH: u32 = 16_384;
const MAX_HEIGHT: u32 = 16_384;
const MIN_SCALE_FACTOR: f64 = 0.25;
const MAX_SCALE_FACTOR: f64 = 16.0;
const SCALE_EPSILON: f64 = 1e-3;
const MIN_VISIBLE_OVERLAP: i64 = 50;
const SAVE_DEBOUNCE: Duration = Duration::from_millis(350);
// Windows reports minimized coordinates around (-32000, -32000); never persist them as normal bounds.
const ICONIC_COORD_GUARD: i32 = -30_000;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_factor: Option<f64>,
}

#[derive(Debug, Default)]
struct TrackerState {
    latest: Option<WindowState>,
    last_saved: Option<WindowState>,
    dirty: bool,
    dirty_since: Option<Instant>,
    shutdown: bool,
}

#[derive(Debug)]
struct WriterShared {
    path: PathBuf,
    inner: Mutex<TrackerState>,
    notify: Condvar,
    write_lock: Mutex<()>,
    debounce: Duration,
}

#[derive(Debug)]
pub struct WindowStateTracker {
    shared: Arc<WriterShared>,
    worker: Mutex<Option<thread::JoinHandle<()>>>,
}

impl WindowStateTracker {
    pub fn new(path: PathBuf) -> Self {
        Self::with_debounce(path, SAVE_DEBOUNCE)
    }

    fn with_debounce(path: PathBuf, debounce: Duration) -> Self {
        Self {
            shared: Arc::new(WriterShared {
                path,
                inner: Mutex::new(TrackerState::default()),
                notify: Condvar::new(),
                write_lock: Mutex::new(()),
                debounce,
            }),
            worker: Mutex::new(None),
        }
    }

    /// Restore saved bounds if valid and sufficiently visible on a connected monitor's work area;
    /// otherwise fall back to a centered 1280x800 window.
    pub fn restore(&self, window: &WebviewWindow) -> bool {
        let Some(loaded) = load(&self.shared.path).and_then(sanitize) else {
            apply_default(window);
            return false;
        };

        let matched = window.available_monitors().ok().and_then(|monitors| {
            monitors
                .into_iter()
                .filter_map(|monitor| {
                    let area = *monitor.work_area();
                    let scale = monitor.scale_factor();
                    overlap_area(&loaded, &area).map(|score| (score, area, scale))
                })
                .max_by_key(|(score, _, _)| *score)
                .map(|(_, area, scale)| (area, scale))
        });

        let Some((area, target_scale)) = matched else {
            apply_default(window);
            return loaded.maximized;
        };

        let scaled = scale_for_dpi(loaded, target_scale);
        let clamped = clamp_to_work_area(scaled, &area);

        // Move to the target monitor before sizing so Windows applies physical
        // dimensions under the destination monitor's DPI context (mixed-DPI fix).
        let _ = window.set_position(PhysicalPosition::new(clamped.x, clamped.y));
        let _ = window.set_size(PhysicalSize::new(clamped.width, clamped.height));
        // maximize() uses ShowWindow on Windows. Defer it to the first reveal.

        if let Ok(mut state) = self.shared.inner.lock() {
            state.latest = Some(clamped);
            state.last_saved = Some(clamped);
            state.dirty = false;
            state.dirty_since = None;
        }
        clamped.maximized
    }

    pub fn on_event(self: &Arc<Self>, window: &WebviewWindow, event: &WindowEvent) {
        match event {
            WindowEvent::Resized(size) => {
                self.record_bounds(window, Some(*size), None, None);
            }
            WindowEvent::Moved(pos) => {
                self.record_bounds(window, None, Some(*pos), None);
            }
            WindowEvent::ScaleFactorChanged {
                scale_factor,
                new_inner_size,
                ..
            } => {
                self.record_bounds(window, Some(*new_inner_size), None, Some(*scale_factor));
            }
            WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed => {
                self.flush();
            }
            _ => {}
        }
    }

    pub fn flush(&self) {
        flush_shared(&self.shared);
    }

    fn record_bounds(
        &self,
        window: &WebviewWindow,
        event_size: Option<PhysicalSize<u32>>,
        event_pos: Option<PhysicalPosition<i32>>,
        event_scale: Option<f64>,
    ) {
        if !window.is_visible().unwrap_or(false) || window.is_minimized().unwrap_or(false) {
            return;
        }
        let maximized = window.is_maximized().unwrap_or(false);
        let current_scale =
            sanitize_scale_factor(event_scale.or_else(|| window.scale_factor().ok()));
        let next = if maximized {
            let existing = self.shared.inner.lock().ok().and_then(|state| state.latest);
            if let Some(prev) = existing {
                WindowState {
                    maximized: true,
                    ..prev
                }
            } else {
                let pos = event_pos.or_else(|| window.outer_position().ok());
                let size = event_size.or_else(|| window.inner_size().ok());
                let (Some(pos), Some(size)) = (pos, size) else {
                    return;
                };
                if is_iconic_or_empty(pos, size) {
                    return;
                }
                WindowState {
                    x: pos.x,
                    y: pos.y,
                    width: size.width.clamp(MIN_WIDTH, MAX_WIDTH),
                    height: size.height.clamp(MIN_HEIGHT, MAX_HEIGHT),
                    maximized: true,
                    scale_factor: current_scale,
                }
            }
        } else {
            let pos = event_pos.or_else(|| window.outer_position().ok());
            let size = event_size.or_else(|| window.inner_size().ok());
            let (Some(pos), Some(size)) = (pos, size) else {
                return;
            };
            if is_iconic_or_empty(pos, size) {
                return;
            }
            WindowState {
                x: pos.x,
                y: pos.y,
                width: size.width.clamp(MIN_WIDTH, MAX_WIDTH),
                height: size.height.clamp(MIN_HEIGHT, MAX_HEIGHT),
                maximized: false,
                scale_factor: current_scale,
            }
        };

        self.schedule_save(next);
    }

    fn schedule_save(&self, next: WindowState) {
        let should_ensure_worker = {
            let Ok(mut state) = self.shared.inner.lock() else {
                return;
            };
            if state.shutdown || state.latest == Some(next) {
                return;
            }
            state.latest = Some(next);
            if state.last_saved == Some(next) {
                state.dirty = false;
                state.dirty_since = None;
                return;
            }
            let was_dirty = state.dirty;
            state.dirty = true;
            state.dirty_since = Some(Instant::now());
            if !was_dirty {
                self.shared.notify.notify_one();
            }
            true
        };

        if should_ensure_worker {
            self.ensure_worker_started();
        }
    }

    fn ensure_worker_started(&self) {
        let Ok(mut slot) = self.worker.lock() else {
            return;
        };
        if slot.is_some() {
            return;
        }
        {
            let Ok(state) = self.shared.inner.lock() else {
                return;
            };
            if state.shutdown {
                return;
            }
        }
        let shared = Arc::clone(&self.shared);
        match thread::Builder::new()
            .name("prismlab-window-state".into())
            .spawn(move || writer_loop(shared))
        {
            Ok(handle) => {
                *slot = Some(handle);
            }
            Err(_) => {
                drop(slot);
                flush_shared(&self.shared);
            }
        }
    }
}

impl Drop for WindowStateTracker {
    fn drop(&mut self) {
        if let Ok(mut state) = self.shared.inner.lock() {
            state.shutdown = true;
            self.shared.notify.notify_all();
        }
        let handle = self.worker.lock().ok().and_then(|mut slot| slot.take());
        if let Some(handle) = handle {
            let _ = handle.join();
        } else {
            flush_shared(&self.shared);
        }
    }
}

enum WriterAction {
    Flush,
    Exit,
}

fn writer_loop(shared: Arc<WriterShared>) {
    loop {
        let action = {
            let Ok(mut state) = shared.inner.lock() else {
                return;
            };
            loop {
                if state.shutdown {
                    break WriterAction::Exit;
                }
                if !state.dirty {
                    let Ok(guard) = shared.notify.wait(state) else {
                        return;
                    };
                    state = guard;
                    continue;
                }
                let elapsed = state
                    .dirty_since
                    .map_or(shared.debounce, |since| since.elapsed());
                if elapsed >= shared.debounce {
                    break WriterAction::Flush;
                }
                let remaining = shared.debounce.saturating_sub(elapsed);
                let Ok((guard, _)) = shared.notify.wait_timeout(state, remaining) else {
                    return;
                };
                state = guard;
            }
        };

        match action {
            WriterAction::Flush => flush_shared(&shared),
            WriterAction::Exit => {
                flush_shared(&shared);
                return;
            }
        }
    }
}

fn flush_shared(shared: &WriterShared) {
    let Ok(_guard) = shared.write_lock.lock() else {
        return;
    };
    let to_save = {
        let Ok(mut state) = shared.inner.lock() else {
            return;
        };
        state.dirty = false;
        state.dirty_since = None;
        match state.latest {
            Some(latest) if state.last_saved != Some(latest) => Some(latest),
            _ => None,
        }
    };
    if let Some(ws) = to_save
        && save_atomic(&shared.path, &ws).is_ok()
        && let Ok(mut state) = shared.inner.lock()
    {
        state.last_saved = Some(ws);
    }
}

fn is_iconic_or_empty(pos: PhysicalPosition<i32>, size: PhysicalSize<u32>) -> bool {
    size.width == 0
        || size.height == 0
        || (pos.x <= ICONIC_COORD_GUARD && pos.y <= ICONIC_COORD_GUARD)
}

fn sanitize_scale_factor(scale: Option<f64>) -> Option<f64> {
    scale.filter(|value| value.is_finite() && (MIN_SCALE_FACTOR..=MAX_SCALE_FACTOR).contains(value))
}

fn sanitize(state: WindowState) -> Option<WindowState> {
    if state.width == 0 || state.height == 0 {
        return None;
    }
    Some(WindowState {
        x: state.x,
        y: state.y,
        width: state.width.clamp(MIN_WIDTH, MAX_WIDTH),
        height: state.height.clamp(MIN_HEIGHT, MAX_HEIGHT),
        maximized: state.maximized,
        scale_factor: sanitize_scale_factor(state.scale_factor),
    })
}

fn scale_for_dpi(state: WindowState, target_scale: f64) -> WindowState {
    let Some(target) = sanitize_scale_factor(Some(target_scale)) else {
        return state;
    };
    let Some(saved) = sanitize_scale_factor(state.scale_factor) else {
        return WindowState {
            scale_factor: Some(target),
            ..state
        };
    };
    if (target - saved).abs() <= SCALE_EPSILON {
        return WindowState {
            scale_factor: Some(target),
            ..state
        };
    }
    let ratio = target / saved;
    let width = (f64::from(state.width) * ratio)
        .round()
        .clamp(f64::from(MIN_WIDTH), f64::from(MAX_WIDTH)) as u32;
    let height = (f64::from(state.height) * ratio)
        .round()
        .clamp(f64::from(MIN_HEIGHT), f64::from(MAX_HEIGHT)) as u32;
    WindowState {
        width,
        height,
        scale_factor: Some(target),
        ..state
    }
}

fn overlap_area(state: &WindowState, area: &PhysicalRect<i32, u32>) -> Option<i64> {
    let left = i64::from(state.x);
    let top = i64::from(state.y);
    let right = left + i64::from(state.width);
    let bottom = top + i64::from(state.height);

    let area_left = i64::from(area.position.x);
    let area_top = i64::from(area.position.y);
    let area_right = area_left + i64::from(area.size.width);
    let area_bottom = area_top + i64::from(area.size.height);

    let overlap_w = right.min(area_right) - left.max(area_left);
    let overlap_h = bottom.min(area_bottom) - top.max(area_top);
    if overlap_w >= MIN_VISIBLE_OVERLAP && overlap_h >= MIN_VISIBLE_OVERLAP {
        Some(overlap_w.saturating_mul(overlap_h))
    } else {
        None
    }
}

fn clamp_to_work_area(state: WindowState, area: &PhysicalRect<i32, u32>) -> WindowState {
    let area_w = area.size.width;
    let area_h = area.size.height;
    let width = if area_w > 0 {
        state.width.min(area_w).max(1)
    } else {
        state.width
    };
    let height = if area_h > 0 {
        state.height.min(area_h).max(1)
    } else {
        state.height
    };

    let area_left = i64::from(area.position.x);
    let area_top = i64::from(area.position.y);
    let max_x = area_left + i64::from(area_w).saturating_sub(i64::from(width));
    let max_y = area_top + i64::from(area_h).saturating_sub(i64::from(height));

    let clamped_x = i64::from(state.x)
        .clamp(area_left, max_x.max(area_left))
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    let clamped_y = i64::from(state.y)
        .clamp(area_top, max_y.max(area_top))
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;

    WindowState {
        x: clamped_x,
        y: clamped_y,
        width,
        height,
        maximized: state.maximized,
        scale_factor: state.scale_factor,
    }
}

fn apply_default(window: &WebviewWindow) {
    let _ = window.set_size(LogicalSize::new(DEFAULT_WIDTH, DEFAULT_HEIGHT));
    let _ = window.center();
}

fn load(path: &Path) -> Option<WindowState> {
    let content = fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

fn save_atomic(path: &Path, state: &WindowState) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(state)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".tmp");
    let tmp = path.with_file_name(tmp_name);
    fs::write(&tmp, bytes)?;
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{fs, thread, time::Duration};

    use tauri::{PhysicalPosition, PhysicalRect, PhysicalSize};

    use super::{
        FILE_NAME, MIN_HEIGHT, MIN_WIDTH, WindowState, WindowStateTracker, clamp_to_work_area,
        load, sanitize, scale_for_dpi,
    };

    #[test]
    fn loads_legacy_json_without_scale_factor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        fs::write(
            &path,
            r#"{"x":120,"y":80,"width":1440,"height":900,"maximized":false}"#,
        )
        .unwrap();

        let loaded = load(&path).and_then(sanitize).unwrap();
        assert_eq!(
            loaded,
            WindowState {
                x: 120,
                y: 80,
                width: 1440,
                height: 900,
                maximized: false,
                scale_factor: None,
            }
        );

        // Restoring legacy state without saved scale keeps physical bounds intact.
        let scaled = scale_for_dpi(loaded, 1.5);
        assert_eq!(scaled.width, 1440);
        assert_eq!(scaled.height, 900);
        assert_eq!(scaled.scale_factor, Some(1.5));
    }

    #[test]
    fn scales_dimensions_proportionally_across_mixed_dpi_monitors() {
        let hidpi_saved = WindowState {
            x: 100,
            y: 100,
            width: 2560,
            height: 1600,
            maximized: false,
            scale_factor: Some(2.0),
        };
        let work_area = PhysicalRect {
            position: PhysicalPosition::new(0, 0),
            size: PhysicalSize::new(1920, 1040),
        };

        // Moving from 200% to 100% scales down to 1280x800 instead of saturating 1920x1040.
        let scaled = scale_for_dpi(hidpi_saved, 1.0);
        assert_eq!(scaled.width, 1280);
        assert_eq!(scaled.height, 800);
        assert_eq!(scaled.scale_factor, Some(1.0));
        let clamped = clamp_to_work_area(scaled, &work_area);
        assert_eq!(clamped.width, 1280);
        assert_eq!(clamped.height, 800);

        // Moving from 100% to 150% scales up proportionally.
        let upscaled = scale_for_dpi(clamped, 1.5);
        assert_eq!(upscaled.width, 1920);
        assert_eq!(upscaled.height, 1200);
        assert_eq!(upscaled.scale_factor, Some(1.5));

        // Same DPI preserves dimensions without rounding drift.
        let same = scale_for_dpi(
            WindowState {
                x: 10,
                y: 20,
                width: 1333,
                height: 777,
                maximized: false,
                scale_factor: Some(1.25),
            },
            1.25,
        );
        assert_eq!(same.width, 1333);
        assert_eq!(same.height, 777);

        // Extreme downscale respects minimum bounds, and invalid saved scale is sanitized away.
        let tiny = scale_for_dpi(
            WindowState {
                x: 0,
                y: 0,
                width: 800,
                height: 600,
                maximized: false,
                scale_factor: Some(4.0),
            },
            1.0,
        );
        assert_eq!(tiny.width, MIN_WIDTH);
        assert_eq!(tiny.height, MIN_HEIGHT);

        let bad_scale = sanitize(WindowState {
            x: 0,
            y: 0,
            width: 1280,
            height: 800,
            maximized: false,
            scale_factor: Some(f64::NAN),
        })
        .unwrap();
        assert_eq!(bad_scale.scale_factor, None);
    }

    #[test]
    fn reusable_condvar_worker_debounces_and_flushes_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let tracker = WindowStateTracker::with_debounce(path.clone(), Duration::from_millis(40));

        let first = WindowState {
            x: 40,
            y: 50,
            width: 1200,
            height: 780,
            maximized: false,
            scale_factor: Some(1.5),
        };
        let second = WindowState {
            x: 80,
            y: 90,
            width: 1300,
            height: 820,
            maximized: false,
            scale_factor: Some(1.5),
        };

        assert!(tracker.worker.lock().unwrap().is_none());

        tracker.schedule_save(first);
        let worker_tid = tracker
            .worker
            .lock()
            .unwrap()
            .as_ref()
            .expect("worker thread spawned lazily")
            .thread()
            .id();
        tracker.schedule_save(second);

        // Wait for the debounced background write to persist `second`.
        let mut persisted = None;
        for _ in 0..80 {
            let current = load(&path);
            if current == Some(second) {
                persisted = current;
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(persisted, Some(second));

        // Subsequent burst reuses the same worker and flushes cleanly on drop.
        let third = WindowState {
            x: 120,
            y: 140,
            width: 1400,
            height: 860,
            maximized: true,
            scale_factor: Some(2.0),
        };
        tracker.schedule_save(third);
        let reused_tid = tracker
            .worker
            .lock()
            .unwrap()
            .as_ref()
            .expect("worker thread still alive")
            .thread()
            .id();
        assert_eq!(reused_tid, worker_tid);
        drop(tracker);
        assert_eq!(load(&path), Some(third));
    }
}
