use super::*;

#[test]
fn informational_diagnostics_only_increment_a_bounded_counter() {
    let mut diagnostics = ChannelDiagnostics::default();
    for code in [
        "native_unknown_notification",
        "native_unsupported_request",
        "native_console_update_dropped",
        "native_subagent_event_unassociated",
        "native_reasoning_unassociated",
        "native_stderr_output",
        "acp_unknown_update",
        "acp_unknown_notification",
        "acp_vendor_notification_dropped",
        "pi_assistant_event_unassociated",
        "pi_unknown_event",
        "pi_extension_ui_notification_dropped",
    ] {
        for _ in 0..100 {
            assert!(diagnostics.observe(Some("turn"), code).is_none());
        }
    }
    assert_eq!(diagnostics.observed, 1200);
    assert!(diagnostics.notices.is_empty());
}

#[test]
fn actionable_categories_are_readable_and_deduplicated_per_turn() {
    let mut diagnostics = ChannelDiagnostics::default();
    let message = diagnostics
        .observe(Some("turn-1"), "native_protocol_error")
        .unwrap();
    assert!(message.contains("待核对") && !message.contains("native_"));
    assert!(
        diagnostics
            .observe(Some("turn-1"), "acp_protocol_error")
            .is_none()
    );
    assert!(
        diagnostics
            .observe(Some("turn-1"), "native_protocol_error")
            .is_none()
    );
    assert!(
        diagnostics
            .observe(Some("turn-2"), "native_protocol_error")
            .is_some()
    );
    assert_eq!(diagnostics.observed, 1);
    for code in [
        "acp_auth_required",
        "acp_initialize_failed",
        "acp_resume_failed",
        "native_control_write_failed",
        "native_mcp_approval_unresolved",
        "pi_abort_rejected",
        "pi_final_result_too_large",
        "acp_stop_refusal",
        "acp_stop_max_tokens",
        "native_turn_error",
        "pi_summary_tool_observed",
        "acp_model_registration_failed",
    ] {
        assert!(diagnostics.observe(Some("turn-2"), code).is_some());
        assert!(diagnostics.observe(Some("turn-2"), code).is_none());
    }
    assert!(diagnostics.observe(None, "acp_auth_required").is_some());
    assert!(diagnostics.observe(None, "acp_auth_required").is_none());
}

#[test]
fn unconfirmed_model_selection_explains_recovery_without_exposing_protocol_data() {
    for code in [
        "acp_model_selection_unsupported",
        "acp_model_configuration_invalid",
        "acp_model_unavailable",
        "acp_model_selection_rejected",
        "acp_model_selection_unconfirmed",
        "acp_model_selection_timeout",
    ] {
        let mut diagnostics = ChannelDiagnostics::default();
        let message = diagnostics.observe(None, code).unwrap();
        assert!(
            message.contains("已阻止新输入")
                && message.contains("模型 ID")
                && message.contains("使用配置模型")
        );
        assert!(!message.contains(code));
        assert!(diagnostics.observe(None, code).is_none());
    }
}

#[test]
fn amp_setup_failures_explain_the_missing_configuration_and_do_not_duplicate() {
    for code in [
        "acp_session_options_unsupported",
        "acp_session_options_rejected",
        "acp_session_options_unconfirmed",
        "acp_session_options_timeout",
    ] {
        let mut diagnostics = ChannelDiagnostics::default();
        let message = diagnostics.observe(None, code).unwrap();
        assert!(
            message.contains("已阻止新输入")
                && message.contains("amp-acp")
                && message.contains("已登录")
        );
        assert!(!message.contains(code));
        assert!(diagnostics.observe(None, code).is_none());
    }
}

#[test]
fn antigravity_unsupported_version_diagnostic_guides_upgrade_without_leaking_code() {
    let mut diagnostics = ChannelDiagnostics::default();
    let message = diagnostics
        .observe(None, "acp_antigravity_version_unsupported")
        .unwrap();
    assert!(message.contains("1.5.1") && message.contains("升级"));
    assert!(!message.contains("acp_antigravity_version_unsupported"));
    assert!(
        diagnostics
            .observe(None, "acp_antigravity_version_unsupported")
            .is_none()
    );
}
