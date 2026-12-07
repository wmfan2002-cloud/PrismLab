//! Windows 11 Snap Layouts for the local Tauri titlebar.
//!
//! All HWND work runs on Tauri's UI thread. The subclass registry owns Rc state,
//! not raw ref-data pointers; callbacks clone it before any reentrant Win32 call.
//! Geometry updates arrive via `desktop_set_snap_maximize_rect` IPC and hover/press
//! feedback is emitted via `desktop:snap-maximize-state` events.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use serde::Serialize;
use tauri::{Emitter, WebviewWindow};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::ValidateRect,
    UI::{
        // These features are already enabled by the pinned tao/wry dependencies.
        HiDpi::GetDpiForWindow,
        Input::KeyboardAndMouse::{
            GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT,
            TrackMouseEvent,
        },
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GetWindowInfo, HTMAXBUTTON, HTTRANSPARENT, HWND_TOP,
            MA_NOACTIVATE, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
            SendMessageW, SetWindowPos, ShowWindow, WA_INACTIVE, WINDOW_EX_STYLE, WINDOWINFO,
            WM_ACTIVATE, WM_CANCELMODE, WM_CAPTURECHANGED, WM_DPICHANGED, WM_ERASEBKGND,
            WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCDESTROY, WM_NCHITTEST,
            WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSEHOVER, WM_NCMOUSELEAVE,
            WM_NCMOUSEMOVE, WM_PAINT, WM_PRINTCLIENT, WM_SIZE, WM_SYSCOMMAND, WM_WINDOWPOSCHANGED,
            WS_CHILD, WS_CLIPSIBLINGS, WS_MAXIMIZE, WS_MAXIMIZEBOX, WS_MINIMIZE, WS_THICKFRAME,
        },
    },
};

use crate::ipc::SnapRect;

const SUBCLASS_ID: usize = 0x50534e50; // PSNP; also identified by our callback address.

thread_local! {
    static HOOKS: RefCell<HashMap<usize, Rc<NativeState>>> = RefCell::new(HashMap::new());
}

#[derive(Clone, Debug)]
pub struct SnapLayouts {
    window: WebviewWindow,
}

