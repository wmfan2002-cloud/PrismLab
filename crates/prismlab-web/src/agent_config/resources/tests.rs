use super::*;
use axum::{body::Body, http::Request, middleware};
use http_body_util::BodyExt;
use prismlab_host::agent_config::{
    AclBackend, AgentConfigPaths, AgentConfigService, DiscoveryEnvironment,
};
use std::{
    fs,
    path::{Path as FilePath, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use tower::ServiceExt;

#[path = "routing_tests.rs"]
mod routing_tests;

static NEXT: AtomicU64 = AtomicU64::new(0);
const SECRET: &str = "synthetic-resource-http-key";
struct FakeAcl;
impl AclBackend for FakeAcl {
    fn secure_private_directory(&self, _: &FilePath) -> Result<(), AgentConfigError> {
        Ok(())
    }
    fn copy_acl(&self, _: &FilePath, _: &FilePath) -> Result<(), AgentConfigError> {
        Ok(())
    }
}
struct Fixture {
    root: PathBuf,
    router: Router,
    service: Arc<AgentConfigService>,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-resource-http-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("native")).unwrap();
        let service = Arc::new(
            AgentConfigService::open_with_acl(
                AgentConfigPaths {
                    private_root: root.join("private"),
                    claude_settings: root.join("native/claude.json"),
                    codex_config: root.join("native/codex.toml"),
                    forbidden_roots: vec![root.join("project")],
                },
                Arc::new(FakeAcl),
            )
            .unwrap(),
        );
        let context = Context::configured(
            service.clone(),
            DiscoveryEnvironment {
                home: Some(root.join("native")),
                ..Default::default()
            },
            None,
        )
        .unwrap();
        let router = super::super::routes(context).layer(middleware::from_fn_with_state(
            crate::security::Security {
                host: "127.0.0.1:3847".into(),
                origin: "http://127.0.0.1:3847".into(),
                token: Arc::new("test-user".into()),
            },
            crate::security::protect,
        ));
        Self {
            root,
            router,
            service,
        }
    }
    async fn request(
        &self,
        method: &str,
        suffix: &str,
        value: Value,
        token: &str,
    ) -> (StatusCode, Value) {
        let response = self
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(format!("/api/v1/agent-config/resources{suffix}"))
                    .header("host", "127.0.0.1:3847")
                    .header("origin", "http://127.0.0.1:3847")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(value.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.headers()["cache-control"], "no-store");
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(!text.contains(SECRET));
        (status, serde_json::from_str(&text).unwrap())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if self.root.is_absolute()
            && self.root.starts_with(std::env::temp_dir())
            && self.root.file_name().is_some_and(|name| {
                name.to_string_lossy()
                    .starts_with("prismlab-resource-http-")
            })
        {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

fn body(command: &str, version: &str) -> Value {
    json!({"command_id":command,"expected_version":version,"definition":{"kind":"mcp","name":"docs","description":"文档","transport":"http","command":null,"url":"https://docs.example.invalid/mcp","args":{"op":"clear"},"env":{},"headers":{"Authorization":{"op":"set","value":SECRET}}}})
}

#[tokio::test]
async fn local_resource_inventory_import_is_authenticated_masked_and_confirmed() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("native/.claude.json"), format!(r#"{{"mcpServers":{{"docs":{{"command":"node","args":["{SECRET}"],"env":{{"KEY":"{SECRET}"}}}}}}}}"#)).unwrap();
    assert_eq!(
        fixture
            .request("GET", "/local", Value::Null, "wrong")
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    let (status, inventory) = fixture
        .request("GET", "/local", Value::Null, "test-user")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(inventory["items"].as_array().unwrap().len(), 1);
    assert_eq!(inventory["items"][0]["name"], "docs");
    let body = json!({"local_id":inventory["items"][0]["local_id"],"resource_id":"imported-docs","name":"Imported docs"});
    let (status, preview) = fixture
        .request("POST", "/local/preview", body, "test-user")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(preview["definition"]["env"]["KEY"], "••••••••");
    let mut body = json!({"command_id":"import-local","preview_id":preview["preview_id"],"resource_id":"imported-docs","confirmed":false});
    assert_ne!(
        fixture
            .request("POST", "/local/import", body.clone(), "test-user")
            .await
            .0,
        StatusCode::OK
    );
    body["confirmed"] = json!(true);
    let (status, receipt) = fixture
        .request("POST", "/local/import", body.clone(), "test-user")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(receipt["resource"]["version"], "1");
    assert_eq!(
        fixture
            .request("POST", "/local/import", body, "test-user")
            .await
            .1,
        receipt
    );
    let saved = fixture.request("GET", "", Value::Null, "test-user").await.1;
    assert_eq!(saved["items"][0]["definition"]["name"], "Imported docs");
    assert_eq!(saved["items"][0]["definition"]["args"][0], "••••••••");
}

#[tokio::test]
async fn pinned_skill_import_uses_authenticated_bounded_upload_and_exposes_metadata_only() {
    let fixture = Fixture::new();
    let input = json!({"command_id":"skill-import","expected_version":"0","definition":{"kind":"skill","name":"Review","description":"uploaded","bundle":{"files":[{"path":"SKILL.md","text":"---\nname: review\ndescription: Evidence\n---\nReview material"},{"path":"refs/a.txt","text":"a".repeat(120_000)},{"path":"refs/b.txt","text":"b".repeat(120_000)}]}}});
    assert_eq!(
        fixture
            .request("PUT", "/review", input.clone(), "wrong")
            .await
            .0,
        StatusCode::UNAUTHORIZED
    );
    let (status, saved) = fixture.request("PUT", "/review", input, "test-user").await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let (status, items) = fixture.request("GET", "", Value::Null, "test-user").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(items["items"][0]["definition"]["kind"], "skill");
    assert_eq!(
        items["items"][0]["definition"]["files"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert!(items["items"][0]["definition"].get("bundle").is_none());
    assert!(!fixture.root.join("native/codex.toml").exists());
    assert!(!fixture.root.join("private/resource-snapshots").exists());
}

#[tokio::test]
async fn authenticated_resource_crud_has_masked_receipts_versions_and_retries() {
    let fixture = Fixture::new();
    assert_eq!(
        fixture.request("GET", "", Value::Null, "bad").await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        fixture.request("GET", "", Value::Null, "test-user").await.1,
        json!({"items":[]})
    );
    let (status, saved) = fixture
        .request("PUT", "/docs", body("save-one", "0"), "test-user")
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["resource"]["version"], "1");
    assert_eq!(saved["resource"]["name"], "docs");
    assert!(saved["resource"].get("definition").is_none());
    assert_eq!(
        fixture.request("GET", "", Value::Null, "test-user").await.1["items"][0]["definition"]["headers"]
            ["Authorization"],
        "••••••••"
    );
    assert_eq!(
        fixture
            .request("PUT", "/docs", body("save-one", "0"), "test-user")
            .await
            .1,
        saved
    );
    assert_eq!(
        fixture
            .request("GET", "/operations/save-one", Value::Null, "test-user")
            .await
            .1,
        saved
    );
    assert_eq!(
        fixture
            .request("PUT", "/docs", body("stale", "0"), "test-user")
            .await
            .0,
        StatusCode::CONFLICT
    );
    let duplicate = fixture
        .request("PUT", "/other", body("duplicate", "0"), "test-user")
        .await;
    assert_eq!(duplicate.1["error"]["code"], "duplicate_resource");
    let remove = json!({"command_id":"remove","expected_version":"1"});
    assert_eq!(
        fixture
            .request("POST", "/docs/delete", remove.clone(), "test-user")
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        fixture
            .request("POST", "/docs/delete", remove, "test-user")
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        fixture.request("GET", "", Value::Null, "test-user").await.1,
        json!({"items":[]})
    );
    assert!(!fixture.root.join("native/claude.json").exists());
    assert!(
        fixture
            .root
            .join("private/resources.previous.json")
            .is_file()
    );
}

#[tokio::test]
async fn resource_validation_errors_do_not_echo_request_values() {
    let fixture = Fixture::new();
    let mut invalid = body("bad", "0");
    invalid["definition"]["unexpected"] = json!(SECRET);
    assert_eq!(
        fixture
            .request("PUT", "/docs", invalid, "test-user")
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let mut masked = body("mask", "0");
    masked["definition"]["headers"]["Authorization"]["value"] = json!("••••••••");
    assert_eq!(
        fixture.request("PUT", "/docs", masked, "test-user").await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        fixture
            .request("GET", "/operations/missing", Value::Null, "test-user")
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn http_mcp_allow_private_network_defaults_false_round_trips_and_rejects_stdio() {
    let fixture = Fixture::new();
    // Existing payload shape omitting `allow_private_network` remains accepted and defaults to false.
    let (status, saved) = fixture
        .request(
            "PUT",
            "/remote-docs",
            body("create-default", "0"),
            "test-user",
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["resource"]["version"], "1");
    let (_, listed) = fixture.request("GET", "", Value::Null, "test-user").await;
    assert_eq!(
        listed["items"][0]["definition"]["allow_private_network"],
        json!(false)
    );

    // Explicitly opting in bumps the version and exposes `allow_private_network: true`.
    let mut opt_in = body("enable-private", "1");
    opt_in["definition"]["headers"]["Authorization"] = json!({"op": "keep"});
    opt_in["definition"]["allow_private_network"] = json!(true);
    let (status, updated) = fixture
        .request("PUT", "/remote-docs", opt_in, "test-user")
        .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["resource"]["version"], "2");
    let (_, listed) = fixture.request("GET", "", Value::Null, "test-user").await;
    assert_eq!(
        listed["items"][0]["definition"]["allow_private_network"],
        json!(true)
    );
    assert_eq!(
        listed["items"][0]["definition"]["headers"]["Authorization"],
        "••••••••"
    );

    // Opting back out bumps the version and returns `allow_private_network: false`.
    let mut opt_out = body("disable-private", "2");
    opt_out["definition"]["headers"]["Authorization"] = json!({"op": "keep"});
    opt_out["definition"]["allow_private_network"] = json!(false);
    let (status, reverted) = fixture
        .request("PUT", "/remote-docs", opt_out, "test-user")
        .await;
    assert_eq!(status, StatusCode::OK, "{reverted}");
    assert_eq!(reverted["resource"]["version"], "3");
    let (_, listed) = fixture.request("GET", "", Value::Null, "test-user").await;
    assert_eq!(
        listed["items"][0]["definition"]["allow_private_network"],
        json!(false)
    );

    // Stdio MCP servers reject `allow_private_network: true`, while omitting it succeeds with false.
    let stdio_bad = json!({
        "command_id": "stdio-bad",
        "expected_version": "0",
        "definition": {
            "kind": "mcp",
            "name": "local-stdio",
            "description": "stdio",
            "transport": "stdio",
            "command": "node",
            "url": null,
            "args": {"op": "clear"},
            "env": {},
            "headers": {},
            "allow_private_network": true
        }
    });
    assert_eq!(
        fixture
            .request("PUT", "/local-stdio", stdio_bad, "test-user")
            .await
            .0,
        StatusCode::BAD_REQUEST
    );

    let stdio_ok = json!({
        "command_id": "stdio-ok",
        "expected_version": "0",
        "definition": {
            "kind": "mcp",
            "name": "local-stdio",
            "description": "stdio",
            "transport": "stdio",
            "command": "node",
            "url": null,
            "args": {"op": "clear"},
            "env": {},
            "headers": {}
        }
    });
    assert_eq!(
        fixture
            .request("PUT", "/local-stdio", stdio_ok, "test-user")
            .await
            .0,
        StatusCode::OK
    );
    let (_, listed) = fixture.request("GET", "", Value::Null, "test-user").await;
    let stdio_item = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["resource_id"] == "local-stdio")
        .unwrap();
    assert_eq!(
        stdio_item["definition"]["allow_private_network"],
        json!(false)
    );
}
