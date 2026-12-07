//! Windows WebView2 native UI hardening, memory trimming, and subframe navigation guard.
//!
//! Configures `ICoreWebView2Settings` (status bar, native zoom, swipe navigation, and release
//! browser accelerator keys), installs an `ICoreWebView2::FrameNavigationStarting` allow-list
//! preventing sandboxed HTML iframes from navigating away to untrusted origins, and exposes
//! `ICoreWebView2_19::SetMemoryUsageTargetLevel` for low-memory backgrounding when hidden to tray.
//!
//! Only the narrow `#[cfg(windows)]` COM interop helpers relax `unsafe_code = "deny"`.

use std::sync::{Arc, Mutex};

use tauri::WebviewWindow;
use url::Url;

/// Pure-Rust allow-list for WebView2 subframe navigations.
///
/// Permits only:
/// - `about:blank` and `about:srcdoc`
/// - Local Tauri origin (`http://tauri.localhost/...` or `https://tauri.localhost/...`)
/// - `<allowed_api_origin>/sandbox/html/<id>` where `<id>` matches `[A-Za-z0-9_-]+`
///
/// Everything else (external origins, non-sandbox backend routes, `javascript:`, `data:`,
/// `blob:`, `file:`, credentials, traversal attempts) is denied.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn subframe_navigation_allowed(uri: &str, allowed_api_origin: &str) -> bool {
    let Ok(url) = Url::parse(uri) else {
        return false;
    };

    if url.scheme() == "about" {
        return matches!(url.path(), "blank" | "srcdoc")
            && url.host_str().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none();
    }

    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return false;
    }

    if url.host_str() == Some("tauri.localhost") && url.port().is_none() {
        return true;
    }

    let allowed_origin = allowed_api_origin.trim();
    if allowed_origin.is_empty() {
        return false;
    }
    let Ok(expected) = Url::parse(allowed_origin) else {
        return false;
    };
    if !matches!(expected.scheme(), "http" | "https")
        || expected.host_str().is_none()
        || !expected.username().is_empty()
        || expected.password().is_some()
        || expected.path() != "/"
        || expected.query().is_some()
        || expected.fragment().is_some()
    {
        return false;
    }

    if url.origin() != expected.origin()
        || url.query().is_some()
        || url.fragment().is_some()
        || uri.contains("/../")
        || uri.contains("/./")
        || uri.contains('\\')
    {
        return false;
    }

    let Some(render_id) = url.path().strip_prefix("/sandbox/html/") else {
        return false;
    };
    !render_id.is_empty()
        && render_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

#[cfg(windows)]
mod platform {
    use std::sync::{Arc, Mutex};

