use std::ffi::OsString;

use serde_json::json;

use super::*;
use crate::{AcpLaunch, AcpMcpServer, ChannelLaunch, ChannelRuntime};

const SECRET: &str = "sk-live/secret+value=42";

fn secrets() -> Vec<String> {
    vec![SECRET.into(), "short".into()]
}

#[test]
fn launch_values_are_replaced_in_literal_json_and_url_encoded_forms() {
    let json = serde_json::to_string(SECRET).unwrap();
    let escaped = &json[1..json.len() - 1];
    for text in [
        format!("upstream rejected {SECRET}"),
        format!("body {{\"key\":\"{}\"}}", escaped.replace('/', "\\/")),
        format!("url https://host/?k={}", "sk-live%2Fsecret%2Bvalue%3D42"),
        format!("url https://host/?k={}", "sk-live%2fsecret%2bvalue%3d42"),
    ] {
        let scrubbed = scrub(&text, &secrets());
        assert!(scrubbed.contains(HIDDEN), "{text} -> {scrubbed}");
        assert!(!scrubbed.contains("secret+value") && !scrubbed.contains("secret%2"));
    }
    // Values too short to be credentials stay ordinary words.
    assert_eq!(scrub("a short reason", &secrets()), "a short reason");
}

#[test]
fn control_sequences_and_characters_are_removed_and_line_endings_normalized() {
    let text = "\u{1b}[31mred\u{1b}[0m\r\nnext\rlast\u{7}\u{0}\t\u{1b}]0;title\u{7}tail\u{1b}]8;;x\u{1b}\\end\u{1b}x";
    assert_eq!(clean(text), "red\nnext\nlast\ttailendx");
}

