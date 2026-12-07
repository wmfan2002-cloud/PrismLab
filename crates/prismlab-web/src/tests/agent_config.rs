use super::*;

use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

use axum::{body::Body, http::Request, middleware};
use http_body_util::BodyExt;
use prismlab_host::agent_config::AclBackend;
use tower::ServiceExt;

use crate::security::{self, Security};

static NEXT: AtomicU64 = AtomicU64::new(0);

#[test]
fn pi_configuration_path_expands_native_tilde_and_never_falls_back_from_an_invalid_override() {
    let root = std::env::temp_dir().join("prismlab-pi-path-test");
    for (value, expected) in [
        ("~".to_owned(), root.clone()),
        ("~/custom".into(), root.join("custom")),
        ("~\\custom".into(), root.join("custom")),
        (
            root.join("absolute").to_string_lossy().into_owned(),
            root.join("absolute"),
        ),
        ("relative-custom".into(), PathBuf::from("relative-custom")),
    ] {
        let environment = DiscoveryEnvironment {
            home: Some(root.clone()),
            variables: BTreeMap::from([("PI_CODING_AGENT_DIR".into(), value.into())]),
            ..Default::default()
        };
        assert_eq!(
            additional_config_targets(&environment)[&ConfigRuntime::Pi],
            expected.join("settings.json")
        );
    }
}
const KEY: &str = "synthetic-only-channel-key-for-http-tests";