    use tauri::WebviewWindow;
    use webview2_com::{
        Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, ICoreWebView2, ICoreWebView2_19,
            ICoreWebView2Controller, ICoreWebView2NavigationStartingEventArgs,
            ICoreWebView2NavigationStartingEventHandler, ICoreWebView2Settings3,
            ICoreWebView2Settings5, ICoreWebView2Settings6,
        },
        NavigationStartingEventHandler, take_pwstr,
    };
    use windows::core::{Interface, PWSTR};

    use super::subframe_navigation_allowed;

    #[allow(unsafe_code)]
    fn core_webview2(controller: &ICoreWebView2Controller) -> windows::core::Result<ICoreWebView2> {
        // SAFETY: `controller` is a live COM interface provided by Tauri on the UI thread.
        unsafe { controller.CoreWebView2() }
    }

    #[allow(unsafe_code)]
    fn configure_settings(webview: &ICoreWebView2, smoke: bool) {
        // SAFETY: `webview` is a valid live `ICoreWebView2` on the UI thread; each `.cast()`
        // queries optional newer settings interfaces and ignores `E_NOINTERFACE` gracefully.
        let Ok(settings) = (unsafe { webview.Settings() }) else {
            return;
        };
        let _ = unsafe { settings.SetIsStatusBarEnabled(false) };
        let _ = unsafe { settings.SetIsZoomControlEnabled(false) };

        if !cfg!(debug_assertions)
            && !smoke
            && let Ok(settings3) = settings.cast::<ICoreWebView2Settings3>()
        {
            let _ = unsafe { settings3.SetAreBrowserAcceleratorKeysEnabled(false) };
        }
        if let Ok(settings5) = settings.cast::<ICoreWebView2Settings5>() {
            let _ = unsafe { settings5.SetIsPinchZoomEnabled(false) };
        }
        if let Ok(settings6) = settings.cast::<ICoreWebView2Settings6>() {
            let _ = unsafe { settings6.SetIsSwipeNavigationEnabled(false) };
        }
    }

    #[allow(unsafe_code)]
    fn add_frame_navigation_starting(
        webview: &ICoreWebView2,
        handler: &ICoreWebView2NavigationStartingEventHandler,
    ) -> windows::core::Result<i64> {
        let mut token = 0i64;
        // SAFETY: `webview` and `handler` are live COM interfaces on WebView2's UI thread;
        // `token` is writable stack storage used only during this registration call.
        unsafe {
            webview.add_FrameNavigationStarting(handler, &mut token)?;
        }
        Ok(token)
    }

    #[allow(unsafe_code)]
    fn read_navigation_uri(args: &ICoreWebView2NavigationStartingEventArgs) -> Option<String> {
        let mut raw = PWSTR::null();
        // SAFETY: `args` is a live COM event argument supplied during `Invoke`; WebView2
        // allocates `*mut PWSTR` via `CoTaskMemAlloc` and `take_pwstr` copies and frees it.
        unsafe { args.Uri(&mut raw) }.ok()?;
        Some(take_pwstr(raw))
    }

    #[allow(unsafe_code)]
    fn cancel_navigation(args: &ICoreWebView2NavigationStartingEventArgs) {
        // SAFETY: `args` is a live COM event argument supplied by WebView2 during `Invoke`.
        let _ = unsafe { args.SetCancel(true) };
    }

    #[allow(unsafe_code)]
    fn set_memory_usage_target_level(
        webview: &ICoreWebView2_19,
        level: COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL,
    ) -> windows::core::Result<()> {
        // SAFETY: `webview` is a live `ICoreWebView2_19` obtained via `cast()` on the UI thread.
        unsafe { webview.SetMemoryUsageTargetLevel(level) }
    }

    pub fn apply(window: &WebviewWindow, allowed_api_origin: Arc<Mutex<String>>, smoke: bool) {
        if let Err(error) = window.with_webview(move |platform_webview| {
            let controller = platform_webview.controller();
            let webview = match core_webview2(&controller) {
                Ok(webview) => webview,
                Err(error) => {
                    eprintln!("PrismLab Desktop: cannot read CoreWebView2 for settings: {error}");
                    return;
                }
            };

            configure_settings(&webview, smoke);

            let handler = NavigationStartingEventHandler::create(Box::new(move |_sender, args| {
                if let Some(args) = args {
                    let allowed = read_navigation_uri(&args).is_some_and(|uri| {
                        let origin = allowed_api_origin
                            .lock()
                            .map(|value| value.clone())
                            .unwrap_or_default();
                        subframe_navigation_allowed(&uri, &origin)
                    });
                    if !allowed {
                        cancel_navigation(&args);
                    }
                }
                Ok(())
            }));
            if let Err(error) = add_frame_navigation_starting(&webview, &handler) {
                eprintln!("PrismLab Desktop: cannot install subframe navigation guard: {error}");
            }
        }) {
            eprintln!("PrismLab Desktop: cannot apply WebView2 settings: {error}");
        }
    }

    pub fn set_memory_target_low(window: &WebviewWindow, low: bool) {
        let _ = window.with_webview(move |platform_webview| {
            let controller = platform_webview.controller();
            let Ok(webview) = core_webview2(&controller) else {
                return;
            };
            let Ok(webview19) = webview.cast::<ICoreWebView2_19>() else {
                // Older WebView2 Runtimes return E_NOINTERFACE; ignore cleanly.
                return;
            };
            let level = if low {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
            } else {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
            };
            let _ = set_memory_usage_target_level(&webview19, level);
        });
    }
}

