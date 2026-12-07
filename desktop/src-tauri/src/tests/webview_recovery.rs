use std::{
    fs,
    time::{Duration, Instant, UNIX_EPOCH},
};

use crate::{
    is_local_tauri_url, local_app_url,
    webview_recovery::{
        MAX_RELOADS_PER_WINDOW, ProcessFailedKind, ProcessFailedReason, RecoveryDecision,
        RecoveryTarget, RecoveryThrottle, THROTTLE_WINDOW, append_bounded_log, decide_recovery,
        format_diagnostic_line, format_event_error_line, format_utc_timestamp,
        select_recovery_target,
    },
};

#[test]
fn recovery_throttle_enforces_three_reloads_per_sixty_second_sliding_window() {
    let mut throttle = RecoveryThrottle::default();
    let t0 = Instant::now();

    for (idx, offset_secs) in [(1, 0), (2, 10), (3, 20)] {
        let outcome = throttle.record_at(t0 + Duration::from_secs(offset_secs));
        assert!(outcome.allowed);
        assert_eq!(outcome.recent_reloads, idx);
        assert_eq!(outcome.max_reloads, MAX_RELOADS_PER_WINDOW);
    }

    // 4th attempt inside the 60s window is denied and must not push a new timestamp.
    let denied = throttle.record_at(t0 + Duration::from_secs(30));
    assert!(!denied.allowed);
    assert_eq!(denied.recent_reloads, 3);

    // Still denied 1ms before the oldest reload expires.
    let still_denied = throttle.record_at(t0 + THROTTLE_WINDOW - Duration::from_millis(1));
    assert!(!still_denied.allowed);
    assert_eq!(still_denied.recent_reloads, 3);

    // At exactly t0 + 60s, the t=0s reload expires so one reload is allowed again.
    let recovered = throttle.record_at(t0 + THROTTLE_WINDOW);
    assert!(recovered.allowed);
    assert_eq!(recovered.recent_reloads, 3);

    // Immediately after that, window holds [10s, 20s, 60s], so t=61s is denied.
    assert!(!throttle.record_at(t0 + Duration::from_secs(61)).allowed);

    // At t=70s, the t=10s reload expires.
    assert!(throttle.record_at(t0 + Duration::from_secs(70)).allowed);

    // After the entire window elapses with no crashes, the counter resets cleanly to 1/3.
    let fresh = throttle.record_at(t0 + Duration::from_secs(200));
    assert!(fresh.allowed);
    assert_eq!(fresh.recent_reloads, 1);

    // Zero-cap throttle always denies.
    let mut zero = RecoveryThrottle::new(0, THROTTLE_WINDOW);
    assert!(!zero.record_at(t0).allowed);
}

#[test]
fn renderer_browser_and_unresponsive_failures_trigger_bounded_auto_reload() {
    let mut throttle = RecoveryThrottle::default();
    let now = Instant::now();

    // Non-fatal / self-recovering process failures log cleanly without disrupting the page
    // or consuming reload budget.
    for kind in [
        ProcessFailedKind::FrameRenderProcessExited,
        ProcessFailedKind::UtilityProcessExited,
        ProcessFailedKind::SandboxHelperProcessExited,
        ProcessFailedKind::PpapiPluginProcessExited,
        ProcessFailedKind::PpapiBrokerProcessExited,
        ProcessFailedKind::UnknownProcessExited,
        ProcessFailedKind::Other(99),
    ] {
        assert!(!kind.should_auto_reload());
        assert_eq!(
            decide_recovery(kind, None, false, &mut throttle, now),
            RecoveryDecision::LogOnly
        );
    }

    // All 3 reload slots are available for RenderProcessExited / BrowserProcessExited /
    // RenderProcessUnresponsive.
    assert!(ProcessFailedKind::RenderProcessExited.should_auto_reload());
    assert!(ProcessFailedKind::BrowserProcessExited.should_auto_reload());
    assert!(ProcessFailedKind::RenderProcessUnresponsive.should_auto_reload());
    assert_eq!(
        decide_recovery(
            ProcessFailedKind::RenderProcessExited,
            None,
            false,
            &mut throttle,
            now
        ),
        RecoveryDecision::Reload {
            recent_reloads: 1,
            max_reloads: 3,
        }
    );
    assert_eq!(
        decide_recovery(
            ProcessFailedKind::BrowserProcessExited,
            None,
            false,
            &mut throttle,
            now + Duration::from_secs(5)
        ),
        RecoveryDecision::Reload {
            recent_reloads: 2,
            max_reloads: 3,
        }
    );
    assert_eq!(
        decide_recovery(
            ProcessFailedKind::RenderProcessUnresponsive,
            Some(ProcessFailedReason::Unresponsive),
            false,
            &mut throttle,
            now + Duration::from_secs(10)
        ),
        RecoveryDecision::Reload {
            recent_reloads: 3,
            max_reloads: 3,
        }
    );
    assert_eq!(
        decide_recovery(
            ProcessFailedKind::RenderProcessUnresponsive,
            Some(ProcessFailedReason::Unresponsive),
            false,
            &mut throttle,
            now + Duration::from_secs(15)
        ),
        RecoveryDecision::Throttled {
            recent_reloads: 3,
            max_reloads: 3,
        }
    );
}