#[derive(Debug)]
struct FakeAcl;
impl AclBackend for FakeAcl {
    fn secure_private_directory(&self, _: &Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
    fn copy_acl(&self, _: &Path, _: &Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
}

struct Fixture {
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "prismlab-agent-http-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        for name in ["workspace", "private", "native", "web", "agents.d"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        let write_with_retry = |path: PathBuf, content: &str| {
            for attempt in 0..5 {
                match fs::write(&path, content) {
                    Ok(()) => return,
                    Err(err)
                        if attempt < 4 && err.kind() == std::io::ErrorKind::PermissionDenied =>
                    {
                        std::thread::sleep(Duration::from_millis(25 * (attempt + 1)));
                    }
                    Err(err) => panic!("failed to write {}: {err}", path.display()),
                }
            }
        };
        write_with_retry(
            root.join("native/settings.json"),
            "{\n  // preserved\n  \"theme\": \"dark\"\n}\n",
        );
        write_with_retry(
            root.join("native/config.toml"),
            "# retained\nmodel = \"before\"\n",
        );
        Self { root }
    }
    fn paths(&self) -> AgentConfigPaths {
        AgentConfigPaths {
            private_root: self.root.join("channels"),
            claude_settings: self.root.join("native/settings.json"),
            codex_config: self.root.join("native/config.toml"),
            forbidden_roots: vec![self.root.join("workspace")],
        }
    }
    fn service(&self) -> Arc<AgentConfigService> {
        Arc::new(AgentConfigService::open_with_acl(self.paths(), Arc::new(FakeAcl)).unwrap())
    }
    fn context(&self) -> Context {
        Context::configured(
            self.service(),
            DiscoveryEnvironment::default(),
            Some(self.root.join("agents.d")),
        )
        .unwrap()
    }
    fn config(&self) -> Config {
        Config {
            workspace: self.root.join("workspace"),
            private_state: self.root.join("private"),
            project: prismlab_domain::ProjectId::new("agent-http").unwrap(),
            web_dir: self.root.join("web"),
            port: 0,
            ready_file: None,
            parent_stdin: false,
            agent_config_root: None,
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn router(context: Context) -> Router {
    routes(context).layer(middleware::from_fn_with_state(
        Security {
            host: "127.0.0.1:3847".into(),
            origin: "http://127.0.0.1:3847".into(),
            token: Arc::new("user-token".into()),
        },
        security::protect,
    ))
}

async fn raw(
    router: &Router,
    method: &str,
    path: &str,
    body: String,
    token: Option<&str>,
    origin: Option<&str>,
) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", "127.0.0.1:3847")
        .header("content-type", "application/json");
    if let Some(token) = token {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    if let Some(origin) = origin {
        request = request.header("origin", origin);
    }
    let response = router
        .clone()
        .oneshot(request.body(Body::from(body)).unwrap())
        .await
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(!text.contains(KEY), "secret in response");
    (
        status,
        serde_json::from_str(&text).unwrap_or_else(|_| panic!("non-json response: {text}")),
    )
}

async fn call(router: &Router, method: &str, suffix: &str, body: Value) -> (StatusCode, Value) {
    raw(
        router,
        method,
        &format!("/api/v1/agent-config{suffix}"),
        body.to_string(),
        Some("user-token"),
        Some("http://127.0.0.1:3847"),
    )
    .await
}

fn channel(command: &str, version: &str, protocol: &str) -> Value {
    json!({"command_id":command,"expected_version":version,"name":"测试渠道","preset_id":null,"provider_label":"合成提供方","protocol":protocol,"base_url":"https://provider.invalid/v1","auth":"bearer","key":{"op":"set","value":KEY},"models":[{"id":"test-model","label":null,"origin":"manual","observed_at":null}],"default_model":"test-model","allow_loopback_http":false})
}

async fn save(router: &Router, id: &str, protocol: &str) -> Value {
    let (status, result) = call(
        router,
        "PUT",
        &format!("/channels/{id}"),
        channel(&format!("save-{id}"), "0", protocol),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(result["channel"]["version"], "1");
    assert_eq!(result["channel"]["key_mask"], "••••ests");
    result
}

async fn preview(router: &Router, runtime: &str, version: &str, action: &str, id: &str) -> Value {
    let request = if action == "apply" {
        json!({"action":"apply","expected_version":version,"channel_id":id,"channel_version":"1"})
    } else {
        json!({"action":"restore","expected_version":version})
    };
    let (status, result) = call(
        router,
        "POST",
        &format!("/agents/{runtime}/preview"),
        request,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    result
}

#[tokio::test]
async fn disabled_routes_are_503_and_still_require_user_security() {
    let router = router(Context::default());
    for path in [
        "/catalog",
        "/presets",
        "/channels",
        "/detections",
        "/checks/a",
        "/operations/a",
        "/agents/claude/applied",
        "/anything",
    ] {
        let (status, result) = call(&router, "GET", path, Value::Null).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(result["error"]["code"], "agent_config_not_configured");
    }
    assert_eq!(
        call(&router, "POST", "/checks", json!({"unknown":true}))
            .await
            .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    for token in [None, Some("bridge-token")] {
        assert_eq!(
            raw(
                &router,
                "GET",
                "/api/v1/agent-config/catalog",
                "null".into(),
                token,
                None
            )
            .await
            .0,
            StatusCode::UNAUTHORIZED
        );
    }
}

#[tokio::test]
async fn route_security_rejects_bridge_cross_origin_and_wrong_host() {
    let fixture = Fixture::new();
    let router = router(fixture.context());
    for (token, origin, expected) in [
        (Some("bridge-token"), None, StatusCode::UNAUTHORIZED),
        (
            Some("user-token"),
            Some("https://attacker.invalid"),
            StatusCode::FORBIDDEN,
        ),
    ] {
        assert_eq!(
            raw(
                &router,
                "GET",
                "/api/v1/agent-config/catalog",
                "null".into(),
                token,
                origin
            )
            .await
            .0,
            expected
        );
    }
    let response = router
        .oneshot(
            Request::builder()
                .uri("/api/v1/agent-config/catalog")
                .header("host", "localhost:3847")
                .header("authorization", "Bearer user-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn catalog_presets_custom_diagnostics_and_cached_detections_are_read_only() {
    let fixture = Fixture::new();
    fs::write(
        fixture.root.join("agents.d/bad.json"),
        "{ malformed synthetic secret",
    )
    .unwrap();
    let router = router(fixture.context());
    let catalog = call(&router, "GET", "/catalog", Value::Null).await;
    assert_eq!(catalog.0, StatusCode::OK);
    assert_eq!(
        catalog.1["agents"].as_array().unwrap().len(),
        builtin_catalog().unwrap().agents.len()
    );
    assert_eq!(catalog.1["diagnostics"][0]["file_name"], "bad.json");
    assert_eq!(catalog.1["diagnostics"][0]["code"], "invalid_document");
    assert!(!catalog.1.to_string().contains("malformed"));
    for agent in catalog.1["agents"].as_array().unwrap() {
        for capability in agent["capabilities"].as_object().unwrap().values() {
            let tests = capability["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .any(|evidence| evidence["kind"] == "test");
            assert_eq!(capability["verified"], tests);
        }
    }
    assert_eq!(
        call(&router, "GET", "/presets", Value::Null).await.1["items"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        call(&router, "GET", "/detections", Value::Null).await.1["state"],
        "not_scanned"
    );
    assert_eq!(
        call(&router, "GET", "/channels", Value::Null).await.1["items"],
        json!([])
    );
    assert_eq!(
        call(&router, "GET", "/no-route", Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        call(&router, "POST", "/channels", json!({})).await.0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn channel_crud_has_decimal_versions_masks_and_durable_idempotent_receipts() {
    let fixture = Fixture::new();
    let router = router(fixture.context());
    let first = save(&router, "one", "openai-responses").await;
    let mut replay = channel("save-one", "999", "openai-responses");
    replay["key"] = json!({"op":"keep"});
    assert_eq!(call(&router, "PUT", "/channels/one", replay).await.1, first);
    assert_eq!(
        call(&router, "GET", "/operations/save-one", Value::Null)
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        call(&router, "GET", "/channels", Value::Null).await.1["items"][0]["version"],
        "1"
    );
    assert_eq!(
        call(
            &router,
            "PUT",
            "/channels/one",
            channel("stale", "0", "openai-responses")
        )
        .await
        .1["error"]["code"],
        "version_conflict"
    );
    let deleted = call(
        &router,
        "POST",
        "/channels/one/delete",
        json!({"command_id":"delete-one","expected_version":"1"}),
    )
    .await;
    assert_eq!(deleted.0, StatusCode::OK);
    assert_eq!(deleted.1["deleted_version"], "1");
    assert_eq!(
        call(
            &router,
            "POST",
            "/channels/one/delete",
            json!({"command_id":"delete-one","expected_version":"1"})
        )
        .await
        .1,
        deleted.1
    );
    assert_eq!(
        call(&router, "GET", "/channels", Value::Null).await.1["items"],
        json!([])
    );
    assert_eq!(
        call(&router, "GET", "/operations/missing", Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    drop(router);
    let router = self::router(fixture.context());
    assert_eq!(
        call(&router, "GET", "/operations/delete-one", Value::Null)
            .await
            .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn unchanged_channel_save_does_not_make_the_applied_configuration_stale() {
    let fixture = Fixture::new();
    let router = router(fixture.context());
    let saved = save(&router, "one", "openai-responses").await;
    let p = preview(&router, "codex", "0", "apply", "one").await;
    let applied = call(
        &router,
        "POST",
        "/agents/codex/apply",
        json!({
            "command_id":"apply", "expected_version":"0", "preview_id":p["preview_id"],
            "confirm_native_write":true
        }),
    )
    .await;
    assert_eq!(applied.0, StatusCode::OK);
    let mut unchanged = channel("save-unchanged", "1", "openai-responses");
    unchanged["key"] = json!({"op":"keep"});
    let (status, receipt) = call(&router, "PUT", "/channels/one", unchanged.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(receipt["channel"], saved["channel"]);
    assert_eq!(
        call(&router, "PUT", "/channels/one", unchanged).await.1,
        receipt
    );
    let applied = call(&router, "GET", "/agents/codex/applied", Value::Null)
        .await
        .1;
    assert_eq!(applied["channel_id"], "one");
    assert_eq!(applied["channel_version"], receipt["channel"]["version"]);
    assert_eq!(applied["released_channel_id"], Value::Null);
    let mut changed = channel("save-changed", "1", "openai-responses");
    changed["key"] = json!({"op":"keep"});
    changed["name"] = json!("Renamed channel");
    let (status, receipt) = call(&router, "PUT", "/channels/one", changed).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(receipt["channel"]["version"], "2");
    assert_eq!(
        call(&router, "GET", "/agents/codex/applied", Value::Null)
            .await
            .1,
        applied
    );
}

#[tokio::test]
async fn native_apply_restore_release_and_changed_receipts_preserve_unrelated_content() {
    let fixture = Fixture::new();
    let router = router(fixture.context());
    save(&router, "one", "anthropic-messages").await;
    let initial = call(&router, "GET", "/agents/claude/applied", Value::Null)
        .await
        .1;
    assert_eq!(initial["version"], "0");
    assert_eq!(initial["released_channel_id"], Value::Null);
    let preview = preview(&router, "claude", "0", "apply", "one").await;
    assert_eq!(preview["expected_version"], "0");
    assert!(
        preview["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["after"]["kind"] == "masked")
    );
    let request = json!({"command_id":"apply-one","expected_version":"0","preview_id":preview["preview_id"],"confirm_native_write":true});
    let applied = call(&router, "POST", "/agents/claude/apply", request.clone()).await;
    assert_eq!(applied.0, StatusCode::OK, "{}", applied.1);
    assert_eq!(applied.1["applied_version"], "1");
    assert_eq!(applied.1["change"]["runtime"], "claude");
    assert_eq!(
        call(&router, "POST", "/agents/claude/apply", request)
            .await
            .1,
        applied.1
    );
    let text = fs::read_to_string(fixture.paths().claude_settings).unwrap();
    assert!(text.contains("// preserved") && text.contains("dark"));
    assert_eq!(
        call(
            &router,
            "POST",
            "/channels/one/delete",
            json!({"command_id":"active-delete","expected_version":"1"})
        )
        .await
        .1["error"]["code"],
        "active_channel"
    );
    let restore = self::preview(&router, "claude", "1", "restore", "one").await;
    assert_eq!(call(&router,"POST","/agents/claude/restore",json!({"command_id":"restore","expected_version":"1","preview_id":restore["preview_id"],"confirm_native_write":true})).await.1["status"],"restored");
    let restored = call(&router, "GET", "/agents/claude/applied", Value::Null)
        .await
        .1;
    assert_eq!(restored["status"], "restored");
    assert_eq!(restored["channel_id"], Value::Null);
    assert_eq!(restored["released_channel_id"], Value::Null);
    assert!(
        !fs::read_to_string(fixture.paths().claude_settings)
            .unwrap()
            .contains(KEY)
    );
    let reapply = self::preview(&router, "claude", "2", "apply", "one").await;
    assert_eq!(call(&router,"POST","/agents/claude/apply",json!({"command_id":"reapply","expected_version":"2","preview_id":reapply["preview_id"],"confirm_native_write":true})).await.1["applied_version"],"3");
    let before_release = fs::read(fixture.paths().claude_settings).unwrap();
    assert_eq!(
        call(
            &router,
            "POST",
            "/agents/claude/release",
            json!({"command_id":"release","expected_version":"3","confirm_release":false})
        )
        .await
        .1["error"]["code"],
        "confirmation_required"
    );
    assert_eq!(
        call(
            &router,
            "POST",
            "/agents/claude/release",
            json!({"command_id":"release","expected_version":"3","confirm_release":true})
        )
        .await
        .1["status"],
        "released"
    );
    assert_eq!(
        fs::read(fixture.paths().claude_settings).unwrap(),
        before_release
    );
    let released = call(&router, "GET", "/agents/claude/applied", Value::Null)
        .await
        .1;
    assert_eq!(released["status"], "released");
    assert_eq!(released["channel_id"], Value::Null);
    assert_eq!(released["channel_version"], Value::Null);
    assert_eq!(released["released_channel_id"], "one");
    drop(router);
    let router = self::router(fixture.context());
    assert_eq!(
        call(&router, "GET", "/agents/claude/applied", Value::Null)
            .await
            .1,
        released
    );
}

#[tokio::test]
async fn native_confirmation_binds_action_runtime_and_current_target_bytes() {
    let fixture = Fixture::new();
    let router = router(fixture.context());
    save(&router, "one", "openai-responses").await;
    let p = preview(&router, "codex", "0", "apply", "one").await;
    let changes = p["changes"].as_array().unwrap();
    let auth_flag = changes
        .iter()
        .find(|change| change["path"] == "model_providers.prismlab.requires_openai_auth")
        .unwrap();
    assert_eq!(auth_flag["after"], json!({"kind":"value", "value":false}));
    let token = changes
        .iter()
        .find(|change| change["path"] == "model_providers.prismlab.experimental_bearer_token")
        .unwrap();
    assert_eq!(token["after"], json!({"kind":"masked"}));
    let request = json!({"command_id":"apply","expected_version":"0","preview_id":p["preview_id"],"confirm_native_write":true});
    for path in ["/agents/claude/apply", "/agents/codex/restore"] {
        assert!(
            call(&router, "POST", path, request.clone())
                .await
                .0
                .is_client_error()
        );
    }
    assert!(
        !fs::read_to_string(fixture.paths().codex_config)
            .unwrap()
            .contains(KEY)
    );
    fs::write(
        fixture.paths().codex_config,
        "# external edit\nmodel=\"changed\"\n",
    )
    .unwrap();
    assert_eq!(
        call(&router, "POST", "/agents/codex/apply", request)
            .await
            .1["error"]["code"],
        "preview_stale"
    );
    assert_eq!(call(&router,"POST","/agents/codex/apply",json!({"command_id":"expired","expected_version":"0","preview_id":"expired-preview","confirm_native_write":true})).await.1["error"]["code"],"preview_expired");
}

#[tokio::test]
async fn drift_and_protocol_mismatch_block_without_overwriting() {
    let fixture = Fixture::new();
    let router = router(fixture.context());
    save(&router, "one", "openai-responses").await;
    let incompatible = call(
        &router,
        "POST",
        "/agents/claude/preview",
        json!({"action":"apply","expected_version":"0","channel_id":"one","channel_version":"1"}),
    )
    .await;
    assert_eq!(incompatible.1["error"]["code"], "protocol_not_supported");
    let p = preview(&router, "codex", "0", "apply", "one").await;
    assert_eq!(call(&router,"POST","/agents/codex/apply",json!({"command_id":"apply","expected_version":"0","preview_id":p["preview_id"],"confirm_native_write":true})).await.0,StatusCode::OK);
    let text = fs::read_to_string(fixture.paths().codex_config)
        .unwrap()
        .replace("test-model", "external-model");
    fs::write(fixture.paths().codex_config, &text).unwrap();
    assert_eq!(
        call(
            &router,
            "POST",
            "/agents/codex/preview",
            json!({"action":"restore","expected_version":"1"})
        )
        .await
        .1["error"]["code"],
        "config_drift"
    );
    assert_eq!(
        fs::read_to_string(fixture.paths().codex_config).unwrap(),
        text
    );
}

#[tokio::test]
async fn malformed_unknown_fields_versions_and_secrets_never_leak() {
    let fixture = Fixture::new();
    let router = router(fixture.context());
    for version in ["", "01", "+1", "-1", "18446744073709551616"] {
        assert_eq!(
            call(
                &router,
                "PUT",
                "/channels/one",
                channel("bad", version, "openai-responses")
            )
            .await
            .1["error"]["code"],
            "invalid_config"
        );
    }
    for (path, mut request) in [
        ("/channels/one", channel("bad", "0", "openai-responses")),
        (
            "/agents/claude/preview",
            json!({"action":"restore","expected_version":"0"}),
        ),
        (
            "/agents/claude/apply",
            json!({"command_id":"x","expected_version":"0","preview_id":"x","confirm_native_write":true}),
        ),
        (
            "/agents/claude/release",
            json!({"command_id":"x","expected_version":"0","confirm_release":true}),
        ),
        ("/detections/scan", json!({"command_id":"x"})),
        (
            "/checks/preview",
            json!({"channel_id":"one","channel_version":"1","kind":"models"}),
        ),
    ] {
        request["target_path"] = json!("must-not-be-accepted");
        assert_eq!(
            call(
                &router,
                if path == "/channels/one" {
                    "PUT"
                } else {
                    "POST"
                },
                path,
                request
            )
            .await
            .1["error"]["code"],
            "invalid_config"
        );
    }
    for text in ["{".to_owned(), "x".repeat(128 * 1024 + 1)] {
        assert_eq!(
            raw(
                &router,
                "PUT",
                "/api/v1/agent-config/channels/one",
                text,
                Some("user-token"),
                None
            )
            .await
            .1["error"]["code"],
            "invalid_config"
        );
    }
    assert_eq!(
        call(&router, "GET", "/agents/unknown/applied", Value::Null)
            .await
            .1["error"]["code"],
        "invalid_config"
    );
    assert_eq!(
        call(&router, "GET", "/operations/bad.id", Value::Null)
            .await
            .1["error"]["code"],
        "invalid_config"
    );
    assert_eq!(
        call(&router, "GET", "/operations/%FF", Value::Null).await.1["error"]["code"],
        "invalid_config"
    );
}

async fn wait_operation(router: &Router, id: &str) -> Value {
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        let (_, operation) = call(router, "GET", &format!("/operations/{id}"), Value::Null).await;
        if operation.to_string().contains("succeeded") || operation.to_string().contains("failed") {
            return operation;
        }
        assert!(Instant::now() < until, "{operation}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn discovery_scan_is_explicit_cached_and_idempotent_across_restart() {
    let fixture = Fixture::new();
    let router = router(fixture.context());
    let request = json!({"command_id":"scan","probe_versions":true});
    let started = call(&router, "POST", "/detections/scan", request.clone()).await;
    assert_eq!(started.0, StatusCode::ACCEPTED);
    wait_operation(&router, "scan").await;
    let cached = call(&router, "GET", "/detections", Value::Null).await;
    assert_eq!(cached.1["state"], "succeeded");
    assert_eq!(
        cached.1["result"]["items"].as_array().unwrap().len(),
        builtin_catalog().unwrap().agents.len()
    );
    drop(router);
    let router = self::router(fixture.context());
    assert_eq!(
        call(&router, "POST", "/detections/scan", request).await.1,
        cached.1
    );
    assert_eq!(
        call(
            &router,
            "POST",
            "/detections/scan",
            json!({"command_id":"scan","probe_versions":false})
        )
        .await
        .1["error"]["code"],
        "command_conflict"
    );
}

#[tokio::test]
async fn checks_require_preview_network_charge_and_have_read_only_status() {
    let fixture = Fixture::new();
    let router = router(fixture.context());
    save(&router, "one", "openai-responses").await;
    let request = json!({"channel_id":"one","channel_version":"1","kind":"minimal_request","model":"test-model"});
    let p = call(&router, "POST", "/checks/preview", request.clone()).await;
    assert_eq!(p.0, StatusCode::OK, "{}", p.1);
    assert_eq!(p.1["requires_network"], true);
    assert_eq!(p.1["possible_charge"], true);
    assert_eq!(p.1["request"]["channel_version"], "1");
    assert_eq!(p.1["request"]["model"], "test-model");
    let denied=call(&router,"POST","/checks",json!({"command_id":"denied","expected_version":"1","request":request,"preview_id":p.1["preview_id"],"confirm_network":true,"confirm_possible_charge":false})).await;
    assert_eq!(denied.1["error"]["code"], "confirmation_required");
    let local = json!({"channel_id":"one","channel_version":"1","kind":"local_conditions","runtime":"codex","source":"direct_local"});
    let run = json!({"command_id":"local","expected_version":"1","request":local});
    let started = call(&router, "POST", "/checks", run.clone()).await;
    assert_eq!(started.0, StatusCode::ACCEPTED, "{}", started.1);
    assert_eq!(started.1["model"], Value::Null);
    assert_eq!(started.1["request"]["model"], Value::Null);
    let id = started.1["check_id"].as_str().unwrap().to_owned();
    wait_operation(&router, "local").await;
    let result = call(&router, "GET", &format!("/checks/{id}"), Value::Null).await;
    assert_eq!(result.0, StatusCode::OK);
    assert_ne!(result.1["state"], "sending");
    assert_eq!(result.1["model"], Value::Null);
    assert_eq!(result.1["request"]["model"], Value::Null);
    assert_eq!(call(&router, "POST", "/checks", run).await.1, result.1);
    assert_eq!(
        call(&router, "GET", "/checks/missing", Value::Null).await.0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn non_inference_check_previews_and_recorded_results_have_no_model() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let configured = context.get().unwrap();
    let router = router(context);
    save(&router, "one", "openai-responses").await;
    for kind in ["local_conditions", "models"] {
        let request = json!({"channel_id":"one", "channel_version":"1", "kind":kind,
            "runtime":"codex", "source":"direct_local", "model":"irrelevant-model"});
        let (status, p) = call(&router, "POST", "/checks/preview", request.clone()).await;
        assert_eq!(status, StatusCode::OK, "{p}");
        assert_eq!(p["request"]["model"], Value::Null);
        let request = serde_json::from_value::<CheckInput>(request)
            .unwrap()
            .into_request()
            .unwrap();
        let start = configured
            .checks
            .begin_check(
                kind,
                1,
                request,
                CheckConfirmation {
                    preview_id: Some(p["preview_id"].as_str().unwrap().into()),
                    confirm_network: true,
                    confirm_possible_charge: false,
                },
            )
            .unwrap();
        // Dropping the ticket records an unknown outcome without dispatching
        // HTTP or a model request; the query still uses the production route.
        drop(start.execution);
        let (status, result) = call(
            &router,
            "GET",
            &format!("/checks/{}", start.view.check_id),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["model"], Value::Null);
        assert_eq!(result["request"]["model"], Value::Null);
    }
    let (status, p) = call(
        &router,
        "POST",
        "/checks/preview",
        json!({
            "channel_id":"one", "channel_version":"1", "kind":"minimal_request"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(p["request"]["model"], "test-model");
}

#[tokio::test]
async fn saturated_dispatch_replays_recorded_commands_and_does_not_record_new_work() {
    let fixture = Fixture::new();
    let context = fixture.context();
    let configured = context.get().unwrap();
    let router = router(context);
    save(&router, "one", "openai-responses").await;
    let check = json!({"command_id":"recorded-check","expected_version":"1","request":{"channel_id":"one","channel_version":"1","kind":"local_conditions","runtime":"codex","source":"direct_local"}});
    // Seed completed operations synchronously: this regression concerns replay
    // admission, not the independent background execution/polling lifecycle.
    let request = serde_json::from_value::<CheckInput>(check["request"].clone())
        .unwrap()
        .into_request()
        .unwrap();
    let started = configured
        .checks
        .begin_check("recorded-check", 1, request, CheckConfirmation::default())
        .unwrap();
    let recorded_check = view(
        configured
            .checks
            .execute(started.execution.unwrap())
            .unwrap(),
    )
    .unwrap()
    .0;
    let scan = json!({"command_id":"recorded-scan","probe_versions":false});
    let started = configured
        .checks
        .begin_scan("recorded-scan", false)
        .unwrap();
    let recorded_scan = view(
        configured
            .checks
            .finish_scan(started.execution.unwrap(), json!({"items":[]}))
            .unwrap(),
    )
    .unwrap()
    .0;

    // Fill dispatch capacity without issuing any provider or Agent request.
    let _occupied = tokio::time::timeout(
        Duration::from_secs(3),
        configured.network_slots.clone().acquire_many_owned(4),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(configured.network_slots.available_permits(), 0);
    let replayed_check = call(&router, "POST", "/checks", check.clone()).await;
    assert_eq!(replayed_check.0, StatusCode::ACCEPTED);
    assert_eq!(replayed_check.1, recorded_check);
    let replayed_scan = call(&router, "POST", "/detections/scan", scan.clone()).await;
    assert_eq!(replayed_scan.0, StatusCode::ACCEPTED);
    assert_eq!(replayed_scan.1, recorded_scan);

    let mut changed = check.clone();
    changed["request"]["runtime"] = json!("claude");
    assert_eq!(
        call(&router, "POST", "/checks", changed).await.1["error"]["code"],
        "command_conflict"
    );
    let mut changed_object = check.clone();
    changed_object["request"]["channel_id"] = json!("other-channel");
    assert_eq!(
        call(&router, "POST", "/checks", changed_object).await.1["error"]["code"],
        "command_conflict"
    );
    assert_eq!(
        call(
            &router,
            "POST",
            "/detections/scan",
            json!({"command_id":"recorded-scan","probe_versions":true})
        )
        .await
        .1["error"]["code"],
        "command_conflict"
    );
    for id in ["recorded-scan", "save-one"] {
        let mut crossed = check.clone();
        crossed["command_id"] = json!(id);
        assert_eq!(
            call(&router, "POST", "/checks", crossed).await.1["error"]["code"],
            "command_conflict"
        );
    }
    assert_eq!(
        call(
            &router,
            "POST",
            "/detections/scan",
            json!({"command_id":"recorded-check","probe_versions":false})
        )
        .await
        .1["error"]["code"],
        "command_conflict"
    );

    let mut fresh_check = check;
    fresh_check["command_id"] = json!("never-dispatched-check");
    assert_eq!(
        call(&router, "POST", "/checks", fresh_check).await.1["error"]["code"],
        "busy"
    );
    assert_eq!(
        call(
            &router,
            "POST",
            "/detections/scan",
            json!({"command_id":"never-dispatched-scan","probe_versions":false})
        )
        .await
        .1["error"]["code"],
        "busy"
    );
    for id in ["never-dispatched-check", "never-dispatched-scan"] {
        assert_eq!(
            call(&router, "GET", &format!("/operations/{id}"), Value::Null)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
    }
}

#[test]
fn startup_paths_use_only_injected_environment_and_respect_overrides() {
    let fixture = Fixture::new();
    let catalog = builtin_catalog().unwrap();
    let variables = BTreeMap::from([
        ("HOME", fixture.root.clone().into_os_string()),
        ("APPDATA", fixture.root.join("roaming").into_os_string()),
        ("LOCALAPPDATA", fixture.root.join("local").into_os_string()),
        (
            "CLAUDE_CONFIG_DIR",
            fixture.root.join("custom-claude").into_os_string(),
        ),
        (
            "CODEX_HOME",
            fixture.root.join("custom-codex").into_os_string(),
        ),
    ]);
    let environment = startup_environment(&catalog, |name| variables.get(name).cloned());
    let paths = startup_paths(fixture.root.join("store"), &environment, vec![]).unwrap();
    assert_eq!(
        paths.claude_settings,
        fixture.root.join("custom-claude/settings.json")
    );
    assert_eq!(
        paths.codex_config,
        fixture.root.join("custom-codex/config.toml")
    );
    let environment = DiscoveryEnvironment {
        home: Some(fixture.root.clone()),
        ..DiscoveryEnvironment::default()
    };
    let paths = startup_paths(fixture.root.join("store"), &environment, vec![]).unwrap();
    assert_eq!(
        paths.claude_settings,
        fixture.root.join(".claude/settings.json")
    );
    assert_eq!(paths.codex_config, fixture.root.join(".codex/config.toml"));
    assert!(startup_paths("relative".into(), &environment, vec![]).is_err());
    assert!(
        startup_paths(
            fixture.root.join("store"),
            &DiscoveryEnvironment::default(),
            vec![]
        )
        .is_err()
    );
    assert_eq!(numeric_version("product 1.2.3 raw data"), Some("1.2.3"));
    assert_eq!(numeric_version("no version"), None);
    assert!(!format!("{:?}", Context::default()).contains("store"));
}

#[test]
fn omitted_startup_option_never_resolves_native_configuration() {
    let fixture = Fixture::new();
    assert!(
        Context::from_startup(&fixture.config())
            .unwrap()
            .initialized
            .is_none()
    );
}

#[test]
fn api_only_startup_accepts_agent_config_root_and_keeps_actual_roots_protected() {
    let fixture = Fixture::new();
    let mut config = crate::parse_arguments([
        OsString::from("--workspace"),
        fixture.root.join("workspace").into_os_string(),
        OsString::from("--private-state"),
        fixture.root.join("private").into_os_string(),
        OsString::from("--project"),
        OsString::from("api-only"),
        OsString::from("--agent-config-root"),
        fixture.root.join("channels").into_os_string(),
    ])
    .unwrap();
    assert!(config.web_dir.as_os_str().is_empty());
    let forbidden = startup_forbidden_roots(&config);
    assert_eq!(
        forbidden,
        vec![config.workspace.clone(), config.private_state.clone()]
    );
    assert!(validate_startup_root(config.agent_config_root.as_ref().unwrap(), &forbidden).is_ok());
    for root in [&config.workspace, &config.private_state] {
        assert!(validate_startup_root(root, &forbidden).is_err());
    }
    config.web_dir = fixture.root.join("web");
    let forbidden = startup_forbidden_roots(&config);
    assert_eq!(forbidden.len(), 3);
    assert!(validate_startup_root(&config.web_dir, &forbidden).is_err());
}

#[test]
fn initialization_reason_categories_never_guess_or_expose_storage_content() {
    for (error, expected) in [
        (AgentConfigError::UnsafePath, "invalid_root"),
        (AgentConfigError::PathOverlap, "invalid_root"),
        (
            AgentConfigError::UnsupportedSchema,
            "storage_schema_unsupported",
        ),
        (AgentConfigError::StorageUnavailable, "storage_unavailable"),
        (AgentConfigError::InvalidInput(KEY), "storage_unavailable"),
    ] {
        assert_eq!(InitializationFailure::from(error).code(), expected);
    }
    let acl = StartupAcl {
        backend: Arc::new(FakeAcl),
        failed: AtomicBool::new(false),
    };
    acl.copy_acl(
        FilePath::new("unused-source"),
        FilePath::new("unused-destination"),
    )
    .unwrap();
    assert!(!acl.failed.load(Ordering::Relaxed));
}

#[tokio::test]
async fn failed_background_worker_becomes_unavailable_instead_of_starting_forever() {
    let context = Context::background(|| panic!("synthetic initialization worker failure"));
    let router = router(context.clone());
    tokio::time::timeout(Duration::from_secs(5), async {
        while context.initialized.as_ref().unwrap().get().is_none() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    for path in ["", "/", "/catalog", "/anything"] {
        let (status, result) = call(&router, "GET", path, Value::Null).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(result["error"]["code"], "agent_config_unavailable");
        assert_eq!(result["error"]["reason"], "worker_unavailable");
        assert!(!result.to_string().contains("synthetic"));
    }
    assert_eq!(
        context.get().err().unwrap().code,
        "agent_config_unavailable"
    );
}

#[test]
fn startup_root_rejects_only_invalid_lexical_layout_without_filesystem_io() {
    let fixture = Fixture::new();
    let forbidden = vec![
        fixture.root.join("workspace"),
        fixture.root.join("private"),
        fixture.root.join("web"),
    ];
    for root in [
        PathBuf::from("relative"),
        fixture.root.join("not-created/../channels"),
        fixture.root.clone(),
        fixture.root.join("workspace"),
        fixture.root.join("private/channels"),
        fixture.root.join("web/channels"),
    ] {
        assert_eq!(
            validate_startup_root(&root, &forbidden),
            Err(StartupError::InvalidArguments)
        );
    }
    assert!(validate_startup_root(&fixture.root.join("workspace-other"), &forbidden).is_ok());
    // File state, permissions and content are not interpreted by this preflight.
    let file = fixture.root.join("not-a-directory");
    fs::write(&file, KEY).unwrap();
    assert!(validate_startup_root(&file, &forbidden).is_ok());
    #[cfg(windows)]
    assert_eq!(
        validate_startup_root(
            &PathBuf::from(
                fixture
                    .root
                    .join("WORKSPACE/CHANNELS")
                    .to_string_lossy()
                    .to_uppercase()
            ),
            &forbidden
        ),
        Err(StartupError::InvalidArguments)
    );
}

#[test]
fn custom_agent_environment_templates_participate_in_the_startup_snapshot() {
    let fixture = Fixture::new();
    let builtin = builtin_catalog().unwrap();
    let builtin_count = builtin.agents.len();
    let mut entry = serde_json::to_value(&builtin.agents[0]).unwrap();
    entry["id"] = json!("custom-env");
    entry["config_paths"] =
        json!([{"platform":"any","alternatives":["{env:CUSTOM_AGENT_HOME}/config"]}]);
    fs::write(
        fixture.root.join("agents.d/custom.json"),
        json!({"schema_version":1,"agents":[entry]}).to_string(),
    )
    .unwrap();
    let (catalog, diagnostics) = load_catalog(Some(fixture.root.join("agents.d"))).unwrap();
    assert_eq!(catalog.agents.len(), builtin_count + 1);
    assert!(diagnostics.is_empty());
    let custom_root = fixture.root.join("custom-config");
    let environment = startup_environment(&catalog, |name| match name {
        "CUSTOM_AGENT_HOME" => Some(custom_root.clone().into_os_string()),
        "USERPROFILE" => Some(fixture.root.clone().into_os_string()),
        "HOME" => Some(fixture.root.join("not-selected").into_os_string()),
        _ => None,
    });
    assert_eq!(
        environment.variables.get("CUSTOM_AGENT_HOME"),
        Some(&custom_root)
    );
    assert_eq!(environment.home, Some(fixture.root.clone()));
    assert_eq!(load_catalog(None).unwrap().0.agents.len(), builtin_count);
}

#[test]
fn error_mapping_and_version_projection_are_stable_and_non_sensitive() {
    for kind in [
        CustomAgentDiagnosticKind::InvalidDocument,
        CustomAgentDiagnosticKind::UnsafeOrUnreadableFile,
        CustomAgentDiagnosticKind::FileTooLarge,
        CustomAgentDiagnosticKind::TooManyFiles,
        CustomAgentDiagnosticKind::IdConflict,
    ] {
        assert!(!custom_diagnostic_code(kind).is_empty());
    }
    // `AgentConfigError::InvalidInput` carries only a compile-time `&'static str`
    // diagnostic message; `agent_error` intentionally surfaces that static text
    // while dynamic payloads (such as `ConfigDrift`) are never echoed.
    let static_reason = "应用前请选择默认模型。";
    let invalid = agent_error(AgentConfigError::InvalidInput(static_reason));
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    assert_eq!(invalid.code, "invalid_config");
    assert_eq!(invalid.message, static_reason);
    for (error, code) in [
        (AgentConfigError::NotFound, "not_found"),
        (AgentConfigError::VersionConflict, "version_conflict"),
        (AgentConfigError::PreviewExpired, "preview_expired"),
        (AgentConfigError::PreviewStale, "preview_stale"),
        (
            AgentConfigError::ConfigDrift(vec!["private payload".into()]),
            "config_drift",
        ),
        (AgentConfigError::ProviderIdConflict, "provider_id_conflict"),
        (AgentConfigError::ActiveChannel, "active_channel"),
        (AgentConfigError::CommandConflict, "command_conflict"),
        (
            AgentConfigError::UnsupportedProtocol,
            "protocol_not_supported",
        ),
        (
            AgentConfigError::InvalidNativeConfiguration,
            "native_config_invalid",
        ),
        (
            AgentConfigError::ConfirmationRequired,
            "confirmation_required",
        ),
        (AgentConfigError::Busy, "busy"),
        (AgentConfigError::StorageUnavailable, "storage_unavailable"),
        (AgentConfigError::UnsafePath, "storage_unavailable"),
        (AgentConfigError::PathOverlap, "storage_unavailable"),
        (AgentConfigError::UnsupportedSchema, "storage_unavailable"),
    ] {
        let result = agent_error(error);
        assert_eq!(result.code, code);
        assert!(!result.message.contains("private payload"));
    }
    let Json(result)=view(json!({"version":u64::MAX,"schema_version":1,"items":[{"channel_version":1,"unchanged":2}],"none":null})).unwrap();
    assert_eq!(result["version"], u64::MAX.to_string());
    assert_eq!(result["items"][0]["channel_version"], "1");
    assert_eq!(result["schema_version"], 1);
    assert!(identity("").is_err());
    assert!(identity(&"x".repeat(97)).is_err());
    assert!(identity("a_b-c").is_ok());
}
