use serde_json::json;

use super::{
    FinalText, MAX_OPTIONS, MAX_RESULT_BYTES, PermissionOptions, acp_diagnostic_text,
    acp_error_text, acp_refusal_text, acp_stderr_summary, agent_info, automatic_auth_method,
    grok_session_notification, normalize_raw_input, tool_text, valid_identifier, valid_name,
    without_vendor_fields,
};

#[test]
fn raw_input_normalizes_encoded_objects_and_preserves_opaque_values() {
    let object = json!({"command":"echo safe", "additionalPermissions":{"network":false}});
    assert_eq!(normalize_raw_input(&object, false), object);
    assert_eq!(
        normalize_raw_input(&json!(object.to_string()), false),
        object
    );
    for input in [
        json!("echo safe"),
        json!(["a", "b"]),
        json!(42),
        json!(true),
        json!(null),
    ] {
        assert_eq!(normalize_raw_input(&input, false), json!({"input": input}));
    }
    // Parsing must not repair malicious arguments into apparently safe ones.
    for input in [
        json!({"command":["echo", 7]}),
        json!({"command":"echo\u{1b}[31m hidden", "additionalPermissions":"all"}),
        json!({"_meta":{"argument":"retained"}, "command":null}),
    ] {
        assert_eq!(normalize_raw_input(&json!(input.to_string()), false), input);
    }
    let malformed = json!("{\"command\":\"echo\", broken}");
    assert_eq!(
        normalize_raw_input(&malformed, false),
        json!({"input": malformed})
    );
}

#[test]
fn antigravity_aliases_survive_generic_raw_input_normalization() {
    let input = json!({"CommandLine":"echo hello", "WorkingDirectory":"/work"});
    for input in [input.clone(), json!(input.to_string())] {
        let normalized = normalize_raw_input(&input, true);
        assert_eq!(normalized["command"], "echo hello");
        assert_eq!(normalized["cwd"], "/work");
        assert_eq!(normalized["CommandLine"], "echo hello");
    }
    let input = json!({"command":42, "CommandLine":"echo hello"});
    assert_eq!(normalize_raw_input(&input, true)["command"], 42);
}

#[test]
fn codebuddy_refusal_retains_native_authentication_reason() {
    use super::super::turn_error::classify;
    use crate::TurnErrorCategory;
    for result in [
        json!({"stopReason":"refusal", "_meta":{"codebuddy.ai/errorMessage":"401 Unauthorized: sign in", "reason":""}}),
        json!({"stopReason":"refusal", "errorMessage":"Unauthorized: login required"}),
    ] {
        let reason = acp_refusal_text(&result).unwrap();
        assert_eq!(classify(&reason), TurnErrorCategory::AuthRequired);
        assert!(reason.contains("Unauthorized"));
    }
    assert_eq!(
        acp_refusal_text(&json!({"_meta":{"reason":"native refusal"}})).as_deref(),
        Some("native refusal")
    );
    assert!(acp_refusal_text(&json!({"errorMessage":{"api_key":"hidden"}})).is_none());
}

#[test]
fn rpc_errors_keep_login_instruction_code_and_safe_nested_detail() {
    let text = acp_error_text(-32000, &json!({
        "message":"Run cmd login", "data":{"message":"Authentication required", "headers":{"Authorization":"do-not-copy"}}
    })).unwrap();
    let text = acp_diagnostic_text(&text, &[]).unwrap();
    assert!(text.contains("Run cmd login (JSON-RPC -32000)"));
    assert!(text.contains("Authentication required"));
    assert!(!text.contains("do-not-copy"));
}

#[test]
fn stderr_tail_keeps_tracebacks_profile_errors_and_resource_errors() {
    let traceback = (0..11)
        .map(|index| format!("  File source{index}.py, line 1\n"))
        .collect::<String>();
    let text = acp_stderr_summary(
        format!("{traceback}ModuleNotFoundError: No module named 'vibe'\n").as_bytes(),
        &[],
    )
    .unwrap();
    assert!(text.ends_with("ModuleNotFoundError: No module named 'vibe'"));
    assert!(text.lines().count() <= 8 && text.len() <= 512);
    assert!(!text.contains("source0.py"));
    for message in ["profile \"acp\" does not exist", "os error 1455"] {
        assert_eq!(
            acp_stderr_summary(message.as_bytes(), &[]).as_deref(),
            Some(message)
        );
    }
}

