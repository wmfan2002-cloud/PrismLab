use super::*;

#[path = "conversation_http.rs"]
mod conversation_http;
#[path = "directory_picker_http.rs"]
mod directory_picker_http;
#[path = "execution_policy_http.rs"]
mod execution_policy_http;
#[path = "fine_rule_routes.rs"]
mod fine_rule_routes;
#[path = "projects_contention.rs"]
mod projects_contention;
#[path = "team_overview_http.rs"]
mod team_overview_http;
#[path = "team_preferences_scratch_http.rs"]
mod team_preferences_scratch_http;
#[path = "tool_evidence_http.rs"]
mod tool_evidence_http;

use axum::{
    body::Body,
    http::{Request, StatusCode},
    response::IntoResponse,
};
use http_body_util::BodyExt;
use prismlab_application::*;
use prismlab_domain::*;
use prismlab_host::agent_config::{
    AclBackend, AgentConfigError, AgentConfigPaths, DiscoveryEnvironment,
};
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    sync::{
        Condvar,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tower::ServiceExt;

static NEXT: AtomicU64 = AtomicU64::new(1);

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "prismlab-web-{}-{time}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        for dir in ["workspace", "private", "web"] {
            fs::create_dir(root.join(dir)).unwrap();
        }
        fs::write(root.join("web/index.html"), "<!doctype html><html><body><div id=\"root\"></div><script src=\"/app.js\"></script></body></html>").unwrap();
        fs::write(
            root.join("web/app.js"),
            "document.getElementById('root').textContent = 'PrismLab';",
        )
        .unwrap();
        Self { root }
    }
    fn config(&self) -> Config {
        Config {
            workspace: self.root.join("workspace"),
            private_state: self.root.join("private"),
            project: ProjectId::new("test-project").unwrap(),
            web_dir: self.root.join("web"),
            port: 0,
            ready_file: None,
            parent_stdin: false,
            agent_config_root: None,
        }
    }
    fn database(&self) -> Database {
        Database::open(
            &self.root.join("private/lab.sqlite"),
            ProjectId::new("test-project").unwrap(),
        )
        .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // This unique root and all children are created solely by this fixture.
        let _ = fs::remove_dir_all(&self.root);
    }
}

