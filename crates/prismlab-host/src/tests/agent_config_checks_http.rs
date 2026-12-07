use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    process::Command,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use super::*;

const KEY: &str = "synthetic-http-check-key";

#[derive(Debug, Clone)]
struct Captured {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

struct Reply {
    status: u16,
    body: Vec<u8>,
    length: Option<usize>,
    headers: Vec<(&'static str, String)>,
    header_delay: Duration,
    body_delay: Duration,
}

impl Reply {
    fn bytes(body: Vec<u8>) -> Self {
        Self {
            status: 200,
            length: Some(body.len()),
            body,
            headers: vec![("content-type", "application/json".into())],
            header_delay: Duration::ZERO,
            body_delay: Duration::ZERO,
        }
    }

    fn json(value: Value) -> Self {
        Self::bytes(serde_json::to_vec(&value).unwrap())
    }
}

struct Server {
    address: SocketAddr,
    captured: Arc<Mutex<Vec<Captured>>>,
    stopped: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    fn new(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let captured = Arc::new(Mutex::new(Vec::new()));
        let stopped = Arc::new(AtomicBool::new(false));
        let observed = captured.clone();
        let stop = stopped.clone();
        let thread = thread::spawn(move || {
            for reply in replies {
                let mut stream = loop {
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(error) => panic!("loopback accept failed: {error}"),
                    }
                };
                // Windows accepted sockets inherit the listener's nonblocking
                // mode. Only accept is polled; fixture request reads block.
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let request = capture(&mut stream);
                observed.lock().unwrap().push(request);
                thread::sleep(reply.header_delay);
                let mut head = format!("HTTP/1.1 {} Test\r\nConnection: close\r\n", reply.status);
                if let Some(length) = reply.length {
                    head.push_str(&format!("Content-Length: {length}\r\n"));
                }
                for (name, value) in reply.headers {
                    head.push_str(&format!("{name}: {value}\r\n"));
                }
                head.push_str("\r\n");
                if stream.write_all(head.as_bytes()).is_err() {
                    continue;
                }
                thread::sleep(reply.body_delay);
                let _ = stream.write_all(&reply.body);
            }
        });
        Self {
            address,
            captured,
            stopped,
            thread: Some(thread),
        }
    }

    fn url(&self) -> String {
        format!("http://{}/v1", self.address)
    }