#[cfg(windows)]
pub fn apply(window: &WebviewWindow, allowed_api_origin: Arc<Mutex<String>>, smoke: bool) {
    platform::apply(window, allowed_api_origin, smoke);
}

#[cfg(windows)]
pub fn set_memory_target_low(window: &WebviewWindow, low: bool) {
    platform::set_memory_target_low(window, low);
}

#[cfg(not(windows))]
pub fn apply(_window: &WebviewWindow, _allowed_api_origin: Arc<Mutex<String>>, _smoke: bool) {}

#[cfg(not(windows))]
pub fn set_memory_target_low(_window: &WebviewWindow, _low: bool) {}

#[cfg(test)]
mod tests {
    use super::subframe_navigation_allowed;

    #[test]
    fn allows_about_blank_srcdoc_and_tauri_origin() {
        for uri in [
            "about:blank",
            "about:srcdoc",
            "ABOUT:blank",
            "http://tauri.localhost/",
            "http://tauri.localhost/index.html",
            "https://tauri.localhost/index.html",
            "https://tauri.localhost/assets/frame.html",
        ] {
            assert!(
                subframe_navigation_allowed(uri, ""),
                "expected allowed even before backend connects: {uri}"
            );
            assert!(
                subframe_navigation_allowed(uri, "http://127.0.0.1:8787"),
                "expected allowed with backend origin: {uri}"
            );
        }
    }

    #[test]
    fn allows_matching_sandbox_html_routes() {
        let origin = "http://127.0.0.1:8787";
        for uri in [
            "http://127.0.0.1:8787/sandbox/html/a1b2c3d4",
            "http://127.0.0.1:8787/sandbox/html/Render_ID-0123456789abcdef",
            "http://127.0.0.1:8787/sandbox/html/x",
        ] {
            assert!(
                subframe_navigation_allowed(uri, origin),
                "expected allowed sandbox route: {uri}"
            );
        }
    }

    #[test]
    fn denies_external_non_sandbox_traversal_and_special_schemes() {
        let origin = "http://127.0.0.1:8787";
        for uri in [
            "",
            "not a url",
            "https://example.com/",
            "https://evil.test/sandbox/html/abc123",
            "http://127.0.0.1:8788/sandbox/html/abc123",
            "https://127.0.0.1:8787/sandbox/html/abc123",
            "http://127.0.0.1:8787/",
            "http://127.0.0.1:8787/api/v1/service",
            "http://127.0.0.1:8787/sandbox/html/",
            "http://127.0.0.1:8787/sandbox/html/abc/def",
            "http://127.0.0.1:8787/sandbox/html/abc/",
            "http://127.0.0.1:8787/sandbox/html/../api/v1/files",
            "http://127.0.0.1:8787/sandbox/html/a/../b",
            "http://127.0.0.1:8787/sandbox/html/%2e%2e/api/v1/files",
            "http://127.0.0.1:8787/sandbox/html/abc?exfil=1",
            "http://127.0.0.1:8787/sandbox/html/abc#frag",
            "http://user@127.0.0.1:8787/sandbox/html/abc",
            "http://tauri.localhost.evil.com/index.html",
            "http://tauri.localhost:9999/index.html",
            "http://user@tauri.localhost/index.html",
            "about:blank?exfil=1",
            "about:srcdoc#frag",
            "about:settings",
            "javascript:alert(1)",
            "data:text/html,<h1>pwn</h1>",
            "blob:http://127.0.0.1:8787/00000000-0000-0000-0000-000000000000",
            "file:///C:/Windows/win.ini",
        ] {
            assert!(
                !subframe_navigation_allowed(uri, origin),
                "expected denied subframe URI: {uri}"
            );
        }

        // Sandbox route must also be denied before an active backend origin is known.
        assert!(!subframe_navigation_allowed(
            "http://127.0.0.1:8787/sandbox/html/abc123",
            ""
        ));
        assert!(!subframe_navigation_allowed(
            "http://127.0.0.1:8787/sandbox/html/abc123",
            "http://127.0.0.1:8787/not-an-origin"
        ));
    }
}