#[test]
fn gpu_process_exit_reloads_on_oom_or_repeated_exits_within_window() {
    let now = Instant::now();
    let mut throttle = RecoveryThrottle::default();
    assert!(!ProcessFailedKind::GpuProcessExited.should_auto_reload());

    // A single transient non-OOM GPU exit logs only and does not consume reload budget.
    assert_eq!(
        decide_recovery(
            ProcessFailedKind::GpuProcessExited,
            Some(ProcessFailedReason::Crashed),
            false,
            &mut throttle,
            now,
        ),
        RecoveryDecision::LogOnly
    );

    // An isolated GPU exit after the 60s window expires is still treated as a first exit.
    let after_window = now + THROTTLE_WINDOW;
    assert_eq!(
        decide_recovery(
            ProcessFailedKind::GpuProcessExited,
            Some(ProcessFailedReason::Crashed),
            false,
            &mut throttle,
            after_window,
        ),
        RecoveryDecision::LogOnly
    );

    // A second GPU exit inside 60s indicates a wedged GPU swapchain and triggers bounded reload.
    assert_eq!(
        decide_recovery(
            ProcessFailedKind::GpuProcessExited,
            Some(ProcessFailedReason::Crashed),
            false,
            &mut throttle,
            after_window + Duration::from_secs(10),
        ),
        RecoveryDecision::Reload {
            recent_reloads: 1,
            max_reloads: 3,
        }
    );

    // Even a first GPU exit caused by OutOfMemory triggers immediate bounded reload.
    let mut oom_throttle = RecoveryThrottle::default();
    for idx in 1..=3 {
        assert_eq!(
            decide_recovery(
                ProcessFailedKind::GpuProcessExited,
                Some(ProcessFailedReason::OutOfMemory),
                false,
                &mut oom_throttle,
                now + Duration::from_secs(idx as u64),
            ),
            RecoveryDecision::Reload {
                recent_reloads: idx,
                max_reloads: 3,
            }
        );
    }
    assert_eq!(
        decide_recovery(
            ProcessFailedKind::GpuProcessExited,
            Some(ProcessFailedReason::OutOfMemory),
            false,
            &mut oom_throttle,
            now + Duration::from_secs(4),
        ),
        RecoveryDecision::Throttled {
            recent_reloads: 3,
            max_reloads: 3,
        }
    );
}

#[test]
fn exiting_skips_recovery_without_consuming_throttle() {
    let mut throttle = RecoveryThrottle::default();
    let now = Instant::now();

    assert_eq!(
        decide_recovery(
            ProcessFailedKind::RenderProcessExited,
            None,
            true,
            &mut throttle,
            now
        ),
        RecoveryDecision::SkipExiting
    );
    assert_eq!(
        decide_recovery(
            ProcessFailedKind::GpuProcessExited,
            Some(ProcessFailedReason::OutOfMemory),
            true,
            &mut throttle,
            now
        ),
        RecoveryDecision::SkipExiting
    );
    assert_eq!(
        decide_recovery(
            ProcessFailedKind::RenderProcessExited,
            None,
            false,
            &mut throttle,
            now
        ),
        RecoveryDecision::Reload {
            recent_reloads: 1,
            max_reloads: 3,
        }
    );
}