#[derive(Clone, Copy, Debug)]
struct ButtonRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl From<SnapRect> for ButtonRect {
    fn from(rect: SnapRect) -> Self {
        Self {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct PageGeometry {
    enabled: bool,
    rect: Option<ButtonRect>,
    viewport_width: f64,
    viewport_height: f64,
    scale: f64,
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SnapMaximizeState {
    hovered: bool,
    pressed: bool,
}

struct NativeState {
    root: HWND,
    overlay: Cell<Option<HWND>>,
    overlay_bounds: Cell<Option<RECT>>,
    window: WebviewWindow,
    generation: Arc<AtomicU64>,
    accepted_generation: Cell<Option<u64>>,
    geometry: Cell<Option<PageGeometry>>,
    os_scale: Cell<f64>,
    hovered: Cell<bool>,
    pressed: Cell<bool>,
    destroyed: Cell<bool>,
}

impl SnapLayouts {
    /// Called from setup, after the WebViewWindow exists, on its owning UI thread.
    pub fn install(window: &WebviewWindow, generation: Arc<AtomicU64>) -> Result<Self, String> {
        let root = window.hwnd().map_err(|error| error.to_string())?;
        let info = window_info(root).ok_or("cannot read Snap window styles")?;
        // tao keeps these styles even for decorations(false); it removes the frame
        // via WM_NCCALCSIZE. Do not rewrite tao's styles or its resize behavior.
        if !info.dwStyle.contains(WS_MAXIMIZEBOX | WS_THICKFRAME) {
            return Err("Snap requires a resizable, maximizable main window".into());
        }
        let state = Rc::new(NativeState {
            root,
            overlay: Cell::new(None),
            overlay_bounds: Cell::new(None),
            window: window.clone(),
            generation,
            accepted_generation: Cell::new(None),
            geometry: Cell::new(None),
            os_scale: Cell::new(dpi_scale(root)),
            hovered: Cell::new(false),
            pressed: Cell::new(false),
            destroyed: Cell::new(false),
        });
        attach(root, &state)?;
        if let Err(error) = create_overlay(&state) {
            detach(root);
            return Err(error);
        }
        Ok(Self {
            window: window.clone(),
        })
    }

    /// Updates button geometry from the local React titlebar via IPC.
    /// Repeats the generation check on the UI thread where queued work is consumed.
    pub fn update_geometry(
        &self,
        enabled: bool,
        rect: Option<SnapRect>,
        viewport_width: f64,
        viewport_height: f64,
        scale: f64,
        generation: u64,
    ) {
        let geometry = PageGeometry {
            enabled,
            rect: rect.map(ButtonRect::from),
            viewport_width,
            viewport_height,
            scale,
        };
        let valid_geometry = geometry.valid().then_some(geometry);
        let window = self.window.clone();
        let _ = self.window.run_on_main_thread(move || {
            let Ok(hwnd) = window.hwnd() else { return };
            let Some(state) = lookup(hwnd) else { return };
            if state.destroyed.get() || state.generation.load(Ordering::SeqCst) != generation {
                return;
            }
            // A resize/DPI transition can overtake an asynchronous page update.
            // Keep the last valid scale for native fallback until the new page fits.
            if let Some(geometry) = valid_geometry
                && geometry.enabled
                && let Some(info) = window_info(hwnd)
                && ((geometry.viewport_width - f64::from(info.rcClient.right - info.rcClient.left))
                    .abs()
                    > 2.0
                    || (geometry.viewport_height
                        - f64::from(info.rcClient.bottom - info.rcClient.top))
                    .abs()
                        > 2.0)
            {
                state.sync_overlay();
                return;
            }
            state.os_scale.set(dpi_scale(hwnd));
            state.accepted_generation.set(Some(generation));
            state.geometry.set(valid_geometry);
            if !state.enabled() {
                state.cancel_press();
            }
            // Reassert sibling order after WebView2 navigation/recovery.
            state.sync_overlay();
        });
    }
}

impl PageGeometry {
    fn valid(&self) -> bool {
        let finite = [self.viewport_width, self.viewport_height, self.scale]
            .into_iter()
            .all(f64::is_finite);
        if !finite
            || self.viewport_width <= 0.0
            || self.viewport_height <= 0.0
            || !(0.25..=16.0).contains(&self.scale)
        {
            return false;
        }
        self.rect.is_none_or(|rect| {
            [rect.x, rect.y, rect.width, rect.height]
                .into_iter()
                .all(f64::is_finite)
                && (16.0..=160.0).contains(&(rect.width / self.scale))
                && (16.0..=128.0).contains(&(rect.height / self.scale))
                && rect.x >= self.viewport_width - 320.0 * self.scale
                && rect.x >= 0.0
                && rect.y >= -self.scale
                && rect.y + rect.height <= 128.0 * self.scale
                && rect.x + rect.width <= self.viewport_width + 2.0
        })
    }
}

impl NativeState {
    fn enabled(&self) -> bool {
        !self.destroyed.get()
            && self.accepted_generation.get() == Some(self.generation.load(Ordering::SeqCst))
            && self.geometry.get().is_some_and(|geometry| geometry.enabled)
    }

    fn hot_rect(&self) -> Option<(WINDOWINFO, RECT)> {
        if !self.enabled() {
            return None;
        }
        let info = window_info(self.root)?;
        if !info.dwStyle.contains(WS_MAXIMIZEBOX | WS_THICKFRAME)
            || info.dwStyle.contains(WS_MINIMIZE)
        {
            return None;
        }
        let geometry = self.geometry.get()?;
        let width = f64::from(info.rcClient.right - info.rcClient.left);
        let height = f64::from(info.rcClient.bottom - info.rcClient.top);
        // Avoid tao getters here: synchronous resize messages can arrive while
        // its window_state mutex is held by the code that changed window styles.
        let dpi_scale = dpi_scale(self.root);
        let scale = geometry.scale * dpi_scale / self.os_scale.get();
        let sampled = (geometry.viewport_width - width).abs() <= 2.0
            && (geometry.viewport_height - height).abs() <= 2.0
            && (dpi_scale - self.os_scale.get()).abs() < 0.001;
        let rect = geometry.rect.filter(|_| sampled).unwrap_or_else(|| {
            // Standard layout, plus the current CSS's compact breakpoints. Round
            // edges independently so fractional DPI never shifts adjacent buttons.
            let logical_width = width / scale;
            let button_width = if logical_width <= 560.0 {
                36.0
            } else if logical_width <= 760.0 {
                40.0
            } else {
                46.0
            };
            ButtonRect {
                x: width - 2.0 * button_width * scale,
                y: 0.0,
                width: button_width * scale,
                height: if logical_width <= 760.0 {
                    52.0 * scale
                } else {
                    44.0 * scale
                },
            }
        });
        // Preserve the Web resize grip at the top edge of a restored window.
        let top_grip = if info.dwStyle.contains(WS_MAXIMIZE) {
            0.0
        } else {
            4.0 * scale
        };
        let bounds = RECT {
            left: rect.x.round().max(0.0) as i32,
            top: rect.y.round().max(top_grip.round()) as i32,
            right: (rect.x + rect.width).round().min(width) as i32,
            bottom: (rect.y + rect.height).round().min(height) as i32,
        };
        (bounds.right > bounds.left && bounds.bottom > bounds.top).then_some((info, bounds))
    }

    fn contains(&self, point: POINT) -> bool {
        self.hot_rect().is_some_and(|(info, rect)| {
            let x = point.x - info.rcClient.left;
            let y = point.y - info.rcClient.top;
            x >= rect.left && x < rect.right && y >= rect.top && y < rect.bottom
        })
    }

    #[allow(unsafe_code)]
    fn sync_overlay(&self) {
        let Some(overlay) = self.overlay.get() else {
            return;
        };
        let bounds = self.hot_rect().map(|(_, rect)| rect);
        // SAFETY: overlay is our same-thread child, cleared by its NCDESTROY hook.
        // Never activate it. Its rectangle is bounded to the main client area;
        // WM_PAINT/ERASEBKGND below deliberately leave WebView2 pixels visible.
        unsafe {
            if let Some(bounds) = bounds {
                let mut flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
                if self.overlay_bounds.get() == Some(bounds) {
                    flags |= SWP_NOMOVE | SWP_NOSIZE;
                }
                if let Err(error) = SetWindowPos(
                    overlay,
                    Some(HWND_TOP),
                    bounds.left,
                    bounds.top,
                    bounds.right - bounds.left,
                    bounds.bottom - bounds.top,
                    flags,
                ) {
                    eprintln!("PrismLab Desktop: cannot position Snap input window: {error}");
                    self.cancel_press();
                    let _ = ShowWindow(overlay, SW_HIDE);
                    self.overlay_bounds.set(None);
                } else {
                    self.overlay_bounds.set(Some(bounds));
                }
            } else if self.overlay_bounds.take().is_some() {
                self.cancel_press();
                let _ = ShowWindow(overlay, SW_HIDE);
            }
        }
    }

    fn set_visual(&self, hovered: bool, pressed: bool) {
        let changed = self.hovered.replace(hovered) != hovered;
        let changed = (self.pressed.replace(pressed) != pressed) || changed;
        if changed
            && !self.destroyed.get()
            && self
                .window
                .url()
                .is_ok_and(|url| crate::is_local_tauri_url(&url))
        {
            let _ = self.window.emit(
                "desktop:snap-maximize-state",
                SnapMaximizeState { hovered, pressed },
            );
        }
    }

    #[allow(unsafe_code)]
    fn cancel_press(&self) {
        let owned_press = self.pressed.get();
        self.set_visual(false, false);
        // SAFETY: root belongs to this UI thread and remains live until NCDESTROY.
        // Release only capture owned by our HWND, after clearing reentrant state.
        unsafe {
            if owned_press && GetCapture() == self.root {
                let _ = ReleaseCapture();
            }
        }
    }

    fn release(&self, point: POINT) {
        let activate = self.pressed.get() && self.contains(point);
        self.cancel_press();
        if activate && let Err(error) = crate::titlebar::toggle_maximize_window(&self.window) {
            eprintln!("PrismLab Desktop: Snap maximize click: {error}");
        }
    }
}

fn key(hwnd: HWND) -> usize {
    hwnd.0 as usize
}

fn lookup(hwnd: HWND) -> Option<Rc<NativeState>> {
    HOOKS.with(|hooks| hooks.borrow().get(&key(hwnd)).cloned())
}

#[allow(unsafe_code)]
fn dpi_scale(hwnd: HWND) -> f64 {
    // SAFETY: callers hold a live UI-thread HWND. This reads native DPI without
    // acquiring tao's mutex during reentrant resize messages.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { 1.0 } else { f64::from(dpi) / 96.0 }
}

#[allow(unsafe_code)]
fn window_info(hwnd: HWND) -> Option<WINDOWINFO> {
    let mut info = WINDOWINFO {
        cbSize: std::mem::size_of::<WINDOWINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: callers use a live registered HWND on its owning thread; info is
    // initialized, correctly sized writable storage, used only during this call.
    unsafe {
        GetWindowInfo(hwnd, &mut info).ok()?;
    }
    Some(info)
}

#[allow(unsafe_code)]
fn attach(hwnd: HWND, state: &Rc<NativeState>) -> Result<(), String> {
    if lookup(hwnd).is_some() {
        return Ok(());
    }
    // SAFETY: setup/CreateWindowExW provide live HWNDs on this UI thread.
    // No raw state pointer crosses FFI; the registry owns state.
    // The callback+ID is removed in NCDESTROY (and when its root is destroyed).
    let installed = unsafe { SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, 0) };
    if !installed.as_bool() {
        return Err("SetWindowSubclass failed for Snap Layouts".into());
    }
    HOOKS.with(|hooks| {
        hooks.borrow_mut().insert(key(hwnd), state.clone());
    });
    Ok(())
}

#[allow(unsafe_code)]
fn create_overlay(state: &Rc<NativeState>) -> Result<(), String> {
    // WebView2's rendering HWND belongs to msedgewebview2.exe, so it cannot be
    // subclassed from this process. A non-painting sibling above it owns only the
    // maximize rectangle and forwards non-client messages to the real top-level HWND.
    // SAFETY: called on root's owning thread. STATIC is a system class, created
    // hidden and with no application pointer. Install our paint/input hook before
    // showing it. Its parent owns destruction; an installation failure destroys it.
    let overlay = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            windows::core::w!("STATIC"),
            windows::core::w!(""),
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            Some(state.root),
            None,
            None,
            None,
        )
    }
    .map_err(|error| format!("cannot create Snap input window: {error}"))?;
    if let Err(error) = attach(overlay, state) {
        // SAFETY: this newly created hidden HWND has no installed state/hook and
        // has not escaped the UI thread. Destruction balances CreateWindowExW.
        unsafe {
            let _ = DestroyWindow(overlay);
        }
        return Err(error);
    }
    state.overlay.set(Some(overlay));
    Ok(())
}

#[allow(unsafe_code)]
fn detach(hwnd: HWND) {
    // SAFETY: called from NCDESTROY or the live root's teardown, on the same UI
    // thread as SetWindowSubclass. The exact callback/ID pair removes only our hook.
    // No ref-data allocation exists even if comctl32 has already removed the hook.
    unsafe {
        let _ = RemoveWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID);
    }
    HOOKS.with(|hooks| {
        hooks.borrow_mut().remove(&key(hwnd));
    });
}

fn screen_point(lparam: LPARAM) -> POINT {
    // GET_X/Y_LPARAM semantics: signed coordinates are required for left/top monitors.
    POINT {
        x: lparam.0 as i16 as i32,
        y: (lparam.0 >> 16) as i16 as i32,
    }
}

#[allow(unsafe_code)]
unsafe extern "system" fn subclass_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    let state = lookup(hwnd);
    if let Some(state) = &state {
        if message == WM_NCDESTROY {
            if hwnd == state.root {
                state.cancel_press();
                state.destroyed.set(true);
                if let Some(overlay) = state.overlay.take() {
                    // SAFETY: the child is live if its NCDESTROY callback has not
                    // already cleared this handle; destruction invokes that cleanup.
                    unsafe {
                        let _ = DestroyWindow(overlay);
                    }
                }
                detach(hwnd);
            } else {
                state.overlay.set(None);
                state.overlay_bounds.set(None);
                state.cancel_press();
                detach(hwnd);
            }
        } else {
            if message == WM_NCHITTEST && state.contains(screen_point(lparam)) {
                if hwnd == state.root {
                    return LRESULT(HTMAXBUTTON as isize);
                }
                // SAFETY: same-thread, live parent; screen coordinates carry no
                // pointer. The top-level subclass supplies the actual HTMAXBUTTON.
                return unsafe { SendMessageW(state.root, message, Some(wparam), Some(lparam)) };
            }
            if hwnd != state.root {
                match message {
                    WM_NCHITTEST => {
                        state.sync_overlay();
                        return LRESULT(HTTRANSPARENT as isize);
                    }
                    WM_NCMOUSEMOVE | WM_NCMOUSEHOVER | WM_NCMOUSELEAVE | WM_NCLBUTTONDOWN
                    | WM_NCLBUTTONUP | WM_NCLBUTTONDBLCLK | WM_SYSCOMMAND => {
                        // SAFETY: both HWNDs belong to this UI thread; root is live
                        // while this child exists. Non-client lParam is in screen
                        // coordinates and has no borrowed pointer. No registry borrow
                        // spans this synchronous, deliberately reentrant dispatch.
                        return unsafe {
                            SendMessageW(state.root, message, Some(wparam), Some(lparam))
                        };
                    }
                    WM_PAINT => {
                        // SAFETY: validate our live child without painting over the
                        // underlying WebView2 surface; no HDC or brush is allocated.
                        unsafe {
                            let _ = ValidateRect(Some(hwnd), None);
                        }
                        return LRESULT(0);
                    }
                    WM_ERASEBKGND => return LRESULT(1),
                    WM_PRINTCLIENT => return LRESULT(0),
                    WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
                    _ => {}
                }
            }
            if hwnd == state.root {
                match message {
                    WM_NCMOUSEMOVE => {
                        let hovered = wparam.0 == HTMAXBUTTON as usize
                            && state.contains(screen_point(lparam));
                        state.set_visual(hovered, state.pressed.get());
                        if hovered {
                            let mut track = TRACKMOUSEEVENT {
                                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                                dwFlags: TME_LEAVE | TME_NONCLIENT,
                                hwndTrack: state.overlay.get().unwrap_or(hwnd),
                                dwHoverTime: 0,
                            };
                            // SAFETY: initialized tracking storage and live UI-thread HWND;
                            // Windows copies the request and cancels it on destruction.
                            unsafe {
                                let _ = TrackMouseEvent(&mut track);
                            }
                        }
                        // Forward this message: DefWindowProc drives the native Snap menu.
                    }
                    WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if wparam.0 == HTMAXBUTTON as usize => {
                        if state.contains(screen_point(lparam)) {
                            let _ = state.window.set_focus();
                            state.set_visual(true, true);
                            // SAFETY: live UI-thread HWND. Capture guarantees a matching
                            // client LBUTTONUP even when the pointer leaves the button.
                            unsafe {
                                SetCapture(hwnd);
                            }
                        }
                        return LRESULT(0); // Never also run DefWindowProc's native click loop.
                    }
                    WM_NCLBUTTONUP if state.pressed.get() || wparam.0 == HTMAXBUTTON as usize => {
                        state.release(screen_point(lparam));
                        return LRESULT(0);
                    }
                    WM_MOUSEMOVE | WM_LBUTTONUP if state.pressed.get() => {
                        if let Some(info) = window_info(hwnd) {
                            let point = screen_point(lparam);
                            let point = POINT {
                                x: point.x + info.rcClient.left,
                                y: point.y + info.rcClient.top,
                            };
                            if message == WM_LBUTTONUP {
                                state.release(point);
                            } else {
                                state.set_visual(state.contains(point), true);
                            }
                        } else {
                            state.cancel_press();
                        }
                        return LRESULT(0);
                    }
                    WM_NCMOUSELEAVE => state.set_visual(false, state.pressed.get()),
                    WM_CAPTURECHANGED => state.set_visual(false, false),
                    WM_CANCELMODE | WM_SIZE | WM_DPICHANGED => state.cancel_press(),
                    WM_ACTIVATE if (wparam.0 as u16 as u32) == WA_INACTIVE => state.cancel_press(),
                    _ => {}
                }
            }
        }
    }
    // SAFETY: this function is invoked only by comctl32's subclass dispatcher.
    // Original arguments are forwarded exactly once for every unhandled message,
    // including NCDESTROY after removal; this preserves wry/tao's subclass chain.
    let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
    if let Some(state) = state
        && hwnd == state.root
        && !state.destroyed.get()
        && matches!(message, WM_SIZE | WM_DPICHANGED | WM_WINDOWPOSCHANGED)
    {
        state.sync_overlay();
    }
    result
}