    fn requests(&self) -> Vec<Captured> {
        self.captured.lock().unwrap().clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if let Err(error) = self.thread.take().unwrap().join()
            && !thread::panicking()
        {
            std::panic::resume_unwind(error);
        }
    }
}

fn capture(stream: &mut TcpStream) -> Captured {
    let mut bytes = Vec::new();
    let header_end = loop {
        let mut chunk = [0; 4096];
        let count = stream.read(&mut chunk).unwrap();
        assert_ne!(count, 0);
        bytes.extend_from_slice(&chunk[..count]);
        assert!(bytes.len() <= 128 * 1024);
        if let Some(offset) = bytes.windows(4).position(|value| value == b"\r\n\r\n") {
            break offset + 4;
        }
    };
    let head = std::str::from_utf8(&bytes[..header_end]).unwrap();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap().split_ascii_whitespace();
    let method = first.next().unwrap().to_owned();
    let path = first.next().unwrap().to_owned();
    let headers: BTreeMap<_, _> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let length = headers
        .get("content-length")
        .map_or(0, |value| value.parse().unwrap());
    while bytes.len() < header_end + length {
        let mut chunk = [0; 4096];
        let count = stream.read(&mut chunk).unwrap();
        assert_ne!(count, 0);
        bytes.extend_from_slice(&chunk[..count]);
        assert!(bytes.len() <= 128 * 1024);
    }
    Captured {
        method,
        path,
        headers,
        body: bytes[header_end..header_end + length].to_vec(),
    }
}

fn limits() -> HttpLimits {
    HttpLimits {
        total: Duration::from_secs(3),
        connect: Duration::from_secs(1),
        resolve: Duration::from_secs(1),
        max_bytes: 1024 * 1024,
        max_pages: 20,
        max_models: 5000,
    }
}

fn connection(server: &Server, protocol: ApiProtocol) -> CheckConnection {
    CheckConnection {
        protocol,
        auth: if protocol == ApiProtocol::AnthropicMessages {
            ApiAuthentication::XApiKey
        } else {
            ApiAuthentication::Bearer
        },
        base_url: server.url(),
        key: Some(KEY.into()),
        headers: Default::default(),
        http_proxy: None,
        default_model: None,
    }
}

fn completion(protocol: ApiProtocol) -> Value {
    match protocol {
        ApiProtocol::AnthropicMessages => json!({
            "type":"message", "role":"assistant", "model":"test-model", "stop_reason":"end_turn",
            "content":[{"type":"text","text":"hello"}]
        }),
        ApiProtocol::OpenaiResponses => json!({
            "object":"response", "status":"completed", "model":"test-model", "error":null,
            "output":[{"type":"message","role":"assistant","status":"completed",
                "content":[{"type":"output_text","text":"hello"}]}]
        }),
        ApiProtocol::OpenaiChat => json!({
            "object":"chat.completion", "model":"test-model",
            "choices":[{"finish_reason":"stop","message":{"role":"assistant","content":"hello"}}]
        }),
    }
}

#[test]
fn endpoint_paths_do_not_duplicate_anthropic_v1_or_rewrite_openai_bases() {
    for (base, protocol, kind, expected) in [
        (
            "https://example.test",
            ApiProtocol::AnthropicMessages,
            CheckKind::Models,
            "https://example.test/v1/models",
        ),
        (
            "https://example.test/v1/",
            ApiProtocol::AnthropicMessages,
            CheckKind::MinimalRequest,
            "https://example.test/v1/messages",
        ),
        (
            "https://example.test/custom",
            ApiProtocol::OpenaiResponses,
            CheckKind::Models,
            "https://example.test/custom/models",
        ),
        (
            "https://example.test/v1",
            ApiProtocol::OpenaiResponses,
            CheckKind::MinimalRequest,
            "https://example.test/v1/responses",
        ),
        (
            "https://example.test/v1",
            ApiProtocol::OpenaiChat,
            CheckKind::MinimalRequest,
            "https://example.test/v1/chat/completions",
        ),
    ] {
        assert_eq!(request_url(base, protocol, kind), expected);
    }
}

#[test]
fn configured_agent_disables_proxy_redirects_and_uses_verified_webpki_roots() {
    let limits = limits();
    let agent = configured_agent(limits);
    let config = agent.config();
    assert!(config.proxy().is_none());
    assert_eq!(config.max_redirects(), 0);
    assert!(!config.http_status_as_error());
    assert!(!config.tls_config().disable_verification());
    assert!(matches!(
        config.tls_config().root_certs(),
        RootCerts::WebPki
    ));
    assert_eq!(config.timeouts().global, Some(limits.total));
    assert_eq!(config.timeouts().connect, Some(limits.connect));
    assert_eq!(config.timeouts().resolve, Some(limits.resolve));
}

#[test]
fn all_protocols_send_exactly_one_minimal_post_without_tools_or_key_in_body() {
    for (protocol, path, token_field) in [
        (ApiProtocol::AnthropicMessages, "/v1/messages", "max_tokens"),
        (
            ApiProtocol::OpenaiResponses,
            "/v1/responses",
            "max_output_tokens",
        ),
        (
            ApiProtocol::OpenaiChat,
            "/v1/chat/completions",
            "max_tokens",
        ),
    ] {
        let server = Server::new(vec![Reply::json(completion(protocol))]);
        let result = run_http(
            &connection(&server, protocol),
            CheckKind::MinimalRequest,
            Some("test-model"),
            limits(),
        )
        .unwrap();
        assert_eq!(result.model.as_deref(), Some("test-model"));
        assert!(result.models.is_empty());
        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        let request = &requests[0];
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, path);
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        assert_eq!(body[token_field], 128);
        assert_eq!(body["stream"], false);
        assert_eq!(body["model"], "test-model");
        assert!(body.get("tools").is_none());
        assert!(!std::str::from_utf8(&request.body).unwrap().contains(KEY));
        assert_eq!(request.headers["accept-encoding"], "identity");
        if protocol == ApiProtocol::AnthropicMessages {
            assert_eq!(request.headers["x-api-key"], KEY);
            assert_eq!(request.headers["anthropic-version"], "2023-06-01");
            assert!(!request.headers.contains_key("authorization"));
        } else {
            assert_eq!(request.headers["authorization"], format!("Bearer {KEY}"));
            assert!(!request.headers.contains_key("x-api-key"));
        }
        if protocol == ApiProtocol::OpenaiResponses {
            assert_eq!(body["input"], "hi");
        } else {
            assert_eq!(body["messages"], json!([{"role":"user","content":"hi"}]));
        }
    }
}