#[test]
fn recovery_target_always_reloads_local_tauri_app_without_token_in_url() {
    let expected = local_app_url();

    match select_recovery_target(false) {
        RecoveryTarget::Bootstrap(url) => {
            assert_eq!(url, expected);
            assert!(is_local_tauri_url(&url));
            assert!(url.fragment().is_none());
            assert!(url.query().is_none());
            assert!(!url.as_str().contains("token"));
        }
        other => panic!("expected bootstrap target before connect, got {other:?}"),
    }

    match select_recovery_target(true) {
        RecoveryTarget::Workbench(url) => {
            assert_eq!(url, expected);
            assert!(is_local_tauri_url(&url));
            assert!(url.fragment().is_none());
            assert!(url.query().is_none());
            assert!(!url.as_str().contains("token"));
        }
        other => panic!("expected workbench local-app target, got {other:?}"),
    }
}

#[test]
fn diagnostic_format_and_bounded_log_keep_newest_complete_lines_under_cap() {
    assert_eq!(format_utc_timestamp(UNIX_EPOCH), "1970-01-01T00:00:00Z");
    // 2024-02-29T12:34:56Z (leap day)
    assert_eq!(
        format_utc_timestamp(UNIX_EPOCH + Duration::from_secs(1_709_210_096)),
        "2024-02-29T12:34:56Z"
    );

    let line = format_diagnostic_line(
        UNIX_EPOCH + Duration::from_secs(1_709_210_096),
        ProcessFailedKind::RenderProcessExited,
        Some(ProcessFailedReason::OutOfMemory),
        Some(39),
        "reloading_workbench",
        Some((1, 3)),
    );
    assert_eq!(
        line,
        "2024-02-29T12:34:56Z webview2_process_failed kind=RenderProcessExited reason=OutOfMemory exit_code=39 action=reloading_workbench reloads=1/3"
    );
    assert!(!line.contains("token"));
    assert!(!line.contains("127.0.0.1"));

    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("desktop-webview-recovery.log");

    // Append 10 lines with a tight 90-byte cap to exercise bounded trimming.
    for i in 0..10 {
        let entry = format!("2024-02-29T12:34:{i:02}Z event={i}\nignored");
        append_bounded_log(&log, &entry, 90).unwrap();
        let bytes = fs::read(&log).unwrap();
        assert!(bytes.len() <= 90, "log exceeded cap: {}", bytes.len());
    }

    let content = fs::read_to_string(&log).unwrap();
    let lines: Vec<_> = content.lines().collect();
    assert!(!lines.is_empty());
    assert!(lines.last().unwrap().contains("event=9 ignored"));
    assert!(!content.contains("event=0"));
    assert!(!dir.path().join("desktop-webview-recovery.log.tmp").exists());

    // Single entry larger than cap still truncates cleanly on a UTF-8 boundary.
    append_bounded_log(&log, &"啊".repeat(40), 20).unwrap();
    let truncated = fs::read_to_string(&log).unwrap();
    assert!(truncated.len() <= 20);
    assert!(truncated.ends_with('\n'));
}

#[test]
fn event_error_diagnostic_line_sanitizes_urls_tokens_and_newlines() {
    let line = format_event_error_line(
        UNIX_EPOCH + Duration::from_secs(1_709_210_096),
        "webview2_recovery_install_failed",
        "add_process_failed",
        "COM 0x80004005\nwhile visiting http://127.0.0.1:43210/#token=secret",
    );
    assert_eq!(
        line,
        "2024-02-29T12:34:56Z webview2_recovery_install_failed stage=add_process_failed detail=COM 0x80004005 while visiting"
    );
    assert!(!line.contains("token"));
    assert!(!line.contains("127.0.0.1"));
    assert!(!line.contains('\n'));
}