async fn request(
    server: &LocalServer,
    method: &str,
    path: &str,
    body: Value,
) -> (StatusCode, Value) {
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("host", server.address.to_string())
                .header("authorization", format!("Bearer {}", server.token))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

/// Posts an idempotent command and retries a transient optimistic conflict
/// caused by the asynchronous coordinator warmup committing its session.
async fn post_versioned(
    server: &LocalServer,
    prefix: &str,
    path: &str,
    mut body: Value,
) -> (Value, Value) {
    for attempt in 0..40 {
        let expected = request(server, "GET", prefix, Value::Null).await.1["version"].clone();
        body["expected_version"] = expected.clone();
        let (status, value) =
            request(server, "POST", &format!("{prefix}/{path}"), body.clone()).await;
        if status == StatusCode::OK {
            return (value, expected);
        }
        assert_eq!(
            value["error"]["code"], "version_conflict",
            "{path}: {value}"
        );
        assert!(attempt < 39, "{path}: {value}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    unreachable!()
}

fn html_document_with_bytes(byte_count: usize) -> String {
    const PREFIX: &str = "<!doctype html><html><body>";
    const SUFFIX: &str = "</body></html>";
    assert!(byte_count >= PREFIX.len() + SUFFIX.len());
    format!(
        "{PREFIX}{}{SUFFIX}",
        "x".repeat(byte_count - PREFIX.len() - SUFFIX.len())
    )
}

fn requirements(goal: &str) -> Value {
    json!({"goal":goal,"work_scope":"workspace/src","deliverables":["研究记录"],"acceptance_criteria":["数据可复核"]})
}

#[tokio::test]
async fn local_server_admission_accepts_valid_256_kib_html() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let html = html_document_with_bytes(256 * 1024);

    let (status, response) = request(
        &server,
        "POST",
        "/api/v1/html-sandbox",
        json!({"html": html}),
    )
    .await;

    assert_eq!(status, StatusCode::OK, "{response}");
    assert_eq!(response["bytes"].as_u64(), Some((256 * 1024) as u64));
    assert!(
        response["url"]
            .as_str()
            .unwrap()
            .starts_with("/sandbox/html/")
    );
}

#[tokio::test]
async fn local_server_admission_returns_html_too_large_for_512_kib_plus_one() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let html = html_document_with_bytes(512 * 1024 + 1);

    let (status, response) = request(
        &server,
        "POST",
        "/api/v1/html-sandbox",
        json!({"html": html}),
    )
    .await;

    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{response}");
    assert_eq!(response["error"]["code"], "html_too_large");
}

async fn create_task(server: &LocalServer, id: &str, goal: &str) -> Value {
    let (status, response) = request(
        server,
        "POST",
        "/api/v1/tasks",
        json!({"command_id":format!("create-{id}"),"task_id":id,"requirements":requirements(goal)}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{response}");
    response
}

#[tokio::test]
async fn inspection_waits_for_a_slot_and_times_out_without_starting_work() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let state = server.default_project();
    let held = state
        .work_slots
        .clone()
        .acquire_many_owned(WORK_SLOTS as u32)
        .await
        .unwrap();
    let reading = state.inspect(|_| Ok(()));
    tokio::pin!(reading);
    assert!(
        tokio::time::timeout(Duration::from_millis(40), &mut reading)
            .await
            .is_err()
    );
    drop(held);
    tokio::time::timeout(Duration::from_secs(1), reading)
        .await
        .unwrap()
        .unwrap();

    let _held = state
        .work_slots
        .clone()
        .acquire_many_owned(WORK_SLOTS as u32)
        .await
        .unwrap();
    let calls = Arc::new(AtomicU64::new(0));
    let observed = calls.clone();
    let error = tokio::time::timeout(
        Duration::from_secs(3),
        state.inspect(move |_| {
            observed.fetch_add(1, Ordering::Relaxed);
            Ok(())
        }),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert_eq!(error.code, "busy");
    assert_eq!(calls.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn agent_config_routes_are_registered_but_disabled_without_the_startup_option() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    for path in [
        "/catalog",
        "/channels",
        "/agents/claude/applied",
        "/checks/missing",
    ] {
        let (status, response) = request(
            &server,
            "GET",
            &format!("/api/v1/agent-config{path}"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(response["error"]["code"], "agent_config_not_configured");
    }
}

#[derive(Default)]
struct InitializationAcl {
    calls: AtomicU64,
    fail: bool,
    gate: Option<(Mutex<bool>, Condvar)>,
}

impl AclBackend for InitializationAcl {
    fn secure_private_directory(&self, _: &Path) -> Result<(), AgentConfigError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        if let Some((lock, ready)) = &self.gate {
            let _guard = ready
                .wait_while(lock.lock().unwrap(), |released| !*released)
                .unwrap();
        }
        if self.fail {
            Err(AgentConfigError::StorageUnavailable)
        } else {
            Ok(())
        }
    }

    fn copy_acl(&self, _: &Path, _: &Path) -> Result<(), AgentConfigError> {
        panic!("initialization must not write a native configuration")
    }
}

struct ReleaseInitialization(Arc<InitializationAcl>);
impl Drop for ReleaseInitialization {
    fn drop(&mut self) {
        if let Some((lock, ready)) = &self.0.gate {
            *lock.lock().unwrap() = true;
            ready.notify_all();
        }
    }
}

fn agent_config_paths(fixture: &Fixture) -> AgentConfigPaths {
    AgentConfigPaths {
        private_root: fixture.root.join("channels"),
        claude_settings: fixture.root.join("synthetic-native/settings.json"),
        codex_config: fixture.root.join("synthetic-native/config.toml"),
        forbidden_roots: vec![
            fixture.root.join("workspace"),
            fixture.root.join("private"),
            fixture.root.join("web"),
        ],
    }
}

async fn wait_for_agent_config(server: &LocalServer) -> (StatusCode, Value) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let response =
                request(server, "GET", "/api/v1/agent-config/channels", Value::Null).await;
            if response.1["error"]["code"] != "agent_config_starting" {
                return response;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn slow_agent_config_initialization_never_blocks_lab_and_transitions_in_place() {
    let fixture = Fixture::new();
    let acl = Arc::new(InitializationAcl {
        gate: Some((Mutex::new(false), Condvar::new())),
        ..InitializationAcl::default()
    });
    let release = ReleaseInitialization(acl.clone());
    let context = crate::agent_config::Context::initializing_with_acl(
        agent_config_paths(&fixture),
        DiscoveryEnvironment::default(),
        acl.clone(),
    );
    let server = tokio::time::timeout(
        Duration::from_secs(10),
        LocalServer::bind_with_agent_config(fixture.config(), context),
    )
    .await
    .unwrap()
    .unwrap();
    create_task(&server, "during-init", "渠道初始化不阻塞任务功能").await;
    for (method, path, body) in [
        ("GET", "", Value::Null),
        ("GET", "/", Value::Null),
        ("GET", "/catalog", Value::Null),
        ("GET", "/unknown", Value::Null),
        ("POST", "/checks", json!({"unknown":true})),
    ] {
        let (status, response) = request(
            &server,
            method,
            &format!("/api/v1/agent-config{path}"),
            body,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::SERVICE_UNAVAILABLE,
            "{method} {path}: {response}"
        );
        assert_eq!(response["error"]["code"], "agent_config_starting");
        assert!(response["error"].get("reason").is_none());
    }
    drop(release);
    assert_eq!(
        wait_for_agent_config(&server).await,
        (StatusCode::OK, json!({"items":[]}))
    );
    assert_eq!(
        request(&server, "GET", "/api/v1/agent-config/catalog", Value::Null)
            .await
            .0,
        StatusCode::OK
    );
    for path in ["", "/", "/unknown"] {
        assert_eq!(
            request(
                &server,
                "GET",
                &format!("/api/v1/agent-config{path}"),
                Value::Null
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
    }
    assert_eq!(acl.calls.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn failed_acl_only_disables_agent_config_and_is_not_automatically_retried() {
    let fixture = Fixture::new();
    let acl = Arc::new(InitializationAcl {
        fail: true,
        ..InitializationAcl::default()
    });
    let context = crate::agent_config::Context::initializing_with_acl(
        agent_config_paths(&fixture),
        DiscoveryEnvironment::default(),
        acl.clone(),
    );
    let server = LocalServer::bind_with_agent_config(fixture.config(), context)
        .await
        .unwrap();
    let (status, failed) = wait_for_agent_config(&server).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(failed["error"]["code"], "agent_config_unavailable");
    assert_eq!(failed["error"]["reason"], "acl_unavailable");
    for _ in 0..3 {
        assert_eq!(
            request(
                &server,
                "POST",
                "/api/v1/agent-config/channels/a/delete",
                json!({"unknown":true})
            )
            .await
            .1,
            failed
        );
    }
    assert!(!failed.to_string().contains(fixture.root.to_str().unwrap()));
    assert_eq!(acl.calls.load(Ordering::Relaxed), 1);
    create_task(&server, "after-acl-failure", "渠道不可用时其余功能仍可用").await;
}

#[tokio::test]
async fn broken_channel_storage_only_disables_agent_config_without_repair_or_retry() {
    for (content, reason) in [
        (
            "{ synthetic-sensitive-broken-content",
            "storage_unavailable",
        ),
        (
            r#"{"schema_version":999,"channels":{},"deleted":[],"commands":{}}"#,
            "storage_schema_unsupported",
        ),
    ] {
        let fixture = Fixture::new();
        let paths = agent_config_paths(&fixture);
        fs::create_dir(&paths.private_root).unwrap();
        fs::write(paths.private_root.join("channels.json"), content).unwrap();
        let acl = Arc::new(InitializationAcl::default());
        let context = crate::agent_config::Context::initializing_with_acl(
            paths.clone(),
            DiscoveryEnvironment::default(),
            acl.clone(),
        );
        let server = LocalServer::bind_with_agent_config(fixture.config(), context)
            .await
            .unwrap();
        let (status, failed) = wait_for_agent_config(&server).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(failed["error"]["code"], "agent_config_unavailable");
        assert_eq!(failed["error"]["reason"], reason);
        assert!(!failed.to_string().contains("synthetic-sensitive"));
        assert!(!failed.to_string().contains(fixture.root.to_str().unwrap()));
        assert_eq!(
            fs::read_to_string(paths.private_root.join("channels.json")).unwrap(),
            content
        );
        fs::remove_file(paths.private_root.join("channels.json")).unwrap();
        assert_eq!(
            request(&server, "GET", "/api/v1/agent-config/channels", Value::Null)
                .await
                .1,
            failed
        );
        assert_eq!(acl.calls.load(Ordering::Relaxed), 1);
        create_task(&server, "after-storage-failure", "存储失败不影响 Lab").await;
    }
}

#[tokio::test]
async fn invalid_agent_config_root_state_is_deferred_but_bad_arguments_remain_fatal() {
    let fixture = Fixture::new();
    let paths = agent_config_paths(&fixture);
    fs::write(&paths.private_root, "synthetic-root-is-file").unwrap();
    let acl = Arc::new(InitializationAcl::default());
    let context = crate::agent_config::Context::initializing_with_acl(
        paths,
        DiscoveryEnvironment::default(),
        acl.clone(),
    );
    let server = LocalServer::bind_with_agent_config(fixture.config(), context)
        .await
        .unwrap();
    let (status, failed) = wait_for_agent_config(&server).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(failed["error"]["code"], "agent_config_unavailable");
    assert_eq!(failed["error"]["reason"], "invalid_root");
    assert_eq!(acl.calls.load(Ordering::Relaxed), 0);
    assert_eq!(
        request(&server, "GET", "/api/v1/tasks", Value::Null)
            .await
            .0,
        StatusCode::OK
    );
    drop(server);
    for root in [
        PathBuf::from("relative"),
        fixture.root.join("workspace"),
        fixture.root.join("private/channels"),
        fixture.root.join("web/channels"),
    ] {
        let mut config = fixture.config();
        config.agent_config_root = Some(root);
        assert_eq!(
            LocalServer::bind(config).await.unwrap_err(),
            StartupError::InvalidArguments
        );
    }
}

#[tokio::test]
async fn real_store_roundtrip_revisions_controls_and_idempotency() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let created = create_task(&server, "task", "检查新的方法").await;
    assert_eq!(created["committed_version"], "1");
    assert_eq!(created["task"]["version"], "1");
    assert_eq!(created["task"]["coordinator_id"], Value::Null);
    assert_eq!(created["task"]["status"], "awaiting_authorization");
    assert_eq!(created["task"]["runs"], json!([]));
    let command = json!({"command_id":"pause","expected_version":"1","action":{"type":"pause","reason":"核对材料"}});
    let (status, paused) = request(
        &server,
        "POST",
        "/api/v1/tasks/task/commands",
        command.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(paused["task"]["status"], "paused");
    assert_eq!(
        paused["task"]["available_actions"],
        json!(["revise", "resume", "cancel"])
    );
    assert_eq!(
        request(
            &server,
            "POST",
            "/api/v1/tasks/task/commands",
            command.clone()
        )
        .await
        .1,
        paused
    );
    let revised = request(&server, "POST", "/api/v1/tasks/task/commands", json!({"command_id":"revision","expected_version":"2","action":{"type":"revise","expected_revision":1,"reason":"补充对照","requirements":requirements("修订目标")}})).await;
    assert_eq!(revised.0, StatusCode::OK);
    assert_eq!(revised.1["task"]["current_revision"]["number"], 2);
    assert_eq!(revised.1["task"]["version"], "3");
    assert_eq!(
        revised.1["task"]["revisions"][0]["requirements"]["goal"],
        "检查新的方法"
    );
    assert_eq!(revised.1["task"]["status"], "paused");
    let replayed = request(&server, "POST", "/api/v1/tasks/task/commands", command).await;
    assert_eq!(replayed.1["committed_version"], "2");
    assert_eq!(replayed.1["task"]["version"], "3");
    let (status, _) = request(
        &server,
        "POST",
        "/api/v1/tasks/task/commands",
        json!({"command_id":"resume","expected_version":"3","action":{"type":"resume"}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, cancelled) = request(&server, "POST", "/api/v1/tasks/task/commands", json!({"command_id":"cancel","expected_version":"4","action":{"type":"cancel","reason":"终止当前方案"}})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cancelled["task"]["available_actions"], json!([]));
    assert_eq!(cancelled["task"]["status"], "cancelled");
    let old_token = server.token.clone();
    drop(server);
    let reopened = LocalServer::bind(fixture.config()).await.unwrap();
    assert_ne!(old_token, reopened.token);
    let loaded = request(&reopened, "GET", "/api/v1/tasks/task", Value::Null).await;
    assert_eq!(loaded.1, cancelled["task"]);
}

#[tokio::test]
async fn command_conflicts_are_explicit_and_never_mutate() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    create_task(&server, "task", "goal").await;
    let cases = [
        (
            json!({"command_id":"stale","expected_version":"0","action":{"type":"pause","reason":"r"}}),
            "version_conflict",
        ),
        (
            json!({"command_id":"create-task","expected_version":"1","action":{"type":"pause","reason":"r"}}),
            "idempotency_conflict",
        ),
        (
            json!({"command_id":"bad-transition","expected_version":"1","action":{"type":"resume"}}),
            "invalid_transition",
        ),
        (
            json!({"command_id":"revise-stale","expected_version":"1","action":{"type":"revise","expected_revision":2,"reason":"r","requirements":requirements("x")}}),
            "invalid_transition",
        ),
    ];
    for (body, code) in cases {
        let (status, response) =
            request(&server, "POST", "/api/v1/tasks/task/commands", body).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(response["error"]["code"], code);
    }
    let view = request(&server, "GET", "/api/v1/tasks/task", Value::Null)
        .await
        .1;
    assert_eq!(view["version"], "1");
    assert_eq!(view["current_revision"]["number"], 1);
    let missing = request(&server, "GET", "/api/v1/tasks/missing", Value::Null).await;
    assert_eq!(missing.0, StatusCode::NOT_FOUND);
    assert_eq!(missing.1["error"]["code"], "not_found");
}

#[tokio::test]
async fn task_and_audit_pages_are_bounded_and_cursors_are_lossless() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    for id in ["z", "a", "m"] {
        create_task(&server, id, id).await;
    }
    let first = request(&server, "GET", "/api/v1/tasks?limit=2", Value::Null)
        .await
        .1;
    assert_eq!(first["items"][0]["id"], "a");
    assert_eq!(first["items"][1]["id"], "m");
    assert_eq!(first["next_after"], "m");
    let last = request(&server, "GET", "/api/v1/tasks?limit=2&after=m", Value::Null)
        .await
        .1;
    assert_eq!(last["items"][0]["id"], "z");
    assert_eq!(last["next_after"], Value::Null);
    request(&server, "POST", "/api/v1/tasks/a/commands", json!({"command_id":"pause-a","expected_version":"1","action":{"type":"pause","reason":"r"}})).await;
    let first = request(&server, "GET", "/api/v1/tasks/a/audit?limit=1", Value::Null)
        .await
        .1;
    assert_eq!(first["items"][0]["command_id"], "create-a");
    assert_eq!(first["items"][0]["version"], "1");
    let last = request(
        &server,
        "GET",
        &format!(
            "/api/v1/tasks/a/audit?after={}",
            first["next_after"].as_str().unwrap()
        ),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(last["items"][0]["operation"], "pause");
    assert_eq!(last["next_after"], Value::Null);
    for path in [
        "/api/v1/tasks?limit=0",
        "/api/v1/tasks?limit=257",
        "/api/v1/tasks?limit=x",
        "/api/v1/tasks?unknown=x",
        "/api/v1/tasks?after=%20",
        "/api/v1/tasks/a/audit?after=-1",
        "/api/v1/tasks/a/audit?after=18446744073709551615",
        "/api/v1/tasks/a/audit?after=01",
        "/api/v1/sessions?limit=257",
    ] {
        let (status, body) = request(&server, "GET", path, Value::Null).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {body}");
        assert_eq!(body["error"]["code"], "invalid_request");
    }
}

#[tokio::test]
async fn all_api_reads_and_writes_require_token_exact_host_and_origin() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    for (path, method) in [
        ("/api/v1/workspace", "GET"),
        ("/api/v1/tasks", "GET"),
        ("/api/v1/tasks/x", "GET"),
        ("/api/v1/sessions", "GET"),
        ("/api/v1/tasks/x/audit", "GET"),
        ("/api/v1/tasks", "POST"),
        ("/api/v1/unknown", "GET"),
        ("/api/v99/unknown", "GET"),
    ] {
        let response = server
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("host", server.address.to_string())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path}");
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap()["error"]["code"],
            "authentication_required"
        );
    }
    for (name, value) in [
        ("host", "evil.example"),
        ("host", "localhost:3847"),
        ("origin", "https://evil.example"),
        ("origin", "null"),
        ("sec-fetch-site", "cross-site"),
        ("sec-fetch-site", "same-site"),
        ("access-control-request-method", "GET"),
    ] {
        let mut request = Request::builder()
            .uri("/api/v1/workspace")
            .header("authorization", format!("Bearer {}", server.token));
        if name != "host" {
            request = request.header("host", server.address.to_string());
        }
        let response = server
            .router
            .clone()
            .oneshot(request.header(name, value).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{name}");
        assert!(
            response
                .headers()
                .get("access-control-allow-origin")
                .is_none()
        );
    }
    let valid = Request::builder()
        .uri("/api/v1/workspace")
        .header("host", server.address.to_string())
        .header("origin", format!("http://{}", server.address))
        .header("sec-fetch-site", "same-origin")
        .header("authorization", format!("Bearer {}", server.token))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        server.router.clone().oneshot(valid).await.unwrap().status(),
        StatusCode::OK
    );
    let options = Request::builder()
        .method("OPTIONS")
        .uri("/api/v1/tasks")
        .header("host", server.address.to_string())
        .header("authorization", format!("Bearer {}", server.token))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        server
            .router
            .clone()
            .oneshot(options)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let duplicate = Request::builder()
        .uri("/api/v1/tasks")
        .header("host", server.address.to_string())
        .header("host", server.address.to_string())
        .header("authorization", format!("Bearer {}", server.token))
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        server
            .router
            .clone()
            .oneshot(duplicate)
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let wrong = Request::builder()
        .uri("/api/v1/tasks")
        .header("host", server.address.to_string())
        .header("authorization", "Bearer wrong")
        .body(Body::empty())
        .unwrap();
    assert_eq!(
        server.router.clone().oneshot(wrong).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn text_remains_data_and_hidden_command_surface_is_rejected() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let text = "<script>fetch('https://evil.example')</script> ${shell} '; DROP TABLE tasks; --";
    let created = create_task(&server, "a/b?#<>中文", text).await;
    assert_eq!(
        created["task"]["current_revision"]["requirements"]["goal"],
        text
    );
    let id =
        percent_encoding::utf8_percent_encode("a/b?#<>中文", percent_encoding::NON_ALPHANUMERIC)
            .to_string();
    let loaded = request(&server, "GET", &format!("/api/v1/tasks/{id}"), Value::Null).await;
    assert_eq!(loaded.0, StatusCode::OK);
    assert_eq!(loaded.1["id"], "a/b?#<>中文");
    for action in [
        json!({"type":"dispatch","run":"r"}),
        json!({"type":"record_fact","kind":"started"}),
        json!({"type":"resume","role":"dispatcher"}),
    ] {
        let (status, body) = request(
            &server,
            "POST",
            &format!("/api/v1/tasks/{id}/commands"),
            json!({"command_id":"evil","expected_version":"1","action":action}),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"]["code"], "invalid_request");
    }
    let extra = json!({"command_id":"extra","task_id":"other","requirements":requirements("g"),"coordinator":"attacker"});
    assert_eq!(
        request(&server, "POST", "/api/v1/tasks", extra).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        request(&server, "GET", "/api/v1/tasks?limit=256", Value::Null)
            .await
            .1["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        request(&server, "GET", "/api/v1/sessions", Value::Null)
            .await
            .1["items"],
        json!([])
    );
}

#[tokio::test]
async fn malformed_and_excessive_inputs_get_safe_json_errors() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    for requirements in [
        json!({"goal":"","work_scope":"scope","deliverables":["d"],"acceptance_criteria":["c"]}),
        json!({"goal":"g","work_scope":"scope","deliverables":[],"acceptance_criteria":["c"]}),
        requirements(&"x".repeat(16 * 1024 + 1)),
        json!({"goal":"g","work_scope":"scope","deliverables":vec!["x";101],"acceptance_criteria":["c"]}),
    ] {
        let result = request(
            &server,
            "POST",
            "/api/v1/tasks",
            json!({"command_id":"bad","task_id":"task","requirements":requirements}),
        )
        .await;
        assert_eq!(result.0, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(result.1["error"]["code"], "invalid_requirements");
    }
    for body in [
        json!({"command_id":"bad","task_id":"x".repeat(513),"requirements":requirements("g")}),
        json!({"command_id":"bad id","task_id":"x","requirements":requirements("g")}),
    ] {
        assert_eq!(
            request(&server, "POST", "/api/v1/tasks", body).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    for raw in ["{".into(), "x".repeat(128 * 1024 + 1)] {
        let response = server
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/tasks")
                    .header("host", server.address.to_string())
                    .header("authorization", format!("Bearer {}", server.token))
                    .header("content-type", "application/json")
                    .body(Body::from(raw))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap()["error"]["code"],
            "invalid_request"
        );
    }
    for version in ["", "+1", "01", "-1", "18446744073709551616"] {
        let result = request(
            &server,
            "POST",
            "/api/v1/tasks/task/commands",
            json!({"command_id":"bad","expected_version":version,"action":{"type":"resume"}}),
        )
        .await;
        assert_eq!(result.0, StatusCode::BAD_REQUEST);
    }
    assert_eq!(request(&server, "POST", "/api/v1/tasks/task/commands", json!({"command_id":"bad","expected_version":"1","action":{"type":"pause","reason":" "}})).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(request(&server, "POST", "/api/v1/tasks/task/commands", json!({"command_id":"bad","expected_version":"1","action":{"type":"revise","expected_revision":0,"reason":"r","requirements":requirements("g")}})).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(
        request(&server, "GET", "/api/v1/no-route", Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(&server, "POST", "/api/v1/workspace", Value::Null)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn local_pdf_worker_and_decoder_assets_have_executable_mime_and_bounded_csp() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("web/pdf.worker.mjs"), "export {};").unwrap();
    fs::write(fixture.root.join("web/decoder.wasm"), b"\0asm\x01\0\0\0").unwrap();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    for (path, content_type) in [
        ("/pdf.worker.mjs", "application/javascript"),
        ("/decoder.wasm", "application/wasm"),
    ] {
        let response = server
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("host", server.address.to_string())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(response.headers()["content-type"], content_type, "{path}");
        assert_eq!(response.headers()["x-content-type-options"], "nosniff");
        let csp = response.headers()["content-security-policy"]
            .to_str()
            .unwrap();
        assert!(csp.contains("worker-src 'self';"));
        assert!(csp.contains("font-src 'self' data: blob:;"));
        assert!(csp.contains("script-src 'self';"));
        assert!(!csp.contains("unsafe-eval"));
    }
}

#[tokio::test]
async fn static_files_have_browser_protections_and_no_traversal() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    for path in ["/", "/app.js"] {
        let response = server
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("host", server.address.to_string())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["x-frame-options"], "DENY");
        assert_eq!(response.headers()["x-content-type-options"], "nosniff");
        assert_eq!(response.headers()["referrer-policy"], "no-referrer");
        assert!(
            response.headers()["content-security-policy"]
                .to_str()
                .unwrap()
                .contains("frame-ancestors 'none'")
        );
        assert!(
            response
                .headers()
                .get("access-control-allow-origin")
                .is_none()
        );
    }
    for path in [
        "/../private/lab.sqlite",
        "/%2e%2e/private/lab.sqlite",
        "/..%5cprivate%5clab.sqlite",
        "/C:/Windows/win.ini",
        "/%00",
        "/missing.js",
        "/%FF",
        "/app.js::$DATA",
    ] {
        let response = server
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("host", server.address.to_string())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
    let workspace = request(&server, "GET", "/api/v1/workspace", Value::Null)
        .await
        .1;
    assert_eq!(workspace["project_id"], "test-project");
    assert_eq!(
        workspace["capabilities"],
        json!({"task_editing":true,"agent_execution":false,"coordinator_chat":false})
    );
    assert!(workspace.get("private_state").is_none());
    let private = fixture.root.join("private/backup.sqlite");
    fs::write(&private, "private backup content").unwrap();
    fs::hard_link(&private, fixture.root.join("web/linked.sqlite")).unwrap();
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/linked.sqlite")
                .header("host", server.address.to_string())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        fs::read_to_string(private).unwrap(),
        "private backup content"
    );
}

#[tokio::test]
async fn static_files_preserve_method_redirect_and_size_checks() {
    let fixture = Fixture::new();
    let subdir = fixture.root.join("web/sub");
    fs::create_dir_all(&subdir).unwrap();
    fs::write(
        subdir.join("index.html"),
        "<!doctype html><html><body>sub</body></html>",
    )
    .unwrap();
    let server = LocalServer::bind(fixture.config()).await.unwrap();

    let head = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("HEAD")
                .uri("/app.js")
                .header("host", server.address.to_string())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(head.status(), StatusCode::OK);
    assert_eq!(head.headers()["content-type"], "text/javascript");
    assert!(head.headers().get("content-length").is_some());
    assert!(head.headers().get("last-modified").is_some());
    assert!(
        axum::body::to_bytes(head.into_body(), usize::MAX)
            .await
            .unwrap()
            .is_empty()
    );

    let post_existing = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/app.js")
                .header("host", server.address.to_string())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_existing.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(post_existing.headers()["allow"], "GET,HEAD");

    let post_missing = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/missing.js")
                .header("host", server.address.to_string())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_missing.status(), StatusCode::NOT_FOUND);

    let redirect = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/sub?v=1")
                .header("host", server.address.to_string())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(redirect.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(redirect.headers()["location"], "/sub/?v=1");

    let sub_index = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/sub/")
                .header("host", server.address.to_string())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sub_index.status(), StatusCode::OK);
    assert_eq!(sub_index.headers()["content-type"], "text/html");

    let canonical_web = fs::canonicalize(fixture.root.join("web")).unwrap();
    assert!(matches!(
        crate::server::static_files::open_asset(&canonical_web, "app.js", false, 4),
        crate::server::static_files::Asset::NotFound
    ));
}

#[tokio::test]
async fn lock_ownership_and_private_bootstrap_are_retained_until_drop() {
    let fixture = Fixture::new();
    let mut config = fixture.config();
    let ready_file = config.private_state.join("ready.json");
    config.ready_file = Some(ready_file.clone());
    let server = LocalServer::bind(config.clone()).await.unwrap();
    let ready: Value = serde_json::from_slice(&fs::read(&ready_file).unwrap()).unwrap();
    assert_eq!(ready["url"], server.launch_url());
    assert_eq!(ready["project_id"], "test-project");
    assert!(server.launch_url().starts_with("http://127.0.0.1:"));
    assert_eq!(server.token.len(), 64);
    assert!(server.token.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert!(!fs::read_dir(&config.private_state).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".web-ready-")
    }));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&config.private_state)
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(&ready_file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(!format!("{server:?}").contains(server.token.as_str()));
    assert_eq!(
        LocalServer::bind(fixture.config()).await.unwrap_err(),
        StartupError::Workspace(prismlab_host::WorkspaceError::AlreadyOwned)
    );
    drop(server);
    assert!(!ready_file.exists());
    fs::write(&ready_file, "unrelated private file").unwrap();
    assert_eq!(
        LocalServer::bind(config).await.unwrap_err(),
        StartupError::ReadyFileExists
    );
    let resumed = LocalServer::bind(fixture.config()).await.unwrap();
    assert_ne!(ready["url"], resumed.launch_url());
}

#[test]
fn ready_cleanup_does_not_remove_replaced_hard_links() {
    let fixture = Fixture::new();
    let original = fixture.root.join("private/original.json");
    let ready = fixture.root.join("private/ready.json");
    fs::write(&original, b"same-content").unwrap();
    fs::hard_link(&original, &ready).unwrap();
    drop(ReadyFile {
        path: ready.clone(),
        contents: b"same-content".to_vec(),
    });
    assert!(ready.exists());
    assert_eq!(fs::read(&original).unwrap(), b"same-content");
}

#[cfg(unix)]
#[test]
fn ready_cleanup_and_service_anchor_reject_symbolic_links() {
    use std::os::unix::fs::symlink;
    let fixture = Fixture::new();
    let target = fixture.root.join("workspace/external.json");
    fs::write(&target, b"same-content").unwrap();
    let ready = fixture.root.join("private/ready.json");
    symlink(&target, &ready).unwrap();
    drop(ReadyFile {
        path: ready.clone(),
        contents: b"same-content".to_vec(),
    });
    assert!(
        fs::symlink_metadata(&ready)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(open_plain_file(&ready).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"same-content");
    let lease = WorkspaceLease::acquire(
        &fixture.config().workspace,
        &fixture.config().private_state,
        ProjectId::new("test-project").unwrap(),
    )
    .unwrap();
    symlink(&target, lease.private_directory().join("web-service.json")).unwrap();
    assert_eq!(
        publish_service_anchor(
            &lease,
            "service-test",
            &ready,
            &fixture.root.join("program"),
            &fixture.root.join("web")
        ),
        Err(StartupError::ReadyFileWrite)
    );
}

#[tokio::test]
async fn duplicate_project_id_startup_preserves_the_workspace_conflict_cause() {
    let fixture = Fixture::new();
    let agents = || crate::agents::AgentDirectory::load(None, |_| None);
    let original = LocalServer::bind_with_agents(fixture.config(), agents())
        .await
        .unwrap();
    drop(original);
    let mut copy = fixture.config();
    copy.workspace = fixture.root.join("copy-workspace");
    copy.private_state = fixture.root.join("copy-private");
    fs::create_dir(&copy.workspace).unwrap();
    fs::create_dir(&copy.private_state).unwrap();
    let error = LocalServer::bind_with_agents(copy, agents())
        .await
        .unwrap_err();
    let registry =
        prismlab_collaboration::ProjectRegistry::open(&fixture.root.join("project-registry"))
            .unwrap();
    assert_eq!(
        registry.project("test-project").unwrap().workspace,
        fs::canonicalize(fixture.root.join("workspace")).unwrap()
    );
    let original = LocalServer::bind_with_agents(fixture.config(), agents())
        .await
        .unwrap();
    let (status, page) = request(&original, "GET", "/api/v1/projects", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(page["items"][0]["project_id"], "test-project");
    assert!(
        error
            .to_string()
            .contains("此 Project 已登记在另一个工作区"),
        "{error}"
    );
    assert!(!error.to_string().contains("database operation failed"));
}

#[tokio::test]
async fn duplicate_project_id_with_the_same_private_directory_explains_the_registry_conflict() {
    let fixture = Fixture::new();
    let agents = || crate::agents::AgentDirectory::load(None, |_| None);
    let original = LocalServer::bind_with_agents(fixture.config(), agents())
        .await
        .unwrap();
    drop(original);
    let binding = fixture.root.join("private/.prismlab-private.json");
    let before = fs::read(&binding).unwrap();
    let mut copy = fixture.config();
    copy.workspace = fixture.root.join("copy-workspace");
    fs::create_dir(&copy.workspace).unwrap();
    let error = LocalServer::bind_with_agents(copy.clone(), agents())
        .await
        .unwrap_err();
    assert_eq!(fs::read(&binding).unwrap(), before);
    assert!(!copy.workspace.join(".prismlab-owner.json").exists());
    assert!(
        !prismlab_host::workspace_lock_dir(&copy.workspace)
            .unwrap()
            .join("owner.json")
            .exists()
    );
    assert!(
        error
            .to_string()
            .contains("此 Project 已登记在另一个工作区"),
        "{error}"
    );
    assert!(
        error.to_string().contains("project_workspace_conflict"),
        "{error}"
    );
    let reopened = LocalServer::bind_with_agents(fixture.config(), agents())
        .await
        .unwrap();
    drop(reopened);
}

#[tokio::test]
async fn other_workspace_binding_failures_keep_their_actual_cause_without_creating_registry_state()
{
    let fixture = Fixture::new();
    let config = fixture.config();
    let lease = WorkspaceLease::acquire(
        &config.workspace,
        &config.private_state,
        config.project.clone(),
    )
    .unwrap();
    drop(lease);
    let mut copy = config.clone();
    copy.workspace = fixture.root.join("copy-workspace");
    fs::create_dir(&copy.workspace).unwrap();
    let error =
        LocalServer::bind_with_agents(copy, crate::agents::AgentDirectory::load(None, |_| None))
            .await
            .unwrap_err();
    assert_eq!(
        error,
        StartupError::Workspace(prismlab_host::WorkspaceError::BindingMismatch)
    );
    assert!(!fixture.root.join("project-registry").exists());
    let server = LocalServer::bind_with_agents(
        config.clone(),
        crate::agents::AgentDirectory::load(None, |_| None),
    )
    .await
    .unwrap();
    drop(server);
    let mut different_id = config;
    different_id.project = ProjectId::new("not-the-registered-id").unwrap();
    let error = LocalServer::bind_with_agents(
        different_id,
        crate::agents::AgentDirectory::load(None, |_| None),
    )
    .await
    .unwrap_err();
    assert_eq!(
        error,
        StartupError::Workspace(prismlab_host::WorkspaceError::BindingMismatch)
    );
}

#[tokio::test]
async fn invalid_paths_and_port_conflicts_fail_without_exposing_state() {
    let fixture = Fixture::new();
    let mut config = fixture.config();
    config.web_dir = PathBuf::from("relative");
    assert_eq!(
        LocalServer::bind(config).await.unwrap_err(),
        StartupError::InvalidWebDirectory
    );
    let mut config = fixture.config();
    config.web_dir = fixture.root.clone();
    assert_eq!(
        LocalServer::bind(config).await.unwrap_err(),
        StartupError::WebDirectoryOverlapsPrivateState
    );
    let mut config = fixture.config();
    config.ready_file = Some(config.workspace.join("leak.json"));
    assert_eq!(
        LocalServer::bind(config).await.unwrap_err(),
        StartupError::InvalidReadyFile
    );
    let mut config = fixture.config();
    config.ready_file = Some(PathBuf::from("ready.json"));
    assert_eq!(
        LocalServer::bind(config).await.unwrap_err(),
        StartupError::InvalidReadyFile
    );
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let mut config = fixture.config();
    config.port = listener.local_addr().unwrap().port();
    assert_eq!(
        LocalServer::bind(config).await.unwrap_err(),
        StartupError::Listen
    );
    assert!(!fixture.root.join("workspace/leak.json").exists());
}

#[tokio::test]
async fn actual_loopback_listener_drains_and_releases_workspace() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let address = server.address();
    let token = server.token.clone();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let running = tokio::spawn(server.run_until(async {
        let _ = stopped.await;
    }));
    let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
    socket.write_all(format!("GET /api/v1/workspace HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
    let mut bytes = vec![];
    tokio::time::timeout(Duration::from_secs(5), socket.read_to_end(&mut bytes))
        .await
        .unwrap()
        .unwrap();
    let response = String::from_utf8(bytes).unwrap();
    assert!(response.starts_with("HTTP/1.1 200"));
    assert!(response.contains("\"project_id\":\"test-project\""));
    stop.send(()).unwrap();
    // Shutdown drains process-global startup_closure_inventory via close_until
    // (30s budget); allow margin when parallel tests run subprocess probes.
    tokio::time::timeout(Duration::from_secs(35), running)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    assert!(server.address().ip().is_loopback());
}

#[test]
fn cli_options_are_explicit_and_diagnostics_are_safe() {
    let valid = [
        "--workspace",
        "D:/workspace",
        "--private-state",
        "D:/private",
        "--project",
        "project",
        "--web-dir",
        "D:/web",
    ];
    let parsed = crate::parse_arguments(valid.map(OsString::from)).unwrap();
    let api_only = crate::parse_arguments(valid[..6].iter().copied().map(OsString::from)).unwrap();
    assert!(api_only.web_dir.as_os_str().is_empty());
    assert_eq!(parsed.port, 3847);
    assert!(parsed.ready_file.is_none());
    assert!(!parsed.parent_stdin);
    assert!(parsed.agent_config_root.is_none());
    assert!(!format!("{parsed:?}").contains("D:/private"));
    let args = valid
        .into_iter()
        .chain(["--port", "0", "--ready-file", "D:/private/ready.json"])
        .map(OsString::from);
    let parsed = crate::parse_arguments(args).unwrap();
    assert_eq!(parsed.port, 0);
    assert!(parsed.ready_file.is_some());
    let agent_root = std::env::temp_dir().join("prismlab-argument-agent-config");
    let parsed = crate::parse_arguments(valid.into_iter().map(OsString::from).chain([
        OsString::from("--agent-config-root"),
        agent_root.clone().into_os_string(),
    ]))
    .unwrap();
    assert_eq!(parsed.agent_config_root, Some(agent_root));
    assert!(
        crate::parse_arguments(
            valid
                .into_iter()
                .chain(["--parent-stdin"])
                .map(OsString::from)
        )
        .unwrap()
        .parent_stdin
    );
    for extra in [
        vec!["--port", "65536"],
        vec!["--workspace", "other"],
        vec!["--unknown", "x"],
        vec!["--port"],
        vec!["--agent-config-root"],
        vec!["--agent-config-root", "relative"],
        vec![
            "--agent-config-root",
            "D:/one",
            "--agent-config-root",
            "D:/two",
        ],
    ] {
        assert_eq!(
            crate::parse_arguments(valid.into_iter().chain(extra).map(OsString::from)).unwrap_err(),
            StartupError::InvalidArguments
        );
    }
    assert_eq!(
        crate::parse_arguments([]).unwrap_err(),
        StartupError::InvalidArguments
    );
    for error in [
        StartupError::InvalidArguments,
        StartupError::InvalidWebDirectory,
        StartupError::WebDirectoryOverlapsPrivateState,
        StartupError::InvalidReadyFile,
        StartupError::ReadyFileExists,
        StartupError::ReadyFileWrite,
        StartupError::RandomUnavailable,
        StartupError::Listen,
        StartupError::Serve,
        StartupError::ShutdownSignal,
        StartupError::NativeShutdown,
        StartupError::Workspace(prismlab_host::WorkspaceError::AlreadyOwned),
        StartupError::Storage(ApplicationError::Storage),
    ] {
        assert!(!error.to_string().is_empty());
    }
}

#[tokio::test]
async fn api_only_sidecar_keeps_authenticated_apis_and_returns_404_for_assets() {
    let fixture = Fixture::new();
    let mut config = fixture.config();
    config.web_dir = PathBuf::new();
    let server = LocalServer::bind(config).await.unwrap();
    for path in ["/", "/index.html", "/app.js"] {
        let response = server
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(path)
                    .header("host", server.address.to_string())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
    let (status, build) = request(&server, "GET", "/api/v1/service/build", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(build["schema_version"], 1);
    assert_eq!(
        build["capabilities"],
        json!({"desktop_cors":true,"unified_events":true,"has_web_dir":false})
    );
    let ready: Value =
        serde_json::from_slice(&fs::read(&server.ready_file.as_ref().unwrap().path).unwrap())
            .unwrap();
    assert_eq!(ready["service_id"], build["service_id"]);
}

#[test]
fn api_errors_map_stable_categories_without_internal_payloads() {
    use crate::error::ApiError;
    for (error, code) in [
        (ApplicationError::InvalidInput, "invalid_request"),
        (ApplicationError::Forbidden, "forbidden"),
        (ApplicationError::PolicyDenied, "forbidden"),
        (ApplicationError::ProjectMismatch, "forbidden"),
        (ApplicationError::NotFound, "not_found"),
        (ApplicationError::Busy, "busy"),
        (ApplicationError::Storage, "storage_error"),
        (ApplicationError::CorruptStore, "storage_error"),
        (
            ApplicationError::Domain(TaskError::MissingDeliverables),
            "invalid_requirements",
        ),
        (ApplicationError::BindingMismatch, "invalid_transition"),
        (ApplicationError::VersionConflict, "version_conflict"),
        (
            ApplicationError::IdempotencyConflict,
            "idempotency_conflict",
        ),
    ] {
        let mapped = ApiError::from(error);
        assert_eq!(mapped.code, code);
        assert!(!mapped.message.contains("SELECT"));
    }
}

#[tokio::test]
async fn project_and_bridge_conflicts_are_actionable_http_409_errors() {
    use crate::error::ApiError;
    use prismlab_collaboration::CollaborationError as E;
    for (error, code, message) in [
        (
            E::ProjectWorkspaceConflict,
            "project_workspace_conflict",
            "此 Project 已登记在另一个工作区。请返回原工作区，或将此副本作为新 Project 创建。",
        ),
        (
            E::BridgeNameConflict,
            "bridge_name_conflict",
            "Agent 的 MCP 配置里已有名为 prismlab 的服务（即使已停用），会与 Lab 工具桥冲突；请在 Agent 配置中改名或移除后重试。",
        ),
        (
            E::OpenCodeConfigurationInvalid,
            "opencode_config_invalid",
            "OpenCode 的 OPENCODE_CONFIG_CONTENT 无效；请将其修正为 JSONC 对象，并确保 agent、agent.build、agent.plan 为对象后重试。Agent 未启动。",
        ),
    ] {
        assert_eq!(error.to_string(), message);
        let mapped = ApiError::from(error);
        assert_eq!(mapped.status, StatusCode::CONFLICT);
        assert_eq!(mapped.code, code);
        assert_eq!(mapped.message, message);
        let response = mapped.into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body, json!({"error":{"code":code,"message":message}}));
        let startup = StartupError::project_registration(mapped);
        assert_eq!(startup.to_string(), format!("[{code}]: {message}"));
        assert!(!startup.to_string().contains("database operation failed"));
    }
}

#[tokio::test]
async fn startup_projects_entry_keeps_the_registry_conflict_http_shape() {
    let fixture = Fixture::new();
    let server = LocalServer::bind_with_agents(
        fixture.config(),
        crate::agents::AgentDirectory::load(None, |_| None),
    )
    .await
    .unwrap();
    let state = server.state.clone();
    let token = server.token.clone();
    let original = state.owned.lock().unwrap().registration.clone();
    // Release the initial Projects manager's catalog-owner lock before testing
    // a conflicting Projects::new startup against the same registry.
    server.projects.drain_background_tasks().await;
    drop(server);
    let copy = fixture.root.join("copy-workspace");
    fs::create_dir(&copy).unwrap();
    state.owned.lock().unwrap().registration.workspace = fs::canonicalize(copy).unwrap();
    let result = crate::projects::Projects::new(
        state.clone(),
        token,
        "http://127.0.0.1:1/api/bridge/v1".into(),
        Arc::new(crate::agents::AgentDirectory::load(None, |_| None)),
    );
    state.owned.lock().unwrap().registration = original.clone();
    let error = match result {
        Ok(_) => panic!("conflicting registration unexpectedly accepted"),
        Err(error) => error,
    };
    let response = error.into_response();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["error"]["code"], "project_workspace_conflict");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("请返回原工作区")
    );
    let registry =
        prismlab_collaboration::ProjectRegistry::open(&fixture.root.join("project-registry"))
            .unwrap();
    assert_eq!(registry.project("test-project").unwrap(), original);
}

#[tokio::test]
async fn local_policy_grants_user_decisions_but_not_native_facts_or_sessions() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    create_task(&server, "task", "goal").await;
    let mut owner = server.state.owned.lock().unwrap();
    let request = CommandRequest {
        id: "hidden-dispatch".into(),
        task_id: TaskId::new("task").unwrap(),
        expected_version: Some(1),
        command: Command::Dispatch {
            run: "r".into(),
            authorization: "a".into(),
            retry: None,
        },
    };
    assert_eq!(
        owner.application.execute("wrong", request.clone()),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(
        owner.application.execute(&server.token, request),
        Err(ApplicationError::Domain(TaskError::UnknownAuthorization))
    );
    assert_eq!(
        owner.application.execute(
            &server.token,
            CommandRequest {
                id: "forged-native-fact".into(),
                task_id: TaskId::new("task").unwrap(),
                expected_version: None,
                command: Command::RecordFact(Fact {
                    run_id: "r".into(),
                    revision: 1,
                    instance_id: "worker".into(),
                    kind: FactKind::Started
                }),
            }
        ),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(
        owner
            .application
            .execute_session(
                &server.token,
                SessionCommandRequest {
                    id: "begin".into(),
                    session_id: "s".into(),
                    expected_version: Some(0),
                    command: SessionCommand::BeginCreation
                }
            )
            .unwrap_err(),
        ApplicationError::Forbidden
    );
}

struct SeedPolicy;

impl Policy for SeedPolicy {
    fn authenticate(&self, credential: &str) -> Result<Principal, PolicyDenied> {
        let role = match credential {
            "user" => Role::User,
            "dispatcher" => Role::Dispatcher,
            task => Role::Runtime {
                task: task.into(),
                run: format!("run-{task}"),
                instance: "worker".into(),
            },
        };
        Ok(Principal {
            project: "test-project".into(),
            subject: "test-driver".into(),
            role,
        })
    }
    fn authorize(&self, _: &Principal, _: PolicyOperation<'_>) -> Result<(), PolicyDenied> {
        Ok(())
    }
}

fn seed_command(app: &mut Application<SeedPolicy>, id: &str, command: Command) {
    let task_id = TaskId::new(id).unwrap();
    let version = app.task(&task_id).map(|view| view.version).unwrap_or(0);
    app.execute(
        "user",
        CommandRequest {
            id: format!("{id}-{version}"),
            task_id,
            expected_version: Some(version),
            command,
        },
    )
    .unwrap();
}

fn seed_fact(app: &mut Application<SeedPolicy>, id: &str, kind: FactKind) {
    let task_id = TaskId::new(id).unwrap();
    let version = app.task(&task_id).unwrap().version;
    app.execute(
        id,
        CommandRequest {
            id: format!("{id}-{version}"),
            task_id,
            expected_version: None,
            command: Command::RecordFact(Fact {
                run_id: format!("run-{id}"),
                revision: 1,
                instance_id: "worker".into(),
                kind,
            }),
        },
    )
    .unwrap();
}

fn seed_run(app: &mut Application<SeedPolicy>, id: &str) {
    seed_command(
        app,
        id,
        Command::Create {
            coordinator: Some("coordinator".into()),
            requirements: Requirements {
                goal: id.into(),
                work_scope: "scope".into(),
                deliverables: vec!["d".into()],
                acceptance_criteria: vec!["c".into()],
                fine_rules: None,
            },
        },
    );
    seed_command(
        app,
        id,
        Command::Authorize {
            authorization: format!("grant-{id}"),
            revision: 1,
            instance: "worker".into(),
            target: Target::NewRun,
        },
    );
    seed_command(
        app,
        id,
        Command::Dispatch {
            run: format!("run-{id}"),
            authorization: format!("grant-{id}"),
            retry: None,
        },
    );
}

fn seed_completed(app: &mut Application<SeedPolicy>, id: &str) {
    seed_run(app, id);
    seed_fact(app, id, FactKind::Delivery);
    seed_fact(app, id, FactKind::Started);
    seed_fact(
        app,
        id,
        FactKind::Adoption {
            authorization: format!("grant-{id}"),
        },
    );
    seed_fact(
        app,
        id,
        FactKind::Submitted(prismlab_application::Submission {
            id: format!("submission-{id}"),
            summary: "result".into(),
            artifacts: vec!["results/data.csv".into()],
            checks: vec!["checked".into()],
            remaining_work: vec!["follow-up".into()],
            outcome: Default::default(),
        }),
    );
    seed_fact(app, id, FactKind::Exited(Exit::Succeeded));
    seed_command(
        app,
        id,
        Command::Review(Review {
            id: format!("review-{id}"),
            submission_id: format!("submission-{id}"),
            revision: 1,
            outcome: ReviewResult::Accepted,
            rationale: "verified".into(),
            assessments: vec![Assessment {
                criterion_index: 0,
                verdict: Verdict::Satisfied,
                evidence: vec![(Source::UserConfirmation, "checked artifact".into())],
            }],
        }),
    );
}

#[tokio::test]
async fn existing_execution_history_is_faithful_and_completed_tasks_can_reopen() {
    let fixture = Fixture::new();
    let mut seed = Application::new(fixture.database(), SeedPolicy);
    for id in ["review-task", "rework-task"] {
        seed_completed(&mut seed, id);
    }
    seed_run(&mut seed, "pending");
    seed_run(&mut seed, "running");
    seed_fact(&mut seed, "running", FactKind::Started);
    for (id, exit) in [("failed", Exit::Failed), ("interrupted", Exit::Interrupted)] {
        seed_run(&mut seed, id);
        seed_fact(&mut seed, id, FactKind::Exited(exit));
    }
    drop(seed);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    for destination in ["review", "rework"] {
        let id = format!("{destination}-task");
        let task = request(&server, "GET", &format!("/api/v1/tasks/{id}"), Value::Null)
            .await
            .1;
        assert_eq!(task["status"], "completed");
        assert_eq!(task["coordinator_id"], "coordinator");
        assert_eq!(task["available_actions"], json!(["reopen"]));
        assert_eq!(task["runs"][0]["delivered"], true);
        assert_eq!(task["runs"][0]["started"], true);
        assert_eq!(task["runs"][0]["exit"], "succeeded");
        assert_eq!(task["runs"][0]["adopted_revisions"], json!([1]));
        assert_eq!(task["submissions"][0]["checks"], json!(["checked"]));
        assert_eq!(
            task["submissions"][0]["artifacts"],
            json!(["results/data.csv"])
        );
        assert_eq!(
            task["submissions"][0]["remaining_work"],
            json!(["follow-up"])
        );
        let (status, result) = request(&server, "POST", &format!("/api/v1/tasks/{id}/commands"), json!({"command_id":format!("reopen-{id}"),"expected_version":task["version"],"action":{"type":"reopen","destination":destination,"reason":"新证据"}})).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            result["task"]["status"],
            if destination == "review" {
                "awaiting_review"
            } else {
                "awaiting_authorization"
            }
        );
        assert_eq!(
            result["task"]["runs"][0]["review_closed"],
            destination == "rework"
        );
    }
    for (id, status, exit) in [
        ("pending", "pending_execution", Value::Null),
        ("running", "running", Value::Null),
        ("failed", "needs_attention", json!("failed")),
        ("interrupted", "needs_attention", json!("interrupted")),
    ] {
        let task = request(&server, "GET", &format!("/api/v1/tasks/{id}"), Value::Null)
            .await
            .1;
        assert_eq!(task["status"], status);
        assert_eq!(task["runs"][0]["exit"], exit);
    }
}

fn seed_session_command(
    app: &mut Application<SeedPolicy>,
    id: &str,
    command: SessionCommand,
    decision: bool,
) {
    let version = app.session(id).map(|record| record.version).unwrap_or(0);
    app.execute_session(
        "dispatcher",
        SessionCommandRequest {
            id: format!("{id}-{version}"),
            session_id: id.into(),
            expected_version: decision.then_some(version),
            command,
        },
    )
    .unwrap();
}

#[tokio::test]
async fn session_pages_project_confirmed_facts_without_private_identity() {
    let fixture = Fixture::new();
    let mut seed = Application::new(fixture.database(), SeedPolicy);
    for stage in 0..6 {
        let id = format!("session-{stage}");
        seed_session_command(
            &mut seed,
            &id,
            SessionCommand::Prepare(SessionIntent {
                project: "test-project".into(),
                instance: "worker".into(),
                runtime: "codex".into(),
                runtime_version: "test-1".into(),
                private_state_dir: fixture.root.join(format!("private/{id}")),
                creation_attempt: "create".into(),
                run_binding: None,
            }),
            true,
        );
        if stage == 0 {
            continue;
        }
        seed_session_command(&mut seed, &id, SessionCommand::BeginCreation, true);
        if stage == 1 {
            continue;
        }
        let identity = SessionIdentity {
            project: "test-project".into(),
            session: id.clone(),
            instance: "worker".into(),
            runtime: "codex".into(),
            private_state_dir: fixture.root.join(format!("private/{id}")),
            native_session_id: format!("native-secret-{id}"),
        };
        seed_session_command(
            &mut seed,
            &id,
            SessionCommand::ConfirmCreated(SessionReceipt {
                identity: identity.clone(),
                attempt: "create".into(),
                runtime_version: "test-1".into(),
            }),
            false,
        );
        if stage == 2 {
            continue;
        }
        if stage == 3 {
            seed_session_command(
                &mut seed,
                &id,
                SessionCommand::MarkInterrupted {
                    attempt: "create".into(),
                    reason: "test restart observation".into(),
                },
                false,
            );
            continue;
        }
        seed_session_command(
            &mut seed,
            &id,
            SessionCommand::CloseAttempt {
                attempt: "create".into(),
                evidence: "test process closed".into(),
            },
            false,
        );
        if stage == 4 {
            continue;
        }
        seed_session_command(
            &mut seed,
            &id,
            SessionCommand::VerifyResume {
                verification_id: "verified".into(),
                identity,
                evidence: "exact private identity checked".into(),
            },
            false,
        );
        seed_session_command(
            &mut seed,
            &id,
            SessionCommand::BeginResume {
                attempt: "resume".into(),
                verification_id: "verified".into(),
                runtime_version: "test-2".into(),
                run_binding: None,
            },
            true,
        );
    }
    drop(seed);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    // The resumed attempt of session-5 was observed (CONFIG DESIGN §6.2); a
    // record of another session's same attempt name is not borrowed.
    // Record observations after binding so collaboration.sqlite is not
    // reopened on startup (which triggers silent reopen convergence and closes
    // live starting/active/reconcile attempts).
    {
        let mut owner = server.state.owned.lock().unwrap();
        for (session, attempt) in [("session-5", "resume"), ("elsewhere", "create")] {
            owner
                .conversation
                .record_attempt(&prismlab_collaboration::AttemptObservation {
                    observed_effort: None,
                    attempt_id: attempt.into(),
                    session_id: session.into(),
                    instance_id: "worker".into(),
                    runtime: prismlab_collaboration::AgentRuntime::Codex,
                    runtime_version: "test-2".into(),
                    task_id: None,
                    run_id: None,
                    resumed: true,
                    launch: prismlab_collaboration::LaunchObservation {
                        requested_effort: None,
                        source_kind: "direct_local".into(),
                        attribution: prismlab_collaboration::ChannelAttribution::LabChannel,
                        channel_id: Some("research".into()),
                        channel_version: Some(3),
                        channel_label: Some("Research".into()),
                        provider_label: Some("Vendor".into()),
                        protocol: Some("openai-responses".into()),
                        base_host: Some("vendor.example".into()),
                        channel_model: Some("channel-model".into()),
                        requested_model: Some("channel-model".into()),
                        requested_provider: Some("prismlab".into()),
                        registered_resume_provider: None,
                        extra_headers_configured: None,
                    },
                    observed_at_ms: Some(1),
                    confirmed: false,
                    observed_model: None,
                    observed_provider: None,
                    confirmed_at_ms: None,
                    tool_evidence: None,
                    header_capture: None,
                })
                .unwrap();
        }
        owner
            .conversation
            .confirm_attempt("resume", Some("native-model"), Some("prismlab"), Some(2))
            .unwrap();
    }
    let first = request(&server, "GET", "/api/v1/sessions?limit=2", Value::Null)
        .await
        .1;
    assert_eq!(first["next_after"], "session-1");
    assert_eq!(first["items"][0]["current_attempt"]["state"], "planned");
    assert_eq!(first["items"][1]["current_attempt"]["state"], "starting");
    assert_eq!(first["items"][0]["native_confirmed"], false);
    let last = request(
        &server,
        "GET",
        "/api/v1/sessions?after=session-1",
        Value::Null,
    )
    .await
    .1;
    assert_eq!(last["next_after"], Value::Null);
    for (index, state) in ["active", "reconcile", "closed", "starting"]
        .into_iter()
        .enumerate()
    {
        assert_eq!(last["items"][index]["current_attempt"]["state"], state);
        assert_eq!(last["items"][index]["native_confirmed"], true);
    }
    assert_eq!(last["items"][3]["attempt_count"], 2);
    assert_eq!(last["items"][3]["runtime_version"], "test-2");
    assert_eq!(last["items"][3]["current_attempt"]["kind"], "resume");
    for index in 0..3 {
        assert_eq!(
            last["items"][index]["current_attempt"]["observation"],
            Value::Null,
            "attempts without their own record read as unobserved"
        );
    }
    let observation = &last["items"][3]["current_attempt"]["observation"];
    assert_eq!(observation["attribution"], "lab_channel");
    assert_eq!(observation["channel_version"], "3");
    assert_eq!(observation["base_host"], "vendor.example");
    assert_eq!(observation["requested_provider"], "prismlab");
    assert_eq!(observation["observed_model"], "native-model");
    assert_eq!(observation["confirmed"], true);
    assert_eq!(observation["confirmed_at_ms"], 2);
    let encoded = last.to_string();
    assert!(!encoded.contains("native-secret"));
    assert!(!encoded.contains("private_state_dir"));
    assert!(!encoded.contains("https://"));
}

#[tokio::test]
async fn project_task_routes_share_the_legacy_owner_and_isolate_other_projects() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    create_task(&server, "legacy", "old path").await;
    let (_, legacy) = request(&server, "GET", "/api/v1/tasks/legacy", Value::Null).await;
    let (status, forwarded) = request(
        &server,
        "GET",
        "/api/v1/projects/test-project/task-records/legacy",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(legacy, forwarded);
    let (status,changed)=request(&server,"POST","/api/v1/projects/test-project/task-records/legacy/commands",json!({"command_id":"project-pause","expected_version":"1","action":{"type":"pause","reason":"inspect"}})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        request(&server, "GET", "/api/v1/tasks/legacy", Value::Null)
            .await
            .1,
        changed["task"]
    );
    let other = fixture.root.join("second-workspace");
    fs::create_dir(&other).unwrap();
    let registration = json!({"command_id":"register-second","workspace":other,"name":"Second"});
    let (status, project) =
        request(&server, "POST", "/api/v1/projects", registration.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        request(&server, "POST", "/api/v1/projects", registration)
            .await
            .1,
        project
    );
    let id = project["project_id"].as_str().unwrap();
    let prefix = format!("/api/v1/projects/{id}");
    assert_eq!(
        request(&server, "GET", &prefix, Value::Null).await.0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        request(
            &server,
            "POST",
            &format!("{prefix}/open"),
            json!({"command_id":"open-second"})
        )
        .await
        .0,
        StatusCode::OK
    );
    let (status,_) = request(&server,"POST",&format!("{prefix}/task-records"),json!({"command_id":"create-second","task_id":"second","requirements":requirements("other project")})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        request(&server, "GET", "/api/v1/tasks/second", Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(
            &server,
            "GET",
            &format!("{prefix}/task-records/legacy"),
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let list = request(&server, "GET", "/api/v1/projects", Value::Null)
        .await
        .1;
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    assert!(
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["open"] == true)
    );
    assert!(
        WorkspaceLease::acquire(
            &fixture.config().workspace,
            &fixture.config().private_state,
            ProjectId::new("test-project").unwrap()
        )
        .is_err()
    );
    assert_eq!(
        request(
            &server,
            "GET",
            "/api/v1/projects/test-project/sessions",
            Value::Null
        )
        .await
        .1,
        request(&server, "GET", "/api/v1/sessions", Value::Null)
            .await
            .1
    );
}

#[tokio::test]
async fn project_configuration_chat_and_profiles_are_durable_without_implicit_launch() {
    let fixture = Fixture::new();
    let bin = fixture.root.join("bin");
    let home = fixture.root.join("home");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&home).unwrap();
    let codex = bin.join(format!("codex{}", std::env::consts::EXE_SUFFIX));
    let mut bytes = vec![0u8; 64 + 24 + 2];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
    bytes[64..68].copy_from_slice(b"PE\0\0");
    bytes[64 + 6..64 + 8].copy_from_slice(&1u16.to_le_bytes());
    bytes[64 + 20..64 + 22].copy_from_slice(&2u16.to_le_bytes());
    bytes[64 + 24..64 + 26].copy_from_slice(&0x20bu16.to_le_bytes());
    fs::write(&codex, bytes).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&codex, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let agents = crate::agents::AgentDirectory::with(
        prismlab_host::agent_config::builtin_catalog().unwrap(),
        DiscoveryEnvironment {
            path: vec![bin],
            home: Some(home),
            ..DiscoveryEnvironment::default()
        },
    );
    let server = LocalServer::bind_with_agents(fixture.config(), agents)
        .await
        .unwrap();
    let prefix = "/api/v1/projects/test-project";
    for id in ["main", "worker"] {
        let body = json!({"command_id":format!("put-{id}"),"expected_version":"0","label":id,"runtime":"codex","model":null});
        let (status, instance) = request(
            &server,
            "PUT",
            &format!("{prefix}/instances/{id}"),
            body.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(instance["version"], "1");
        assert_eq!(
            request(&server, "PUT", &format!("{prefix}/instances/{id}"), body)
                .await
                .1,
            instance
        );
    }
    let profile = format!("{prefix}/instances/main/profile");
    let (status, initial_profile) = request(&server, "GET", &profile, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(initial_profile["configured"], true);
    let selection = json!({"runtime":"codex","source":{"kind":"environment_only"}});
    let (status, preview) = request(
        &server,
        "POST",
        &format!("{profile}/preview"),
        json!({"selection":selection}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(preview["files"], json!([]));
    assert_eq!(request(&server,"PUT",&profile,json!({"command_id":"save-profile","expected_version":"1","selection":selection,"consent":{"copy_configuration":false,"copy_file_credentials":false}})).await.0,StatusCode::OK);
    assert_eq!(
        request(&server, "GET", &profile, Value::Null).await.1["configured"],
        true
    );
    assert_eq!(request(&server,"PUT",&profile,json!({"command_id":"unsafe-profile","expected_version":"2","selection":{"runtime":"codex","source":{"kind":"copy_local","source_root":fixture.root.join("synthetic-native"),"global_config_file":null,"include_tools":false,"copy_file_credentials":true}},"consent":{"copy_configuration":true,"copy_file_credentials":false}})).await.0,StatusCode::FORBIDDEN);
    // Deliberately disable native/model launch before selecting the coordinator
    // so warmup respects the explicit disabled authorization and never spawns a
    // real host process during this durability test.
    post_versioned(
        &server,
        prefix,
        "authorize",
        json!({"command_id":"disable-initial-launch","allow_native_config":false,"allow_model_calls":false,"max_turns":0}),
    )
    .await;
    let (selected, _) = post_versioned(
        &server,
        prefix,
        "coordinator",
        json!({"command_id":"select-main","instance_id":"main","executor_ids":["worker"],"mode":"automatic"}),
    )
    .await;
    // Wait for the coordinator warmup spawned by select-main to observe the
    // disabled authorization before enabling model calls below.
    tokio::time::timeout(Duration::from_secs(5), async {
        while server.state.warming_coordinator.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        request(
            &server,
            "POST",
            &format!("{prefix}/messages"),
            json!({"command_id":"not-authorized","expected_version":selected["version"],"text":"do not launch"})
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    post_versioned(
        &server,
        prefix,
        "authorize",
        json!({"command_id":"authorize","allow_native_config":true,"allow_model_calls":true,"max_turns":2}),
    )
    .await;
    let mut send = json!({"command_id":"send","text":"real saved message"});
    let (mut state, send_version) = post_versioned(&server, prefix, "messages", send.clone()).await;
    send["expected_version"] = send_version;
    assert_eq!(
        request(&server, "POST", &format!("{prefix}/messages"), send)
            .await
            .1,
        state
    );
    assert_eq!(
        request(
            &server,
            "POST",
            &format!("{prefix}/control"),
            json!({"command_id":"stale","expected_version":"0","action":"pause"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    for action in ["pause", "resume", "stop"] {
        (state, _) = post_versioned(
            &server,
            prefix,
            "control",
            json!({"command_id":format!("control-{action}"),"action":action}),
        )
        .await;
    }
    let messages = request(
        &server,
        "GET",
        &format!("{prefix}/messages?limit=1"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(messages["items"].as_array().unwrap().len(), 1);
    assert_eq!(messages["items"][0]["kind"], "text");
    assert_eq!(messages["items"][0]["delivery"], "queued");
    assert_eq!(messages["items"][0]["text"], "real saved message");
    assert_eq!(
        request(&server, "GET", &format!("{prefix}/tasks"), Value::Null)
            .await
            .1["items"],
        json!([])
    );
    assert_eq!(
        request(&server, "GET", &format!("{prefix}/instances"), Value::Null)
            .await
            .1["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    server.projects.drain_background_tasks().await;
    assert_eq!(state["authorization"]["used_turns"], 0);
    assert!(!fixture.root.join("private/native").exists());
    assert_eq!(request(&server,"POST",&format!("{prefix}/recovery"),json!({"command_id":"recover-unknown","expected_version":state["version"],"session_id":"unknown","confirm_process_stopped":true,"acknowledge_uncertain_effects":true})).await.0,StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn project_extractor_errors_are_json_and_browser_authority_is_not_bridge_authority() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    for (method, path, body) in [
        ("POST", "/api/v1/projects", "{"),
        (
            "GET",
            "/api/v1/projects/test-project/messages?limit=oops",
            "null",
        ),
        ("PUT", "/api/v1/projects/test-project/control", "{}"),
        (
            "POST",
            "/api/v1/projects/test-project/control",
            "{\"unexpected\":true}",
        ),
    ] {
        let response = server
            .router
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(path)
                    .header("host", server.address.to_string())
                    .header("authorization", format!("Bearer {}", server.token))
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(response.status().is_client_error());
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let error: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(error["error"]["code"], "invalid_request");
    }
    let (status, body) = request(
        &server,
        "POST",
        "/api/bridge/v1",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.get("result").is_none());
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/projects")
                .header("host", server.address.to_string())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[path = "catalog_http.rs"]
mod catalog_http;

#[path = "projects_more.rs"]
mod projects_more;

#[path = "service_http.rs"]
mod service_http;

#[path = "feed_stream_server.rs"]
mod feed_stream_server;

#[tokio::test]
async fn scheduler_feed_tokens_reuse_idle_revision_and_observe_writes_immediately() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let mut feeds = SchedulerFeeds::default();
    let route = server.state.bridge_route.to_string();
    {
        let mut owner = server.state.owned.lock().unwrap();
        owner.tick().unwrap();
        assert!(owner.scheduler_idle());
    }
    feeds.publish(&server.projects);
    let initial = feeds.observed[&route];
    let bus = server.projects.agents.events();
    let feed = bus.recorded("feed");
    let conversations = bus.recorded("conversation");
    assert_eq!(feed.len(), 1);
    assert_eq!(feed[0]["project_id"], "test-project");
    assert_eq!(feed[0]["conversation_id"], "default");
    assert!(feed[0]["rev"].is_string());
    assert!(conversations[0]["state_version"].is_u64());
    assert!(conversations[0]["app_gen"].is_u64());
    assert!(conversations[0]["feed_rev"].is_string());
    assert_eq!(feeds.revision_reads, 1);
    assert_eq!(bus.recorded("feed").len(), 1);
    feeds.publish(&server.projects);
    assert_eq!(feeds.observed[&route], initial);
    assert_eq!(feeds.revision_reads, 1);
    {
        let mut owner = server.state.owned.lock().unwrap();
        owner.conversation.bump_feed_rev().unwrap();
        assert_ne!(owner.feed_change_token(), initial);
        // A busy owner leaves the token unconsumed for the next pass.
        feeds.publish(&server.projects);
        assert_eq!(feeds.observed[&route], initial);
        assert_eq!(feeds.revision_reads, 1);
    }
    feeds.publish(&server.projects);
    assert_eq!(
        feeds.observed[&route],
        server.state.owned.lock().unwrap().feed_change_token()
    );
    assert_ne!(feeds.observed[&route], initial);
    assert_eq!(feeds.revision_reads, 2);
    assert_eq!(bus.recorded("feed").len(), 2);
}

#[tokio::test]
async fn desktop_preflight_does_not_wait_for_service_gate() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let _gate = server.service.gate.write().await;
    let response = tokio::time::timeout(
        Duration::from_secs(1),
        server.router.clone().oneshot(
            Request::builder()
                .method("OPTIONS")
                .uri("/api/v1/service/build")
                .header("host", server.address.to_string())
                .header("origin", "http://tauri.localhost")
                .header("sec-fetch-site", "cross-site")
                .header("access-control-request-method", "GET")
                .body(Body::empty())
                .unwrap(),
        ),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        response.headers()["access-control-allow-origin"],
        "http://tauri.localhost"
    );
}

#[tokio::test]
async fn service_events_use_numeric_versions_and_close_the_unified_bus() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let (_, preview) = request(&server, "GET", "/api/v1/service", Value::Null).await;
    let bus = server.projects.agents.events();
    let events = bus.recorded("service");
    assert!(events.last().unwrap()["version"].is_u64());
    assert_eq!(events.last().unwrap()["phase"], "running");
    assert_eq!(
        events.last().unwrap()["version"]
            .as_u64()
            .unwrap()
            .to_string(),
        preview["version"].as_str().unwrap()
    );
    server.service.close_streams();
    assert!(bus.is_closed());
}