#[test]
fn anthropic_bearer_and_explicit_anonymous_auth_do_not_add_other_headers() {
    for auth in [ApiAuthentication::Bearer, ApiAuthentication::None] {
        let server = Server::new(vec![Reply::json(json!({"data":[]}))]);
        let mut connection = connection(&server, ApiProtocol::AnthropicMessages);
        connection.auth = auth;
        if auth == ApiAuthentication::None {
            connection.key = None;
        }
        run_http(&connection, CheckKind::Models, None, limits()).unwrap();
        let request = &server.requests()[0];
        assert!(!request.headers.contains_key("x-api-key"));
        assert_eq!(
            request.headers.get("authorization"),
            (auth == ApiAuthentication::Bearer)
                .then(|| format!("Bearer {KEY}"))
                .as_ref()
        );
    }
}

#[test]
fn model_lists_use_get_and_return_only_validated_remote_metadata() {
    for protocol in [
        ApiProtocol::AnthropicMessages,
        ApiProtocol::OpenaiResponses,
        ApiProtocol::OpenaiChat,
    ] {
        let server = Server::new(vec![Reply::json(json!({"data":[
            {"id":"one","display_name":"One","private_upstream_data":KEY},
            {"id":"one","name":"Duplicate ignored"}, {"id":"two","name":null}
        ]}))]);
        let result = run_http(
            &connection(&server, protocol),
            CheckKind::Models,
            None,
            limits(),
        )
        .unwrap();
        assert_eq!(result.models.len(), 2);
        assert_eq!(result.models[0].id, "one");
        assert_eq!(result.models[0].label.as_deref(), Some("One"));
        assert_eq!(result.models[0].origin, ModelOrigin::Remote);
        assert!(
            result.models[0]
                .observed_at
                .as_deref()
                .is_some_and(|ts| ts.ends_with('Z') && ts.len() == 20)
        );
        assert!(!format!("{:?}", result.models).contains(KEY));
        let request = &server.requests()[0];
        assert_eq!(request.method, "GET");
        assert_eq!(request.path, "/v1/models");
        assert!(request.body.is_empty());
    }
}

#[test]
fn pagination_rebuilds_only_confirmed_model_endpoint_and_encoded_cursor() {
    for (protocol, field) in [
        (ApiProtocol::AnthropicMessages, "after_id"),
        (ApiProtocol::OpenaiResponses, "after"),
    ] {
        let server = Server::new(vec![
            Reply::json(json!({"data":[{"id":"one"}],"has_more":true,"last_id":"a/b ?"})),
            Reply::json(json!({"data":[{"id":"two"}],"has_more":false})),
        ]);
        let result = run_http(
            &connection(&server, protocol),
            CheckKind::Models,
            None,
            limits(),
        )
        .unwrap();
        assert_eq!(result.models.len(), 2);
        assert_eq!(
            server.requests()[1].path,
            format!("/v1/models?{field}=a%2Fb%20%3F")
        );
    }
    let server = Server::new(vec![
        Reply::json(json!({"data":[],"next_cursor":"page-2"})),
        Reply::json(json!({"data":[],"links":{"next":"/v1/models?cursor=page%2D3"}})),
        Reply::json(json!({"data":[{"id":"done"}]})),
    ]);
    run_http(
        &connection(&server, ApiProtocol::OpenaiChat),
        CheckKind::Models,
        None,
        limits(),
    )
    .unwrap();
    assert_eq!(server.requests()[1].path, "/v1/models?cursor=page-2");
    assert_eq!(server.requests()[2].path, "/v1/models?cursor=page-3");
}