#[test]
fn diagnostic_redaction_precedes_limits_and_strips_terminal_controls() {
    let secret = "synthetic-private-token-12345".to_owned();
    let text = format!(
        "\u{1b}[31merror\u{1b}[0m api_key=other-private-key\nAuthorization: Bearer third-private-key\n{secret}\u{7}"
    );
    for safe in [
        acp_diagnostic_text(&text, std::slice::from_ref(&secret)).unwrap(),
        acp_stderr_summary(text.as_bytes(), std::slice::from_ref(&secret)).unwrap(),
    ] {
        for denied in [
            secret.as_str(),
            "other-private-key",
            "third-private-key",
            "\u{1b}",
            "\u{7}",
        ] {
            assert!(!safe.contains(denied), "{safe}");
        }
        assert!(safe.len() <= 512);
    }
    let long = format!("Error: {}", "长".repeat(500));
    assert!(acp_diagnostic_text(&long, &[]).unwrap().len() <= 512);
    assert!(acp_stderr_summary(long.as_bytes(), &[]).unwrap().len() <= 512);
}

#[test]
fn grok_routes_both_session_notification_spellings() {
    for method in [
        "x.ai/session/update",
        "_x.ai/session/update",
        "x.ai/session_notification",
        "_x.ai/session_notification",
    ] {
        assert!(grok_session_notification(method));
    }
    assert!(!grok_session_notification("other/session_notification"));
}

fn option(id: &str, kind: &str) -> serde_json::Value {
    json!({"optionId": id, "name": id, "kind": kind})
}

#[test]
fn permission_options_grant_only_once_and_prefer_one_time_rejection() {
    let frozen = PermissionOptions::freeze(&json!([
        option("always", "allow_always"),
        option("custom-allow", "allow"),
        option("cancel", "cancel"),
        option("deny", "deny"),
        option("never", "reject_always"),
        option("deny-always", "deny_always"),
        option("reject", "reject_once"),
        option("once", "allow_once"),
        option("later-once", "allow_once"),
    ]))
    .unwrap();
    assert!(
        frozen.allow.is_none(),
        "multiple one-time choices are not an approval"
    );
    assert_eq!(frozen.deny.as_deref(), Some("reject"));
    assert_eq!(frozen.listed.len(), 9);

    for (options, deny) in [
        (
            json!([
                option("feedback", "reject_with_feedback"),
                option("c", "cancel")
            ]),
            Some("feedback"),
        ),
        (
            json!([option("d", "deny"), option("c", "cancel")]),
            Some("d"),
        ),
        (json!([option("c", "cancel")]), Some("c")),
        (
            json!([option("n", "reject_always"), option("x", "deny_always")]),
            None,
        ),
        (json!([option("o", "other"), {"optionId": "no-kind"}]), None),
    ] {
        let frozen = PermissionOptions::freeze(&options).unwrap();
        assert_eq!(frozen.deny.as_deref(), deny, "{options}");
        assert!(frozen.allow.is_none());
    }
}

#[test]
fn a_single_one_time_permission_is_still_available() {
    let frozen = PermissionOptions::freeze(&json!([
        option("always", "allow_always"),
        option("once", "allow_once"),
        option("no", "reject_once")
    ]))
    .unwrap();
    assert_eq!(frozen.allow.as_deref(), Some("once"));
}

#[test]
fn permission_options_reject_ambiguous_or_missing_identities() {
    let too_many: Vec<_> = (0..=MAX_OPTIONS)
        .map(|index| option(&format!("o{index}"), "reject_once"))
        .collect();
    for options in [
        json!(null),
        json!([]),
        json!(too_many),
        json!([option("same", "allow_once"), option("same", "reject_once")]),
        json!([{"kind": "allow_once"}]),
        json!([option("  ", "allow_once")]),
        json!([option("line\nbreak", "allow_once")]),
        json!([option(&"x".repeat(257), "allow_once")]),
    ] {
        assert!(PermissionOptions::freeze(&options).is_none(), "{options}");
    }
}

#[test]
fn vendor_fields_are_removed_everywhere_except_inside_raw_tool_data() {
    let cleaned = without_vendor_fields(&json!({
        "_meta": {"token": "secret"},
        "_x.ai/extra": "secret",
        "title": "kept",
        "content": [{"type": "text", "text": "kept", "_meta": {"token": "secret"}}],
        "nested": {"deep": {"_meta": "secret", "value": 1}},
        "rawInput": {"_meta": {"tool": "argument"}, "command": "echo"},
        "rawOutput": {"_private": true}
    }));
    assert_eq!(
        cleaned,
        json!({
            "title": "kept",
            "content": [{"type": "text", "text": "kept"}],
            "nested": {"deep": {"value": 1}},
            "rawInput": {"_meta": {"tool": "argument"}, "command": "echo"},
            "rawOutput": {"_private": true}
        })
    );
    assert_eq!(without_vendor_fields(&json!("plain")), json!("plain"));
}