#[test]
fn json_error_bodies_are_unwrapped_including_nested_strings() {
    let r4 =
        r#"{"error":{"message":"my-workbuddy-free: 非法模型","type":"invalid_request_error"}}"#;
    assert_eq!(
        prepare(r4, &[]),
        "my-workbuddy-free: 非法模型 (invalid_request_error)"
    );
    let nested = r#"API Error: 400 {"type":"error","error":{"type":"invalid_request_error","message":"{\"error\":{\"message\":\"model x not found\",\"code\":404}}"}}"#;
    assert_eq!(
        prepare(nested, &[]),
        "API Error: 400 model x not found (404) (invalid_request_error)"
    );
    assert_eq!(
        prepare(r#"{"error":"plain text reason"}"#, &[]),
        "plain text reason"
    );
    assert_eq!(
        prepare(r#"[{"message":"first"},"second"]"#, &[]),
        "first\nsecond"
    );
    // Not an error shape, or not JSON: kept verbatim (after normalization).
    assert_eq!(prepare(r#"{"other":1}"#, &[]), r#"{"other":1}"#);
    assert_eq!(prepare("broken {json", &[]), "broken {json");
    assert_eq!(unwrap_json("{}", 0), "{}");
    // A decoded value is scrubbed again, and blank runs collapse.
    let encoded = format!(r#"{{"message":"key {SECRET}\n\n\n\nnext"}}"#);
    assert_eq!(
        prepare(&encoded, &secrets()),
        format!("key {HIDDEN}\n\nnext")
    );
}

#[test]
fn the_safety_bound_keeps_whole_lines_and_withholds_an_overlong_one() {
    assert_eq!(bound("short", 10), ("short".into(), false));
    assert_eq!(bound("one\ntwo\nthree", 8), ("one\ntwo".into(), true));
    assert_eq!(
        bound(&"x".repeat(32), 8),
        ("[过长的错误行已隐藏]".into(), true)
    );
}

#[test]
fn classification_groups_reasons_without_changing_the_failure() {
    for (text, category) in [
        ("401 Unauthorized", TurnErrorCategory::AuthRequired),
        (
            "Invalid API key · Please run /login",
            TurnErrorCategory::AuthRequired,
        ),
        ("认证失败，请登录", TurnErrorCategory::AuthRequired),
        ("insufficient_quota", TurnErrorCategory::QuotaExceeded),
        ("账户余额不足", TurnErrorCategory::QuotaExceeded),
        ("429 Too Many Requests", TurnErrorCategory::RateLimited),
        ("请求过于频繁", TurnErrorCategory::RateLimited),
        (
            "my-workbuddy-free: 非法模型 (invalid_request_error)",
            TurnErrorCategory::ModelUnavailable,
        ),
        (
            "The model `x` does not exist",
            TurnErrorCategory::ModelUnavailable,
        ),
        ("529 overloaded_error", TurnErrorCategory::UpstreamTransient),
        ("request timed out", TurnErrorCategory::UpstreamTransient),
        ("服务繁忙", TurnErrorCategory::UpstreamTransient),
        ("tool crashed", TurnErrorCategory::Other),
        // A status code inside a longer number is not that status.
        ("request 14010 ended", TurnErrorCategory::Other),
    ] {
        assert_eq!(classify(text), category, "{text}");
    }
    assert_eq!(
        TurnErrorCategory::ModelUnavailable.as_str(),
        "model_unavailable"
    );
    for category in [
        TurnErrorCategory::AuthRequired,
        TurnErrorCategory::QuotaExceeded,
        TurnErrorCategory::RateLimited,
        TurnErrorCategory::UpstreamTransient,
        TurnErrorCategory::Other,
    ] {
        assert!(!category.as_str().is_empty());
    }
    for source in [
        TurnErrorSource::Native,
        TurnErrorSource::Stderr,
        TurnErrorSource::None,
    ] {
        assert!(!source.as_str().is_empty());
    }
}

#[test]
fn native_error_kinds_give_category_hints() {
    for (info, category) in [
        (json!("unauthorized"), Some(TurnErrorCategory::AuthRequired)),
        (
            json!({"httpConnectionFailed":{"httpStatusCode":401}}),
            Some(TurnErrorCategory::AuthRequired),
        ),
        (
            json!("usageLimitExceeded"),
            Some(TurnErrorCategory::QuotaExceeded),
        ),
        (
            json!("sessionBudgetExceeded"),
            Some(TurnErrorCategory::QuotaExceeded),
        ),
        (
            json!({"responseStreamConnectionFailed":{"httpStatusCode":429}}),
            Some(TurnErrorCategory::RateLimited),
        ),
        (
            json!("serverOverloaded"),
            Some(TurnErrorCategory::UpstreamTransient),
        ),
        (
            json!({"responseStreamDisconnected":{"httpStatusCode":null}}),
            Some(TurnErrorCategory::UpstreamTransient),
        ),
        (
            json!({"httpConnectionFailed":{"httpStatusCode":503}}),
            Some(TurnErrorCategory::UpstreamTransient),
        ),
        (json!("badRequest"), None),
        (json!({"a":1,"b":2}), None),
        (json!(7), None),
    ] {
        assert_eq!(codex_hint(&info), category, "{info}");
    }
    assert_eq!(
        claude_hint("authentication_failed"),
        Some(TurnErrorCategory::AuthRequired)
    );
    assert_eq!(
        claude_hint("billing_error"),
        Some(TurnErrorCategory::QuotaExceeded)
    );
    assert_eq!(
        claude_hint("rate_limit"),
        Some(TurnErrorCategory::RateLimited)
    );
    assert_eq!(
        claude_hint("server_error"),
        Some(TurnErrorCategory::UpstreamTransient)
    );
    assert_eq!(claude_hint("invalid_request"), None);
}

#[test]
fn the_terminal_report_wins_and_inherits_missing_text_and_hints() {
    let mut failure = TurnFailure::default();
    failure.begin("turn");
    failure.note(
        "turn",
        Draft::new("retry", Rank::Retrying)
            .message(Some("reconnecting".into()))
            .hint(Some(TurnErrorCategory::UpstreamTransient)),
    );
    failure.note(
        "turn",
        Draft::new("notified", Rank::Notified)
            .message(Some("quota exhausted".into()))
            .hint(None),
    );
    // A lower rank never replaces a higher one.
    failure.note(
        "turn",
        Draft::new("late-retry", Rank::Retrying).message(Some("ignored".into())),
    );
    failure.note("other", Draft::new("foreign", Rank::Terminal));
    failure.note("turn", Draft::new("terminal", Rank::Terminal).message(None));
    let error = failure.finish("turn", "fallback", &[]);
    assert_eq!(error.code, "terminal");
    assert_eq!(error.message.as_deref(), Some("quota exhausted"));
    assert_eq!(error.source, TurnErrorSource::Native);
    // The retried transient hint does not describe the final failure.
    assert_eq!(error.category, TurnErrorCategory::QuotaExceeded);
    assert!(!error.truncated);
    assert!(format!("{error:?}").contains("<redacted>"));
    assert!(!format!("{error:?}").contains("quota"));

    failure.begin("hinted");
    failure.note(
        "hinted",
        Draft::new("notified", Rank::Notified).hint(Some(TurnErrorCategory::AuthRequired)),
    );
    failure.note(
        "hinted",
        Draft::new("terminal", Rank::Terminal).message(Some("request failed".into())),
    );
    let error = failure.finish("hinted", "fallback", &[]);
    assert_eq!(error.category, TurnErrorCategory::AuthRequired);
    assert_eq!(error.message.as_deref(), Some("request failed"));
}

#[test]
fn stderr_is_the_second_source_and_only_error_lines_of_this_turn_count() {
    let mut failure = TurnFailure::default();
    failure.stderr(b"error: before any turn\n");
    failure.begin("turn");
    failure.stderr(b"progress 10%\n");
    failure.stderr(format!("\u{1b}[31mError: upstream 503 for {SECRET}\u{1b}[0m\r\n").as_bytes());
    failure.note(
        "turn",
        Draft::new("terminal", Rank::Terminal).message(Some("  ".into())),
    );
    let error = failure.finish("turn", "fallback", &secrets());
    assert_eq!(error.code, "terminal");
    assert_eq!(error.source, TurnErrorSource::Stderr);
    assert_eq!(
        error.message.as_deref(),
        Some(format!("Error: upstream 503 for {HIDDEN}").as_str())
    );
    assert_eq!(error.category, TurnErrorCategory::UpstreamTransient);

    // Nothing meaningful: only the fallback code names the failure path.
    failure.begin("silent");
    failure.stderr(b"Loading plugins...\n");
    let error = failure.finish("silent", "fallback_code", &[]);
    assert_eq!(
        (error.code, error.source, error.message, error.category),
        (
            "fallback_code",
            TurnErrorSource::None,
            None,
            TurnErrorCategory::Other
        )
    );
    // Evidence of a different turn is never used.
    failure.begin("first");
    failure.stderr(b"fatal: first turn\n");
    let error = failure.finish("second", "fallback", &[]);
    assert_eq!(error.source, TurnErrorSource::None);
    failure.begin("cleared");
    failure.stderr(b"error: cleared\n");
    failure.clear("other");
    failure.clear("cleared");
    assert_eq!(
        failure.finish("cleared", "fallback", &[]).source,
        TurnErrorSource::None
    );
}

#[test]
fn the_stderr_window_is_bounded_and_starts_at_a_line() {
    let mut failure = TurnFailure::default();
    failure.begin("turn");
    let filler = format!("error: {}\n", "x".repeat(1000));
    for _ in 0..40 {
        failure.stderr(filler.as_bytes());
    }
    failure.stderr(b"error: newest line\n");
    assert!(failure.stderr.len() <= STDERR_WINDOW);
    assert!(failure.stderr.starts_with(b"error: "));
    let error = failure.finish("turn", "fallback", &[]);
    let message = error.message.unwrap();
    assert_eq!(message.lines().count(), STDERR_LINES);
    assert!(message.ends_with("error: newest line"));
}

#[test]
fn an_overlong_native_reason_is_bounded_and_marked_truncated() {
    let mut failure = TurnFailure::default();
    failure.begin("turn");
    let text = (0..4000)
        .map(|index| format!("error line {index}"))
        .collect::<Vec<_>>()
        .join("\n");
    failure.note(
        "turn",
        Draft::new("terminal", Rank::Terminal).message(Some(text)),
    );
    let error = failure.finish("turn", "fallback", &[]);
    assert!(error.truncated);
    assert!(error.message.unwrap().len() <= MESSAGE_MAX);
}

#[test]
fn launch_secrets_cover_the_environment_bridge_and_url_passwords() {
    let mut launch = AcpLaunch::new("agent");
    launch.mcp_servers.push(AcpMcpServer {
        name: "prismlab".into(),
        command: "bridge".into(),
        args: vec![],
        env: vec![("PRISMLAB_BRIDGE_TOKEN".into(), "bridge-token-value".into())],
    });
    let plan = ChannelLaunch {
        lab_session: prismlab_domain::SessionId::new("session").unwrap(),
        attempt: "attempt".into(),
        instance: prismlab_domain::InstanceId::new("instance").unwrap(),
        runtime: ChannelRuntime::Acp(launch),
        runtime_version: "1".into(),
        executable: "agent".into(),
        arguments: vec![],
        environment: vec![(
            OsString::from("PROXY"),
            OsString::from("https://user:pa55word-xyz@proxy.example/path"),
        )],
        cwd: "work".into(),
        private_state: "private".into(),
        resume_native: None,
        codex_thread_options: serde_json::Map::new(),
        limits: Default::default(),
    };
    let values = launch_secrets(&plan);
    assert!(values.contains(&"bridge-token-value".to_owned()));
    assert!(values.contains(&"pa55word-xyz".to_owned()));
    assert_eq!(
        scrub("proxy said pa55word-xyz", &values),
        format!("proxy said {HIDDEN}")
    );
    assert_eq!(url_password("https://user@host"), None);
    assert_eq!(url_password("https://user:@host"), None);
    assert_eq!(url_password("no url"), None);
}
#[test]
fn structured_errors_keep_only_names_messages_status_and_response_bodies() {
    let opencode = json!({"name":"APIError","data":{
        "message":"model \"m\" is set not to be served by any account or key",
        "statusCode":403,"isRetryable":false,
        "responseHeaders":{"x-session-id":"HEADER-ID"},
        "responseBody":"{\"error\":{\"message\":\"not allowed\",\"type\":\"permission_error\"}}",
        "url":"https://host/?key=HEADER-KEY"}});
    let text = error_text(&opencode).unwrap();
    assert_eq!(
        text,
        "APIError: model \"m\" is set not to be served by any account or key (HTTP 403)\nnot allowed (permission_error)"
    );
    assert!(!text.contains("HEADER"));
    assert_eq!(classify(&text), TurnErrorCategory::ModelUnavailable);
    assert!(!retryable(&opencode));
    assert!(retryable(&json!({"isRetryable":true})));
    assert!(retryable(&json!({"data":{"isRetryable":true}})));
    // Plain strings, nested error strings, and duplicate or empty lines.
    assert_eq!(error_text(&json!("plain")).as_deref(), Some("plain"));
    assert_eq!(
        error_text(&json!({"message":"outer","error":"outer"})).as_deref(),
        Some("outer")
    );
    assert_eq!(
        error_text(&json!({"name":"Error","detail":"d","cause":{"status":502}})).as_deref(),
        Some("d\n(HTTP 502)")
    );
    assert_eq!(
        error_text(&json!({"name":"OnlyName"})).as_deref(),
        Some("OnlyName")
    );
    assert_eq!(error_text(&json!({"code":7})), None);
    assert_eq!(error_text(&json!(null)), None);
    assert_eq!(
        error_lines("ok\nError: one\n\nfatal two").as_deref(),
        Some("Error: one\nfatal two")
    );
    assert_eq!(error_lines("all fine"), None);
}

#[test]
fn a_forbidden_model_is_unavailable_and_other_forbidden_requests_need_auth() {
    for (text, category) in [
        (
            "model x is set not to be served by any account or key",
            TurnErrorCategory::ModelUnavailable,
        ),
        (
            "403: model access denied",
            TurnErrorCategory::ModelUnavailable,
        ),
        (
            "model y (permission_error)",
            TurnErrorCategory::ModelUnavailable,
        ),
        ("403 Forbidden", TurnErrorCategory::AuthRequired),
        (
            "request failed (permission_error)",
            TurnErrorCategory::AuthRequired,
        ),
    ] {
        assert_eq!(classify(text), category, "{text}");
    }
}