#[test]
fn pagination_rejects_cross_origin_paths_extra_queries_cycles_and_bad_cursors() {
    for next in [
        "https://other.invalid/v1/models?cursor=two",
        "//other.invalid/v1/models?cursor=two",
        "/other?cursor=two",
        "/v1/models?key=two",
        "/v1/models?cursor=two&key=secret",
        "/v1/models?cursor=%",
        "/v1/models?cursor=%00",
        "/v1/models?cursor=%FF",
        "/v1/models?cursor=synthetic%2Dhttp%2Dcheck%2Dkey",
        "/v1/models",
        "",
    ] {
        let server = Server::new(vec![Reply::json(json!({"data":[],"next":next}))]);
        assert_eq!(
            run_http(
                &connection(&server, ApiProtocol::OpenaiResponses),
                CheckKind::Models,
                None,
                limits()
            )
            .unwrap_err(),
            CheckFailure::InvalidPagination
        );
        assert_eq!(server.requests().len(), 1);
    }
    for value in [
        json!({"data":[],"has_more":"yes"}),
        json!({"data":[],"has_more":true}),
        json!({"data":[],"next_cursor":KEY}),
        json!({"data":[],"next_cursor":""}),
    ] {
        let server = Server::new(vec![Reply::json(value)]);
        assert_eq!(
            run_http(
                &connection(&server, ApiProtocol::OpenaiResponses),
                CheckKind::Models,
                None,
                limits()
            )
            .unwrap_err(),
            CheckFailure::InvalidPagination
        );
    }
    let server = Server::new(vec![
        Reply::json(json!({"data":[],"next_cursor":"same"})),
        Reply::json(json!({"data":[],"next_cursor":"same"})),
    ]);
    assert_eq!(
        run_http(
            &connection(&server, ApiProtocol::OpenaiResponses),
            CheckKind::Models,
            None,
            limits()
        )
        .unwrap_err(),
        CheckFailure::InvalidPagination
    );
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn pagination_and_model_limits_fail_without_a_partial_result() {
    let server = Server::new(vec![
        Reply::json(json!({"data":[{"id":"one"}],"has_more":true,"last_id":"one"})),
        Reply::json(json!({"data":[{"id":"two"}],"has_more":true,"last_id":"two"})),
    ]);
    let mut bounded = limits();
    bounded.max_pages = 2;
    assert_eq!(
        run_http(
            &connection(&server, ApiProtocol::AnthropicMessages),
            CheckKind::Models,
            None,
            bounded
        )
        .unwrap_err(),
        CheckFailure::PaginationLimit
    );
    assert_eq!(server.requests().len(), 2);
    let server = Server::new(vec![Reply::json(
        json!({"data":[{"id":"one"},{"id":"one"},{"id":"two"}]}),
    )]);
    let mut bounded = limits();
    bounded.max_models = 2;
    assert_eq!(
        run_http(
            &connection(&server, ApiProtocol::OpenaiResponses),
            CheckKind::Models,
            None,
            bounded
        )
        .unwrap_err(),
        CheckFailure::PaginationLimit
    );
}

#[test]
fn one_mib_is_allowed_and_one_extra_byte_is_rejected_with_or_without_length() {
    for has_length in [true, false] {
        for extra in [0, 1] {
            let mut body = br#"{"data":[{"id":"one"}]}"#.to_vec();
            body.resize(1024 * 1024 + extra, b' ');
            let mut reply = Reply::bytes(body);
            if !has_length {
                reply.length = None;
            }
            let server = Server::new(vec![reply]);
            let result = run_http(
                &connection(&server, ApiProtocol::OpenaiResponses),
                CheckKind::Models,
                None,
                limits(),
            );
            if extra == 0 {
                assert_eq!(result.unwrap().models.len(), 1);
            } else {
                assert_eq!(result.unwrap_err(), CheckFailure::ResponseTooLarge);
            }
        }
    }
}

#[test]
fn truncated_html_error_envelopes_and_encoding_never_report_success() {
    let mut truncated = Reply::json(json!({"data":[]}));
    truncated.length = Some(100);
    let mut html = Reply::bytes(b"<html>upstream error</html>".to_vec());
    html.headers[0].1 = "text/html".into();
    let mut misleading = Reply::json(json!({"data":[]}));
    misleading.headers[0].1 = "text/html".into();
    let mut compressed = Reply::json(json!({"data":[]}));
    compressed.headers.push(("content-encoding", "gzip".into()));
    for (reply, expected) in [
        (truncated, CheckFailure::InvalidResponse),
        (html, CheckFailure::InvalidResponse),
        (misleading, CheckFailure::InvalidResponse),
        (compressed, CheckFailure::UnsupportedEncoding),
        (Reply::bytes(Vec::new()), CheckFailure::InvalidResponse),
        (
            Reply::json(json!({"error":{"message":KEY},"data":[]})),
            CheckFailure::InvalidResponse,
        ),
        (Reply::json(json!([])), CheckFailure::InvalidResponse),
        (
            Reply::json(json!({"other":[]})),
            CheckFailure::InvalidResponse,
        ),
    ] {
        let server = Server::new(vec![reply]);
        assert_eq!(
            run_http(
                &connection(&server, ApiProtocol::OpenaiResponses),
                CheckKind::Models,
                None,
                limits()
            )
            .unwrap_err(),
            expected
        );
    }
}

#[test]
fn redirects_auth_failures_and_rate_limits_do_not_retry_or_read_the_error_body() {
    for (status, expected) in [
        (301, CheckFailure::RedirectBlocked),
        (307, CheckFailure::RedirectBlocked),
        (401, CheckFailure::Unauthorized),
        (403, CheckFailure::Forbidden),
        (429, CheckFailure::RateLimited),
        (500, CheckFailure::HttpStatus),
    ] {
        let mut reply = Reply::bytes(KEY.as_bytes().to_vec());
        reply.status = status;
        reply
            .headers
            .push(("location", "http://127.0.0.1:1/should-not-run".into()));
        reply.length = Some(usize::MAX);
        reply.body_delay = Duration::from_millis(20);
        let server = Server::new(vec![reply]);
        assert_eq!(
            run_http(
                &connection(&server, ApiProtocol::OpenaiResponses),
                CheckKind::MinimalRequest,
                Some("one"),
                limits()
            )
            .unwrap_err(),
            expected
        );
        assert_eq!(server.requests().len(), 1);
    }
}

#[test]
fn unsafe_model_metadata_and_reflected_keys_are_rejected() {
    for row in [
        json!({"id":""}),
        json!({"id":"\nmodel"}),
        json!({"id":12}),
        json!({"id":"x".repeat(257)}),
        json!({"id":KEY}),
        json!({"id":"one","name":KEY}),
    ] {
        let server = Server::new(vec![Reply::json(json!({"data":[row]}))]);
        assert_eq!(
            run_http(
                &connection(&server, ApiProtocol::OpenaiResponses),
                CheckKind::Models,
                None,
                limits()
            )
            .unwrap_err(),
            CheckFailure::InvalidResponse
        );
    }
}

#[test]
fn list_models_trims_degrades_bad_labels_skips_bad_entries_and_parses_upstream_metadata() {
    let server = Server::new(vec![Reply::json(json!({"data":[
        {"id": ""},
        {"id": 123},
        {
            "id": "  deepseek-v4.1  ",
            "display_name": "  DeepSeek V4.1  ",
            "supported_reasoning_levels": [{"effort": "low"}, {"effort": "high"}, "max"],
            "default_reasoning_level": "high",
            "service_tiers": ["priority", "flex"],
            "fast_mode": true,
            "context_window": 1048576,
            "max_output_tokens": 65536
        },
        {
            "id": "quirky-label",
            "display_name": false,
            "capabilities": {"supports": {"reasoning_effort": ["low", "medium"]}}
        },
        {
            "id": "control-label",
            "name": "bad\nlabel"
        }
    ]}))]);
    let result = run_http(
        &connection(&server, ApiProtocol::OpenaiResponses),
        CheckKind::Models,
        None,
        limits(),
    )
    .unwrap();
    assert_eq!(result.models.len(), 3);
    let ds = &result.models[0];
    assert_eq!(ds.id, "deepseek-v4.1");
    assert_eq!(ds.label.as_deref(), Some("DeepSeek V4.1"));
    assert_eq!(ds.reasoning, Some(true));
    assert_eq!(
        ds.reasoning_efforts.as_deref(),
        Some(&["low".to_string(), "high".to_string(), "max".to_string()][..])
    );
    assert_eq!(ds.default_effort.as_deref(), Some("high"));
    assert_eq!(
        ds.service_tiers.as_deref(),
        Some(&["priority".to_string(), "flex".to_string()][..])
    );
    assert_eq!(ds.fast_mode, Some(true));
    assert_eq!(ds.context_window, Some(1_048_576));
    assert_eq!(ds.max_output_tokens, Some(65_536));
    assert!(ds.observed_at.is_some());

    let quirky = &result.models[1];
    assert_eq!(quirky.id, "quirky-label");
    assert_eq!(quirky.label, None);
    assert_eq!(
        quirky.reasoning_efforts.as_deref(),
        Some(&["low".to_string(), "medium".to_string()][..])
    );

    let ctrl = &result.models[2];
    assert_eq!(ctrl.id, "control-label");
    assert_eq!(ctrl.label, None);
}

#[test]
fn incomplete_or_tool_outputs_are_not_valid_minimal_completions() {
    for (protocol, field, invalid) in [
        (ApiProtocol::AnthropicMessages, "content", json!([])),
        (
            ApiProtocol::AnthropicMessages,
            "stop_reason",
            json!("tool_use"),
        ),
        (ApiProtocol::OpenaiResponses, "status", json!("failed")),
        (
            ApiProtocol::OpenaiResponses,
            "incomplete_details",
            json!({"reason":"content_filter"}),
        ),
        (ApiProtocol::OpenaiResponses, "output", json!([])),
        (
            ApiProtocol::OpenaiChat,
            "choices",
            json!([{"finish_reason":"content_filter","message":{"role":"assistant","content":"partial"}}]),
        ),
        (
            ApiProtocol::OpenaiChat,
            "choices",
            json!([{"finish_reason":"stop","message":{"role":"assistant","content":"hello","tool_calls":[{}]}}]),
        ),
        (ApiProtocol::OpenaiChat, "model", json!(KEY)),
    ] {
        let mut body = completion(protocol);
        body[field] = invalid;
        let server = Server::new(vec![Reply::json(body)]);
        assert_eq!(
            run_http(
                &connection(&server, protocol),
                CheckKind::MinimalRequest,
                Some("one"),
                limits()
            )
            .unwrap_err(),
            CheckFailure::InvalidResponse
        );
    }
}

#[test]
fn reasoning_and_token_limit_completions_are_valid_minimal_checks() {
    for (protocol, body) in [
        (
            ApiProtocol::AnthropicMessages,
            json!({
                "type":"message", "role":"assistant", "model":"test-model", "stop_reason":"max_tokens",
                "content":[{"type":"thinking","thinking":"let me think about hi"}]
            }),
        ),
        (
            ApiProtocol::OpenaiChat,
            json!({
                "object":"chat.completion", "model":"test-model",
                "choices":[{"finish_reason":"length","message":{"role":"assistant","content":"","reasoning_content":"thinking..."}}]
            }),
        ),
        (
            ApiProtocol::OpenaiResponses,
            json!({
                "object":"response", "status":"incomplete", "model":"test-model", "error":null,
                "incomplete_details":{"reason":"max_output_tokens"},
                "output":[{"type":"reasoning","status":"incomplete","summary":[{"type":"summary_text","text":"thinking"}]}]
            }),
        ),
    ] {
        let server = Server::new(vec![Reply::json(body)]);
        let result = run_http(
            &connection(&server, protocol),
            CheckKind::MinimalRequest,
            Some("test-model"),
            limits(),
        )
        .unwrap();
        assert_eq!(result.model.as_deref(), Some("test-model"));
    }
}

#[test]
fn slow_headers_and_slow_body_share_the_same_request_deadline() {
    for delay_headers in [true, false] {
        let mut reply = Reply::json(json!({"data":[]}));
        if delay_headers {
            reply.header_delay = Duration::from_millis(600);
        } else {
            reply.body_delay = Duration::from_millis(600);
        }
        let server = Server::new(vec![reply]);
        let mut bounded = limits();
        bounded.total = Duration::from_millis(250);
        assert_eq!(
            run_http(
                &connection(&server, ApiProtocol::OpenaiResponses),
                CheckKind::Models,
                None,
                bounded
            )
            .unwrap_err(),
            CheckFailure::Timeout
        );
        assert_eq!(server.requests().len(), 1);
    }
}

#[test]
fn model_pages_share_one_total_deadline_instead_of_resetting_it() {
    let mut first = Reply::json(json!({"data":[{"id":"one"}],"next_cursor":"two"}));
    first.header_delay = Duration::from_millis(300);
    let mut second = Reply::json(json!({"data":[{"id":"two"}]}));
    second.header_delay = Duration::from_millis(300);
    let server = Server::new(vec![first, second]);
    let mut bounded = limits();
    bounded.total = Duration::from_millis(500);
    assert_eq!(
        run_http(
            &connection(&server, ApiProtocol::OpenaiResponses),
            CheckKind::Models,
            None,
            bounded
        )
        .unwrap_err(),
        CheckFailure::Timeout
    );
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn environment_proxy_is_ignored_in_an_isolated_child_test_process() {
    let server = Server::new(vec![Reply::json(json!({"data":[{"id":"direct"}]}))]);
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    proxy.set_nonblocking(true).unwrap();
    let proxy_url = format!("http://{}", proxy.local_addr().unwrap());
    let result = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "agent_config::checks::http::tests::proxy_child",
            "--nocapture",
        ])
        .env("PRISMLAB_SYNTHETIC_PROXY_CHECK", server.url())
        .env("HTTP_PROXY", &proxy_url)
        .env("HTTPS_PROXY", &proxy_url)
        .env("ALL_PROXY", &proxy_url)
        .env("NO_PROXY", "")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(server.requests().len(), 1);
    assert_eq!(
        proxy.accept().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
}

#[test]
fn proxy_child() {
    let Ok(url) = std::env::var("PRISMLAB_SYNTHETIC_PROXY_CHECK") else {
        return;
    };
    assert!(url.starts_with("http://127.0.0.1:"));
    let connection = CheckConnection {
        protocol: ApiProtocol::OpenaiResponses,
        auth: ApiAuthentication::Bearer,
        base_url: url,
        key: Some(KEY.into()),
        headers: Default::default(),
        http_proxy: None,
        default_model: None,
    };
    let result = run_http(&connection, CheckKind::Models, None, limits()).unwrap();
    assert_eq!(result.models[0].id, "direct");
}

#[test]
fn typed_tls_and_timeout_failures_have_fixed_non_sensitive_categories() {
    for tls in [
        rustls::Error::InvalidCertificate(rustls::CertificateError::UnknownIssuer),
        rustls::Error::NoCertificatesPresented,
    ] {
        assert_eq!(classify_tls_error(&tls), CheckFailure::CertificateUntrusted);
        assert_eq!(
            map_transport_error(ureq::Error::Rustls(tls.clone())),
            CheckFailure::CertificateUntrusted
        );
        assert_eq!(
            map_body_error(io::Error::new(io::ErrorKind::InvalidData, tls)),
            CheckFailure::CertificateUntrusted
        );
    }
    assert_eq!(
        classify_tls_error(&rustls::Error::General(KEY.into())),
        CheckFailure::Transport
    );
    assert_eq!(
        map_transport_error(ureq::Error::Tls(KEY)),
        CheckFailure::Transport
    );
    assert_eq!(
        map_transport_error(ureq::Error::TooManyRedirects),
        CheckFailure::RedirectBlocked
    );
    assert_eq!(
        map_body_error(io::Error::other(ureq::Error::Timeout(
            ureq::Timeout::Global
        ))),
        CheckFailure::Timeout
    );
    assert_eq!(
        map_body_error(io::Error::new(io::ErrorKind::TimedOut, KEY)),
        CheckFailure::Timeout
    );
    assert_eq!(
        map_body_error(io::Error::other(KEY)),
        CheckFailure::Transport
    );
    assert_eq!(
        remaining(Instant::now() - Duration::from_secs(1)),
        Err(CheckFailure::Timeout)
    );
}

#[test]
fn local_self_signed_tls_certificate_is_rejected_with_the_certificate_error_code() {
    use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

    // Public synthetic fixtures, generated offline for this loopback test.
    // They identify localhost only and are not trusted by the shipped roots.
    const CERT: &[u8] = include_bytes!("../../tests/agent_config_checks/tls-cert.der");
    const TEST_KEY: &[u8] = include_bytes!("../../tests/agent_config_checks/tls-key.der");
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(
        vec![CertificateDer::from(CERT.to_vec())],
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(TEST_KEY.to_vec())),
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut connection = rustls::ServerConnection::new(Arc::new(config)).unwrap();
        // The client must reject the certificate during the handshake, before
        // any authenticated HTTP request is accepted by the test provider.
        assert!(connection.complete_io(&mut socket).is_err());
    });
    let connection = CheckConnection {
        protocol: ApiProtocol::OpenaiResponses,
        auth: ApiAuthentication::Bearer,
        base_url: format!("https://{address}/v1"),
        key: Some(KEY.into()),
        headers: Default::default(),
        http_proxy: None,
        default_model: None,
    };
    assert_eq!(
        run_http(&connection, CheckKind::Models, None, limits()).unwrap_err(),
        CheckFailure::CertificateUntrusted
    );
    server.join().unwrap();
}