#[test]
fn final_text_is_bounded_and_never_silently_truncated() {
    let mut text = FinalText::default();
    text.push("small");
    assert_eq!(text.text, "small");
    text.push(&"x".repeat(MAX_RESULT_BYTES));
    assert!(text.overflow && text.text.is_empty());
    text.push("more");
    assert!(text.overflow && text.text.is_empty());
}

#[test]
fn tool_text_uses_only_text_content_blocks() {
    assert_eq!(
        tool_text(&json!([
            {"type": "content", "content": {"type": "text", "text": "one"}},
            {"type": "diff", "path": "a", "oldText": "a", "newText": "b"},
            {"type": "content", "content": {"type": "image", "data": "AAAA"}},
            {"type": "terminal", "terminalId": "t"},
            {"type": "content", "content": {"type": "text", "text": "two"}}
        ])),
        "one\ntwo"
    );
    assert!(tool_text(&json!(null)).is_empty());
}

#[test]
fn agent_info_keeps_bounded_identifiers_and_defaults_missing_capabilities() {
    let methods: Vec<_> = (0..40)
        .map(|index| json!({"id": format!("m{index}")}))
        .collect();
    let info = agent_info(
        &json!({
            "protocolVersion": 1,
            "authMethods": methods,
            "agentInfo": {"name": "bad\u{7}name", "version": 7}
        }),
        1,
    );
    assert!(!info.load_session && !info.prompt_image && !info.mcp_http && !info.mcp_sse);
    assert_eq!(info.auth_methods.len(), 32);
    assert!(info.agent_name.is_none() && info.agent_version.is_none());
}

#[test]
fn launch_names_and_native_identifiers_are_validated() {
    for name in ["opencode", "kimi-code", "grok_build", "v1.2"] {
        assert!(valid_name(name), "{name}");
    }
    for name in ["", "with space", "slash/name", &"a".repeat(65)] {
        assert!(!valid_name(name), "{name}");
    }
    assert!(valid_identifier("Kimi Code CLI"));
    assert!(!valid_identifier(" "));
    assert!(!valid_identifier("tab\there"));
}

#[test]
fn grok_build_automatic_auth_supports_env_cached_token_and_byok_config() {
    let xai_and_cached = vec!["cached_token".to_owned(), "xai.api_key".to_owned()];
    let xai_only = vec!["xai.api_key".to_owned()];
    let device_only = vec!["xai.device_flow".to_owned()];

    assert_eq!(
        automatic_auth_method("grok-build", &xai_and_cached, true, false, None),
        Some("xai.api_key")
    );
    assert_eq!(
        automatic_auth_method("grok-build", &xai_and_cached, false, false, None),
        Some("cached_token")
    );
    assert_eq!(
        automatic_auth_method("grok-build", &xai_only, false, false, None),
        Some("xai.api_key")
    );
    assert_eq!(
        automatic_auth_method("grok-build", &device_only, false, false, None),
        None
    );
}

#[test]
fn antigravity_initialize_uses_standard_prismlab_identity_without_meta() {
    let launch = crate::AcpLaunch::new("antigravity");
    let (_, frame) = super::AcpState::start(&launch);
    assert_eq!(frame["method"], "initialize");
    assert_eq!(frame["params"]["clientInfo"]["name"], "prismlab");
    assert_eq!(frame["params"]["clientInfo"]["title"], "PrismLab");
    assert!(frame["params"].get("_meta").is_none());
}

#[test]
fn antigravity_minimum_supported_version_rejects_pre_1_5_1() {
    assert_eq!(
        super::antigravity::parse_semver("agy_acp_server_1.4.5"),
        Some((1, 4, 5))
    );
    assert_eq!(
        super::antigravity::parse_semver("agy 1.5.22 (stable)"),
        Some((1, 5, 22))
    );
    for unsupported in ["1.4.3", "1.4.5", "v1.4.5", "agy_acp_server_1.4.5", "1.5.0"] {
        assert!(
            super::antigravity::is_unsupported_version(unsupported),
            "{unsupported}"
        );
    }
    for supported in [
        "1.5.1",
        "1.5.14",
        "1.5.22",
        "v1.5.1-rc.1",
        "agy 1.5.22",
        "agy_acp_server_1.5.1",
        "unknown",
        "",
    ] {
        assert!(
            !super::antigravity::is_unsupported_version(supported),
            "{supported}"
        );
    }
}