#[test]
fn missing_model_and_local_check_never_issue_a_provider_request() {
    let server = Server::new(Vec::new());
    let connection = connection(&server, ApiProtocol::OpenaiResponses);
    assert_eq!(
        run_http(&connection, CheckKind::MinimalRequest, None, limits()).unwrap_err(),
        CheckFailure::InvalidResponse
    );
    assert_eq!(
        run_http(&connection, CheckKind::MinimalRequest, Some(KEY), limits()).unwrap_err(),
        CheckFailure::InvalidResponse
    );
    assert_eq!(
        run_http(&connection, CheckKind::LocalConditions, None, limits()).unwrap_err(),
        CheckFailure::InvalidResponse
    );
    assert!(server.requests().is_empty());
}

#[test]
fn missing_or_invalid_auth_never_sends_an_unauthenticated_fallback() {
    let server = Server::new(vec![Reply::json(json!({"data":[]}))]);
    let mut connection = connection(&server, ApiProtocol::OpenaiResponses);
    connection.key = None;
    assert_eq!(
        run_http(&connection, CheckKind::Models, None, limits()).unwrap_err(),
        CheckFailure::InvalidResponse
    );
    connection.key = Some(KEY.into());
    connection.auth = ApiAuthentication::None;
    assert_eq!(
        run_http(&connection, CheckKind::Models, None, limits()).unwrap_err(),
        CheckFailure::InvalidResponse
    );
    connection.auth = ApiAuthentication::Bearer;
    connection.key = Some("synthetic\r\nkey".into());
    assert_eq!(
        run_http(&connection, CheckKind::Models, None, limits()).unwrap_err(),
        CheckFailure::InvalidResponse
    );
    assert!(server.requests().is_empty());
}
