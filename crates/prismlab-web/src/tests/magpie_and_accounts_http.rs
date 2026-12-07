//! Mounted by agent_config.rs; all homes, stores and network peers are isolated.
use super::*;
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    sync::atomic::AtomicUsize,
    thread,
    time::Duration,
};

use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use prismlab_host::agent_config::{AntigravityAuthMode, CatalogPlatform, MagpieImportResult};
use tower::ServiceExt;

const NATIVE_KEY: &str = "synthetic-native-secret-never-returned";
static NEXT: AtomicUsize = AtomicUsize::new(0);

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
    environment: DiscoveryEnvironment,
    service: Arc<AgentConfigService>,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-magpie-http-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        let home = root.join("home");
        for dir in [".config/magpie", ".claude", ".codex", ".gemini"] {
            fs::create_dir_all(home.join(dir)).unwrap();
        }
        fs::write(home.join(".claude/settings.json"), json!({
            "model":"native-claude", "env": {"ANTHROPIC_BASE_URL":"https://native.example", "ANTHROPIC_AUTH_TOKEN":NATIVE_KEY}
        }).to_string()).unwrap();
        fs::write(home.join(".codex/config.toml"), "model = 'native-codex'\n").unwrap();
        let environment = DiscoveryEnvironment {
            home: Some(home.clone()),
            ..Default::default()
        };
        let paths = AgentConfigPaths {
            private_root: root.join("private"),
            claude_settings: home.join(".claude/settings.json"),
            codex_config: home.join(".codex/config.toml"),
            forbidden_roots: vec![],
        };
        let service = Arc::new(
            AgentConfigService::open_with_target_files(
                paths,
                additional_config_targets(&environment),
                secondary_config_targets(&environment),
                Arc::new(FakeAcl),
            )
            .unwrap(),
        );
        Self {
            root,
            environment,
            service,
        }
    }
    fn write(&self, relative: &str, contents: &str) {
        let path = self.environment.home.as_ref().unwrap().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
    fn gateway(&self, port: u16) {
        self.write(
            ".config/magpie/gateway.json",
            &json!({"addr":format!("0.0.0.0:{port}"),"pid":123}).to_string(),
        );
        self.write(
            ".config/magpie/providers.json",
            "invalid-json upstream-secret-never-read",
        );
    }
    fn router(&self) -> Router {
        routes(Context::configured(self.service.clone(), self.environment.clone(), None).unwrap())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if self.root.parent() == Some(std::env::temp_dir().as_path())
            && self
                .root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("prismlab-magpie-http-")
        {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

struct Gateway {
    port: u16,
    requests: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
    thread: Option<thread::JoinHandle<()>>,
}
impl Gateway {
    fn new() -> Self {
        Self::with_key(None)
    }

    fn with_key(required_key: Option<&'static str>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let received = requests.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                let (mut socket, _) = match listener.accept() {
                    Ok(socket) => socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("mock accept: {error}"),
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut byte = [0];
                while !bytes.ends_with(b"\r\n\r\n") && bytes.len() < 8192 {
                    if socket.read(&mut byte).unwrap_or_default() == 0 {
                        break;
                    }
                    bytes.push(byte[0]);
                }
                let request = String::from_utf8(bytes).unwrap();
                let path = request.split_whitespace().nth(1).unwrap_or("/");
                let denied = path == "/v1/models"
                    && required_key.is_some_and(|key| {
                        !request.lines().any(|line| {
                            line.eq_ignore_ascii_case(&format!("Authorization: Bearer {key}"))
                        })
                    });
                let body = if denied {
                    json!({"error":"unauthorized"}).to_string()
                } else if path == "/v1/models" {
                    json!({"data":[{"id":"local-model","name":"Local Model"}]}).to_string()
                } else {
                    json!({"name":"magpie","version":"mock-v1"}).to_string()
                };
                received.lock().unwrap().push(request);
                let status = if denied { 401 } else { 200 };
                let _ = write!(
                    socket,
                    "HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self {
            port,
            requests,
            stop,
            thread: Some(thread),
        }
    }
}
impl Drop for Gateway {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap();
    }
}

async fn request(router: &Router, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(format!("/api/v1/agent-config{path}"))
                .header("content-type", "application/json")
                .body(if method == "GET" {
                    Body::empty()
                } else {
                    Body::from(body.to_string())
                })
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let text = std::str::from_utf8(&bytes).unwrap();
    assert!(!text.contains(NATIVE_KEY));
    assert!(!text.contains("upstream-secret-never-read"));
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn get(router: &Router, path: &str) -> Value {
    let (status, body) = request(router, "GET", path, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{path}: {body}");
    body
}

#[tokio::test]
async fn magpie_detect_import_and_replay_are_local_masked_and_protocol_specific() {
    let fixture = Fixture::new();
    let gateway = Gateway::new();
    fixture.gateway(gateway.port);
    let router = fixture.router();
    let detected = get(&router, "/magpie/detect").await;
    assert_eq!(detected["running"], true);
    assert_eq!(
        detected["gateway_url"],
        format!("http://127.0.0.1:{}", gateway.port)
    );
    assert_eq!(detected["models"][0]["id"], "local-model");
    assert_eq!(detected["version"], "mock-v1");
    assert_eq!(detected["existing_channel_ids"], json!([]));
    assert_eq!(detected["existing_protocols"], json!([]));
    assert_eq!(detected["caller_key_configured"], false);
    assert!(detected["gateway_auth_hint"].is_null());

    let command = json!({"command_id":"import-one","protocol":"openai-responses"});
    let (status, first) = request(&router, "POST", "/magpie/import", command.clone()).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["created"], true);
    assert_eq!(first["channel"]["auth"], "bearer");
    assert_eq!(first["channel"]["default_model"], "local-model");
    assert!(first["channel"]["key_mask"].is_string());
    assert!(first["channel"].get("key").is_none());
    assert_eq!(first["channel"]["base_url"], detected["openai_base_url"]);
    let count = gateway.requests.lock().unwrap().len();
    assert_eq!(
        request(&router, "POST", "/magpie/import", command.clone())
            .await
            .1,
        first
    );
    assert_eq!(gateway.requests.lock().unwrap().len(), count);

    let (_, update) = request(
        &router,
        "POST",
        "/magpie/import",
        json!({
            "command_id":"import-two", "protocol":"openai-responses", "name":"My Magpie"
        }),
    )
    .await;
    assert_eq!(update["created"], false);
    assert_eq!(update["channel"]["id"], first["channel"]["id"]);
    assert_eq!(update["channel"]["name"], "My Magpie");
    for (index, protocol) in ["anthropic-messages", "openai-chat"].iter().enumerate() {
        let (status, result) = request(
            &router,
            "POST",
            "/magpie/import",
            json!({
                "command_id":format!("protocol-{index}"), "protocol":protocol,
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(result["created"], true);
        assert_ne!(result["channel"]["id"], first["channel"]["id"]);
        assert_eq!(
            result["channel"]["auth"],
            if index == 0 { "x-api-key" } else { "bearer" }
        );
        assert_eq!(result["channel"]["default_model"], "local-model");
        assert_eq!(
            result["channel"]["base_url"],
            detected[if index == 0 {
                "anthropic_base_url"
            } else {
                "openai_base_url"
            }]
        );
    }
    assert_eq!(
        get(&router, "/channels").await["items"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        get(&router, "/magpie/detect").await["existing_channel_ids"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let protocols = get(&router, "/magpie/detect").await["existing_protocols"].clone();
    for protocol in ["anthropic-messages", "openai-responses", "openai-chat"] {
        assert!(protocols.as_array().unwrap().contains(&json!(protocol)));
    }
    let conflict = request(
        &router,
        "POST",
        "/magpie/import",
        json!({
            "command_id":"import-one", "protocol":"anthropic-messages"
        }),
    )
    .await;
    assert_eq!(conflict.0, StatusCode::CONFLICT);
    assert!(
        gateway
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|request| request.starts_with("GET /v1/models "))
            .all(|request| request
                .to_ascii_lowercase()
                .contains(&"Authorization: Bearer magpie-prismlab".to_ascii_lowercase()))
    );
    drop(gateway);
    // A committed command remains replayable after the gateway has stopped.
    assert_eq!(
        request(&router, "POST", "/magpie/import", command).await.1,
        first
    );
    assert_eq!(
        fixture
            .service
            .applied(ConfigRuntime::Codex)
            .unwrap()
            .status,
        prismlab_host::agent_config::AppliedStatus::Unmanaged
    );
}

#[tokio::test]
async fn magpie_offline_and_non_loopback_detection_never_import_or_expose_provider_secrets() {
    let fixture = Fixture::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    fixture.gateway(listener.local_addr().unwrap().port());
    drop(listener);
    let router = fixture.router();
    let detected = get(&router, "/magpie/detect").await;
    assert_eq!(detected["detected"], true);
    assert_eq!(detected["running"], false);
    assert_eq!(
        detected["detail"],
        "已检测到本机 Magpie 配置，但网关未运行，请先启动 Magpie 后再接入。"
    );
    assert_eq!(
        request(
            &router,
            "POST",
            "/magpie/import",
            json!({"command_id":"offline","protocol":"openai-chat"})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(get(&router, "/channels").await["items"], json!([]));
    fixture.write(
        ".config/magpie/gateway.json",
        r#"{"addr":"192.168.0.1:3425"}"#,
    );
    assert_eq!(
        request(&router, "GET", "/magpie/detect", Value::Null)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn magpie_custom_gateway_key_is_private_and_survives_sync_and_replay() {
    const GATEWAY_KEY: &str = "synthetic-magpie-caller-key";
    let fixture = Fixture::new();
    let gateway = Gateway::with_key(Some(GATEWAY_KEY));
    fixture.gateway(gateway.port);
    let router = fixture.router();
    fixture.write(
        ".config/magpie/caller-keys.json",
        &json!([{"secret":GATEWAY_KEY,"off":true}, {"secret":" "}]).to_string(),
    );
    let disabled = get(&router, "/magpie/detect").await;
    assert_eq!(disabled["caller_key_configured"], false);
    assert!(disabled["gateway_auth_hint"].is_null());
    fixture.write(
        ".config/magpie/caller-keys.json",
        &json!([
            {"id":"enabled", "secret":GATEWAY_KEY},
            {"id":"disabled", "secret":NATIVE_KEY, "off":true}
        ])
        .to_string(),
    );
    let detection = get(&router, "/magpie/detect").await;
    assert_eq!(detection["caller_key_configured"], true);
    assert_eq!(detection["models"], json!([]));
    assert!(!detection.to_string().contains(GATEWAY_KEY));

    let command = json!({"command_id":"custom-key", "protocol":"openai-responses",
        "base_url":format!("http://localhost:{}/", gateway.port), "api_key":GATEWAY_KEY});
    let (status, imported) = request(&router, "POST", "/magpie/import", command.clone()).await;
    assert_eq!(status, StatusCode::OK, "{imported}");
    assert_eq!(imported["channel"]["models"][0]["id"], "local-model");
    assert!(!imported.to_string().contains(GATEWAY_KEY));
    let id = imported["channel"]["id"].as_str().unwrap();
    let saved = || {
        serde_json::from_slice::<Value>(
            &fs::read(fixture.root.join("private/channels.json")).unwrap(),
        )
        .unwrap()
    };
    let file = saved();
    assert_eq!(file["channels"][id]["key"], GATEWAY_KEY);
    assert!(
        file["commands"]["custom-key"]["request"]
            .get("api_key")
            .is_none()
    );
    assert_eq!(
        file["commands"]["custom-key"]["request"]["has_custom_key"],
        true
    );
    assert!(!file["commands"].to_string().contains(GATEWAY_KEY));
    let keyed_requests = gateway
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|request| request.contains(&format!("Bearer {GATEWAY_KEY}")))
        .count();
    assert_eq!(keyed_requests, 1);

    let (status, synced) = request(
        &router,
        "POST",
        "/magpie/import",
        json!({
            "command_id":"keep-key", "protocol":"openai-responses", "api_key":""
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{synced}");
    assert_eq!(synced["created"], false);
    assert_eq!(synced["channel"], imported["channel"]);
    assert_eq!(saved()["channels"][id]["key"], GATEWAY_KEY);

    let replacement = "synthetic-replacement-key";
    let (status, _) = request(
        &router,
        "POST",
        "/magpie/import",
        json!({
            "command_id":"replace-key", "protocol":"openai-responses", "api_key":replacement
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved()["channels"][id]["key"], replacement);
    assert!(!saved()["commands"].to_string().contains(replacement));
    drop(gateway);
    assert_eq!(
        request(&router, "POST", "/magpie/import", command).await.1,
        imported
    );
    assert_eq!(saved()["channels"][id]["key"], replacement);
}

#[tokio::test]
async fn magpie_origin_override_is_validated_and_selects_its_own_gateway() {
    let fixture = Fixture::new();
    let first = Gateway::new();
    let selected = Gateway::new();
    fixture.gateway(first.port);
    let router = fixture.router();
    for (index, invalid) in [
        "http://example.com:3425",
        "http://user@127.0.0.1:3425",
        "http://127.0.0.1:3425?token=secret",
        "http://127.0.0.1:3425/v1",
    ]
    .iter()
    .enumerate()
    {
        let (status, _) = request(&router, "POST", "/magpie/import", json!({
            "command_id":format!("bad-origin-{index}"), "protocol":"openai-chat", "base_url":invalid
        })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    for (index, key) in ["bad\nkey".to_owned(), "x".repeat(4097)].iter().enumerate() {
        let (status, _) = request(
            &router,
            "POST",
            "/magpie/import",
            json!({
                "command_id":format!("bad-key-{index}"), "protocol":"openai-chat", "api_key":key
            }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    assert!(first.requests.lock().unwrap().is_empty());
    for (index, host) in ["localhost", "127.0.0.1"].iter().enumerate() {
        let (status, result) = request(
            &router,
            "POST",
            "/magpie/import",
            json!({
                "command_id":format!("selected-{index}"), "protocol":"openai-chat",
                "base_url":format!("http://{host}:{}", selected.port)
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{result}");
        assert_eq!(result["created"], index == 0);
        assert_eq!(
            result["channel"]["base_url"],
            format!("http://127.0.0.1:{}/v1", selected.port)
        );
    }
    assert!(first.requests.lock().unwrap().is_empty());
    assert_eq!(
        get(&router, "/channels").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn native_drafts_collapse_magpie_and_merge_normalized_protocol_endpoints() {
    let fixture = Fixture::new();
    fixture.gateway(3435);
    fixture.write(
        ".claude/settings.json",
        &json!({"env":{
            "ANTHROPIC_BASE_URL":"http://localhost:3435/", "ANTHROPIC_AUTH_TOKEN":NATIVE_KEY
        }})
        .to_string(),
    );
    fixture.write(".codex/config.toml", "model_provider = 'magpie'\nmodel = 'm'\n[model_providers.magpie]\nbase_url = 'http://127.0.0.1:3435/v1'\nwire_api = 'responses'\n");
    assert_eq!(
        fixture
            .service
            .native_channel_drafts(ConfigRuntime::Claude)
            .unwrap()
            .drafts
            .len(),
        1
    );
    assert_eq!(
        fixture
            .service
            .native_channel_drafts(ConfigRuntime::Codex)
            .unwrap()
            .drafts
            .len(),
        1
    );
    let router = fixture.router();
    let collapsed = get(&router, "/native-drafts").await;
    assert_eq!(collapsed["notices"], json!(["magpie_drafts_collapsed"]));
    for runtime in ["claude", "codex"] {
        let item = collapsed["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["runtime"] == runtime)
            .unwrap();
        assert_eq!(item["drafts"], json!([]));
        assert!(
            item["notices"]
                .as_array()
                .unwrap()
                .contains(&json!("magpie_drafts_collapsed"))
        );
    }
    fixture.write(".codex/config.toml", "model_provider = 'a'\nmodel = 'model-a'\n[model_providers.a]\nbase_url = 'https://API.example:443/v1/'\nwire_api = 'responses'\n[model_providers.b]\nbase_url = 'https://api.example/v1'\nwire_api = 'responses'\n[profiles.b]\nmodel_provider = 'b'\nmodel = 'model-b'\n[model_providers.chat]\nbase_url = 'https://api.example/v1'\nwire_api = 'chat'\n");
    fixture.write(
        ".config/opencode/opencode.json",
        &json!({"model":"other/model-c", "provider":{"other":{
            "npm":"@ai-sdk/openai", "options":{"baseURL":"https://api.example/v1/"},
            "models":{"model-c":{}}
        }}})
        .to_string(),
    );
    let direct = fixture
        .service
        .native_channel_drafts(ConfigRuntime::Codex)
        .unwrap();
    assert_eq!(direct.drafts.len(), 3);
    let response = get(&router, "/native-drafts").await;
    let codex = response["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["runtime"] == "codex")
        .unwrap();
    assert_eq!(codex["drafts"].as_array().unwrap().len(), 2);
    let responses = codex["drafts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|draft| draft["protocol"] == "openai-responses")
        .unwrap();
    assert_eq!(responses["base_url"], "https://api.example/v1");
    assert_eq!(responses["models"].as_array().unwrap().len(), 3);
    let opencode = response["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["runtime"] == "opencode")
        .unwrap();
    assert_eq!(opencode["drafts"], json!([]));
}

#[tokio::test]
async fn native_drafts_aggregate_masks_and_keep_other_runtimes_when_one_is_invalid() {
    let fixture = Fixture::new();
    fixture.write(".codex/config.toml", "not-valid = [");
    let response = get(&fixture.router(), "/native-drafts").await;
    let items = response["items"].as_array().unwrap();
    assert_eq!(items.len(), 11);
    assert!(items.iter().any(|item| item["runtime"] == "grok-build"));
    assert!(items.iter().any(|item| item["runtime"] == "dsh"));
    let claude = items
        .iter()
        .find(|item| item["runtime"] == "claude")
        .unwrap();
    assert_eq!(claude["drafts"][0]["base_url"], "https://native.example");
    assert_eq!(claude["drafts"][0]["auth_observed"], "present");
    assert!(
        claude["drafts"][0]["key_mask"]
            .as_str()
            .unwrap()
            .starts_with('•')
    );
    let codex = items
        .iter()
        .find(|item| item["runtime"] == "codex")
        .unwrap();
    assert_eq!(codex["notices"], json!(["native_configuration_unreadable"]));
}

#[tokio::test]
async fn provider_accounts_cover_the_ordered_catalog_and_every_model_source_route() {
    let fixture = Fixture::new();
    // Clean native settings without custom API endpoint/key so all runtimes exercise default provider_account mode.
    fixture.write(".claude/settings.json", r#"{"model":"native-claude"}"#);
    let router = fixture.router();
    let accounts = get(&router, "/provider-accounts").await;
    let items = accounts["items"].as_array().unwrap();
    let expected = [
        ("claude", "anthropic", "Anthropic / Claude 账户"),
        ("codex", "openai", "OpenAI / ChatGPT 账户"),
        ("antigravity", "google", "Google / Antigravity 账户"),
        ("copilot", "github", "GitHub Copilot"),
        ("cursor", "cursor", "Cursor 账户"),
        ("grok-build", "xai", "xAI / Grok 账户"),
        ("kimi", "moonshot", "Moonshot / Kimi 账户"),
        ("dsh", "deepseek", "DeepSeek 账户"),
        ("mimocode", "xiaomi", "Xiaomi / MiMo 账户"),
        ("minimax-code", "minimax", "MiniMax 账户"),
        ("qwen", "alibaba", "阿里云百炼 / Qwen 账户"),
        ("codebuddy", "tencent", "腾讯 CodeBuddy 账户"),
        ("mistral", "mistral", "Mistral Vibe 账户"),
        ("opencode", "opencode", "OpenCode 原生账户"),
        ("pi", "pi", "Pi 原生提供商账户"),
        ("droid", "factory", "Factory / Droid 账户"),
        ("hermes", "hermes", "Hermes Agent 账户"),
        ("omp", "omp", "OMP 原生提供商账户"),
        ("cline", "cline", "Cline 账户"),
        ("commandcode", "commandcode", "Command Code 账户"),
        ("kilocode", "kilocode", "Kilo Code 账户"),
        ("snow", "snow", "Snow CLI 本地配置档"),
        ("stepcode", "stepfun", "阶跃星辰 / Step Code 账户"),
        ("amp", "amp", "Amp 账户"),
        (
            "gemini",
            "google-gemini-legacy",
            "Google / Gemini CLI 账户（旧版）",
        ),
        ("devin", "devin", "Devin 账户"),
    ];
    let catalog = builtin_catalog().unwrap();
    assert_eq!(items.len(), expected.len());
    assert_eq!(items.len(), catalog.agents.len());
    for (item, (id, provider, label)) in items.iter().zip(expected) {
        assert_eq!(item["id"], id);
        assert_eq!(item["provider_id"], provider);
        assert_eq!(item["provider_label"], label);
        assert_eq!(item["runtimes"], json!([id]));
        assert_eq!(
            item["auth_kind"],
            if id == "antigravity" {
                "oauth_browser"
            } else {
                "native_cli"
            }
        );
        assert!(catalog.get(id).is_some());
        let source = get(&router, &format!("/agents/{id}/model-source")).await;
        assert_eq!(source["runtime"], id);
        assert_eq!(source["mode"], "provider_account");
        assert_eq!(source["provider_account_id"], id);
        assert_eq!(source["can_use_provider_account"], true);
        assert_eq!(
            source["can_use_api_channel"],
            id == "antigravity"
                || catalog.get(id).unwrap().config_writer
                    != prismlab_host::agent_config::ConfigWriter::None
        );
        assert!(source["channel_id"].is_null());
        assert!(source["channel_name"].is_null());
    }
}

fn provider_account<'a>(accounts: &'a Value, id: &str) -> &'a Value {
    accounts["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == id)
        .unwrap()
}

#[tokio::test]
async fn provider_accounts_use_native_credential_shapes_and_platform_paths() {
    for (platform, variable, cursor_file) in [
        (
            CatalogPlatform::Windows,
            "APPDATA",
            "cursor-root/Cursor/auth.json",
        ),
        (
            CatalogPlatform::Linux,
            "XDG_CONFIG_HOME",
            "cursor-root/cursor/auth.json",
        ),
        (CatalogPlatform::Macos, "", ".cursor/auth.json"),
    ] {
        let mut fixture = Fixture::new();
        fixture.environment.platform = platform;
        let home = fixture.environment.home.clone().unwrap();
        if platform == CatalogPlatform::Windows {
            fixture.environment.appdata = Some(home.join("cursor-root"));
        } else if !variable.is_empty() {
            fixture
                .environment
                .variables
                .insert(variable.into(), home.join("cursor-root"));
        }
        fixture
            .environment
            .variables
            .insert("GROK_HOME".into(), home.join("grok-root"));
        // Generic settings and the non-selected default directory cannot establish login.
        for file in [
            ".cursor/cli-config.json",
            ".grok/auth.json",
            ".dsh/.credentials.yaml",
            ".hermes/config.yaml",
            ".omp/agent/models.yml",
            ".cline/data/settings/providers.json",
            ".config/amp/settings.json",
            ".kilocode/config.json",
        ] {
            fixture.write(file, NATIVE_KEY);
        }
        let router = fixture.router();
        let accounts = get(&router, "/provider-accounts").await;
        assert_eq!(
            provider_account(&accounts, "cursor")["status"],
            if platform == CatalogPlatform::Macos {
                "unknown"
            } else {
                "signed_out"
            }
        );
        assert_eq!(
            provider_account(&accounts, "grok-build")["status"],
            "signed_out"
        );
        for id in [
            "dsh",
            "hermes",
            "omp",
            "cline",
            "amp",
            "minimax-code",
            "mistral",
            "snow",
        ] {
            let item = provider_account(&accounts, id);
            assert_eq!(item["status"], "unknown");
            assert!(
                item["detail"]
                    .as_str()
                    .unwrap()
                    .contains("原生登录入口确认")
            );
        }
        for id in ["mimocode", "kilocode", "commandcode", "stepcode", "devin"] {
            let item = provider_account(&accounts, id);
            assert_eq!(item["status"], "signed_out", "expected signed_out for {id}");
        }
        // Cursor retains metadata detection; Grok requires its named key record.
        fixture.write(cursor_file, NATIVE_KEY);
        fixture.write(
            "grok-root/auth.json",
            &json!({"grok": {"key": NATIVE_KEY}}).to_string(),
        );
        let accounts = get(&router, "/provider-accounts").await;
        for id in ["cursor", "grok-build"] {
            assert_eq!(provider_account(&accounts, id)["status"], "signed_in");
        }
        fixture.write(cursor_file, "");
        fixture.write("grok-root/auth.json", "");
        let accounts = get(&router, "/provider-accounts").await;
        for id in ["cursor", "grok-build"] {
            assert_eq!(provider_account(&accounts, id)["status"], "unknown");
        }
    }
}

#[tokio::test]
async fn provider_accounts_reject_directory_markers_and_unresolved_roots() {
    let mut fixture = Fixture::new();
    fixture.environment.platform = CatalogPlatform::Linux;
    let home = fixture.environment.home.clone().unwrap();
    for relative in [".config/cursor/auth.json", ".grok/auth.json"] {
        fs::create_dir_all(home.join(relative)).unwrap();
    }
    let accounts = get(&fixture.router(), "/provider-accounts").await;
    for id in ["cursor", "grok-build"] {
        assert_eq!(provider_account(&accounts, id)["status"], "unknown");
    }
    fixture.environment.home = None;
    for variable in ["XDG_CONFIG_HOME", "GROK_HOME"] {
        fixture
            .environment
            .variables
            .insert(variable.into(), "relative-root".into());
    }
    let accounts = get(&fixture.router(), "/provider-accounts").await;
    for id in ["cursor", "grok-build"] {
        assert_eq!(provider_account(&accounts, id)["status"], "unknown");
    }
}

#[tokio::test]
async fn provider_accounts_and_model_source_follow_apply_restore_and_antigravity_modes() {
    let fixture = Fixture::new();
    fixture.write(".claude/settings.json", r#"{"model":"native-claude"}"#);
    fixture.write(
        ".claude/.credentials.json",
        r#"{"claudeAiOauth":{"accessToken":"synthetic-oauth-token"}}"#,
    );
    fixture.write(
        ".codex/auth.json",
        &json!({"OPENAI_API_KEY":NATIVE_KEY}).to_string(),
    );
    fixture
        .service
        .set_antigravity_auth(
            "google",
            0,
            AntigravityAuthMode::GoogleAccount,
            &fixture.environment,
        )
        .unwrap();
    let router = fixture.router();
    let accounts = get(&router, "/provider-accounts").await;
    let account = |id: &str| {
        accounts["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id)
            .unwrap()
    };
    for id in [
        "claude",
        "codex",
        "antigravity",
        "gemini",
        "copilot",
        "kimi",
        "opencode",
        "codebuddy",
        "qwen",
    ] {
        assert_eq!(account(id)["runtimes"], json!([id]));
    }
    assert_eq!(account("claude")["status"], "signed_in");
    assert_eq!(account("codex")["status"], "overridden_by_channel");
    assert_eq!(account("codex")["active_source"], "custom_api");
    assert_eq!(account("gemini")["status"], "signed_out");
    assert_eq!(account("antigravity")["status"], "unknown");
    assert_eq!(account("antigravity")["auth_kind"], "oauth_browser");
    let source = get(&router, "/agents/claude/model-source").await;
    assert_eq!(source["mode"], "provider_account");
    assert_eq!(source["provider_account_id"], "claude");
    assert!(source["channel_id"].is_null());
    assert_eq!(source["active_model"], "native-claude");

    let gateway = Gateway::new();
    fixture.gateway(gateway.port);
    let (_, imported) = request(
        &router,
        "POST",
        "/magpie/import",
        json!({"command_id":"import","protocol":"anthropic-messages"}),
    )
    .await;
    let channel = &imported["channel"];
    let preview = fixture
        .service
        .preview_with_model(
            NativePreviewRequest {
                runtime: ConfigRuntime::Claude,
                expected_version: 0,
                action: NativeConfigAction::Apply {
                    channel_id: channel["id"].as_str().unwrap().into(),
                    channel_version: channel["version"].as_str().unwrap().parse().unwrap(),
                },
            },
            Some("local-model"),
        )
        .unwrap();
    assert_eq!(preview.valid_for_seconds, 600);
    fixture
        .service
        .confirm("apply", &preview.preview_id, 0, true)
        .unwrap();
    let source = get(&router, "/agents/claude/model-source").await;
    assert_eq!(source["mode"], "api_channel");
    assert_eq!(source["source"], "magpie");
    assert!(source["provider_account_id"].is_null());
    assert_eq!(source["channel_id"], channel["id"]);
    assert_eq!(source["active_model"], "local-model");
    let accounts = get(&router, "/provider-accounts").await;
    assert_eq!(
        accounts["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == "claude")
            .unwrap()["status"],
        "overridden_by_channel"
    );
    let restore = fixture
        .service
        .preview(NativePreviewRequest {
            runtime: ConfigRuntime::Claude,
            expected_version: 1,
            action: NativeConfigAction::Restore,
        })
        .unwrap();
    fixture
        .service
        .confirm("restore", &restore.preview_id, 1, true)
        .unwrap();
    assert_eq!(
        get(&router, "/agents/claude/model-source").await["mode"],
        "provider_account"
    );

    let source = get(&router, "/agents/antigravity/model-source").await;
    assert_eq!(source["mode"], "provider_account");
    assert!(source["active_model"].is_null());
    fixture
        .service
        .set_antigravity_auth(
            "local",
            1,
            AntigravityAuthMode::LocalApiKey,
            &fixture.environment,
        )
        .unwrap();
    let source = get(&router, "/agents/antigravity/model-source").await;
    assert_eq!(source["mode"], "api_channel");
    assert!(source["provider_account_id"].is_null());
    let accounts = get(&router, "/provider-accounts").await;
    assert_eq!(
        accounts["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == "antigravity")
            .unwrap()["status"],
        "overridden_by_channel"
    );
    let gemini = get(&router, "/agents/gemini/model-source").await;
    assert_eq!(gemini["can_use_api_channel"], false);
    assert_eq!(
        request(
            &router,
            "GET",
            "/agents/not-a-runtime/model-source",
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn native_preview_keeps_hash_based_stale_check_with_ten_minute_ttl() {
    let fixture = Fixture::new();
    let gateway = Gateway::new();
    fixture.gateway(gateway.port);
    let detection = detect_magpie(&fixture.environment).unwrap();
    let MagpieImportResult { channel, .. } = fixture
        .service
        .import_magpie(
            &MagpieImportRequest {
                command_id: "stale-channel".into(),
                protocol: ApiProtocol::AnthropicMessages,
                name: None,
                api_key: None,
                base_url: None,
            },
            &detection,
        )
        .unwrap();
    let preview = fixture
        .service
        .preview_with_model(
            NativePreviewRequest {
                runtime: ConfigRuntime::Claude,
                expected_version: 0,
                action: NativeConfigAction::Apply {
                    channel_id: channel.id,
                    channel_version: channel.version,
                },
            },
            Some("local-model"),
        )
        .unwrap();
    assert_eq!(preview.valid_for_seconds, 600);
    fixture.write(".claude/settings.json", r#"{"model":"external-edit"}"#);
    assert_eq!(
        fixture
            .service
            .confirm("stale-apply", &preview.preview_id, 0, true)
            .unwrap_err(),
        AgentConfigError::PreviewStale
    );
}

#[tokio::test]
async fn claude_external_magpie_with_ipv6_wildcard_is_detected_as_magpie_not_official_account() {
    let mut fixture = Fixture::new();
    fixture.environment.platform = CatalogPlatform::Windows;
    fixture.write(
        ".config/magpie/gateway.json",
        r#"{"addr":"[::]:3435","pid":999}"#,
    );
    fixture.write(
        ".claude/settings.json",
        &json!({
            "model": "txy-magpie/auto/deepseek-v4.1-flash[1m]",
            "env": {
                "ANTHROPIC_BASE_URL": "http://127.0.0.1:3435",
                "ANTHROPIC_AUTH_TOKEN": NATIVE_KEY
            }
        })
        .to_string(),
    );
    // Stale oauthAccount in ~/.claude.json must not make Claude look signed in.
    fixture.write(
        ".claude.json",
        r#"{"oauthAccount":{"emailAddress":"stale-user@example.com"}}"#,
    );
    let router = fixture.router();
    let source = get(&router, "/agents/claude/model-source").await;
    assert_eq!(source["mode"], "api_channel");
    assert_eq!(source["source"], "magpie");
    assert!(source["provider_account_id"].is_null());
    assert!(source["channel_id"].is_null());
    assert_eq!(source["channel_name"], "本机 Magpie");
    assert_eq!(source["base_url"], "http://127.0.0.1:3435");
    assert_eq!(
        source["active_model"],
        "txy-magpie/auto/deepseek-v4.1-flash[1m]"
    );

    let accounts = get(&router, "/provider-accounts").await;
    let claude = provider_account(&accounts, "claude");
    assert_eq!(claude["status"], "overridden_by_channel");
    assert!(claude["active_channel_id"].is_null());
    assert_eq!(claude["active_channel_name"], "本机 Magpie");
    assert!(
        !serde_json::to_string(&accounts)
            .unwrap()
            .contains("stale-user@example.com")
    );
}

#[tokio::test]
async fn claude_custom_api_and_cleared_credentials_never_report_official_signed_in() {
    let mut fixture = Fixture::new();
    fixture.environment.platform = CatalogPlatform::Windows;
    let router = fixture.router();

    // Default Fixture::new() points Claude at https://native.example + ANTHROPIC_AUTH_TOKEN.
    let source = get(&router, "/agents/claude/model-source").await;
    assert_eq!(source["mode"], "api_channel");
    assert_eq!(source["source"], "custom_api");
    assert!(source["provider_account_id"].is_null());
    assert_eq!(source["base_url"], "https://native.example");
    let accounts = get(&router, "/provider-accounts").await;
    assert_eq!(
        provider_account(&accounts, "claude")["status"],
        "overridden_by_channel"
    );

    // Clean native settings without custom API: absent, mcpOAuth-only, and cleared OAuth all stay signed_out.
    fixture.write(".claude/settings.json", r#"{"model":"sonnet"}"#);
    assert_eq!(
        provider_account(&get(&router, "/provider-accounts").await, "claude")["status"],
        "signed_out"
    );
    fixture.write(
        ".claude/.credentials.json",
        r#"{"mcpOAuth":{"demo":{"accessToken":"mcp-secret-never-returned"}}}"#,
    );
    let accounts = get(&router, "/provider-accounts").await;
    assert_eq!(
        provider_account(&accounts, "claude")["status"],
        "signed_out"
    );
    assert!(
        !serde_json::to_string(&accounts)
            .unwrap()
            .contains("mcp-secret-never-returned")
    );

    fixture.write(
        ".claude/.credentials.json",
        r#"{"claudeAiOauth":{"accessToken":"","refreshToken":""}}"#,
    );
    assert_eq!(
        provider_account(&get(&router, "/provider-accounts").await, "claude")["status"],
        "signed_out"
    );

    fixture.write(
        ".claude/.credentials.json",
        r#"{"claudeAiOauth":{"accessToken":"synthetic-oauth-secret"}}"#,
    );
    let accounts = get(&router, "/provider-accounts").await;
    assert_eq!(provider_account(&accounts, "claude")["status"], "signed_in");
    assert!(
        !serde_json::to_string(&accounts)
            .unwrap()
            .contains("synthetic-oauth-secret")
    );

    // Custom API key even against official/default endpoint still overrides official subscription.
    fixture.write(
        ".claude/settings.json",
        &json!({"env":{"ANTHROPIC_API_KEY": NATIVE_KEY}}).to_string(),
    );
    let source = get(&router, "/agents/claude/model-source").await;
    assert_eq!(source["mode"], "api_channel");
    assert_eq!(source["source"], "custom_api");
    assert_eq!(
        provider_account(&get(&router, "/provider-accounts").await, "claude")["status"],
        "overridden_by_channel"
    );
}

#[tokio::test]
async fn native_oauth_accounts_require_credentials_and_codex_api_keys_select_api_mode() {
    let fixture = Fixture::new();
    let router = fixture.router();
    for payload in [
        json!({}),
        json!({"tokens":{"access_token":" ","id_token":""}}),
    ] {
        fixture.write(".codex/auth.json", &payload.to_string());
        let accounts = get(&router, "/provider-accounts").await;
        assert_eq!(provider_account(&accounts, "codex")["status"], "signed_out");
        assert_eq!(
            provider_account(&accounts, "codex")["active_source"],
            "native_account"
        );
    }
    for field in ["access_token", "id_token"] {
        let mut tokens = serde_json::Map::new();
        tokens.insert(field.into(), json!(NATIVE_KEY));
        fixture.write(".codex/auth.json", &json!({"tokens":tokens}).to_string());
        let accounts = get(&router, "/provider-accounts").await;
        assert_eq!(provider_account(&accounts, "codex")["status"], "signed_in");
        assert_eq!(
            provider_account(&accounts, "codex")["active_source"],
            "native_account"
        );
        assert_eq!(
            provider_account(&accounts, "codex")["can_use_api_channel"],
            true
        );
    }
    fixture.write(
        ".codex/auth.json",
        &json!({"OPENAI_API_KEY":NATIVE_KEY}).to_string(),
    );
    let source = get(&router, "/agents/codex/model-source").await;
    assert_eq!(source["mode"], "api_channel");
    assert_eq!(source["source"], "custom_api");
    assert!(source["provider_account_id"].is_null());

    for (runtime, file, valid) in [
        (
            "qwen",
            ".qwen/oauth_creds.json",
            json!({"access_token":NATIVE_KEY}),
        ),
        (
            "kimi",
            ".kimi-code/credentials/kimi-code.json",
            json!({"access_token":NATIVE_KEY}),
        ),
        (
            "grok-build",
            ".grok/auth.json",
            json!({"grok":{"key":NATIVE_KEY}}),
        ),
        (
            "gemini",
            ".gemini/oauth_creds.json",
            json!({"refresh_token":NATIVE_KEY}),
        ),
        (
            "commandcode",
            ".commandcode/auth.json",
            json!({"apiKey":NATIVE_KEY}),
        ),
    ] {
        for empty in [
            json!({}),
            json!({"access_token":"", "refresh_token":" ", "apiKey":"", "grok":{"key":""}}),
        ] {
            fixture.write(file, &empty.to_string());
            let accounts = get(&router, "/provider-accounts").await;
            assert_eq!(
                provider_account(&accounts, runtime)["status"],
                "signed_out",
                "{runtime}"
            );
        }
        fixture.write(file, &valid.to_string());
        let accounts = get(&router, "/provider-accounts").await;
        assert_eq!(
            provider_account(&accounts, runtime)["status"],
            "signed_in",
            "{runtime}"
        );
    }
}

#[tokio::test]
async fn all_native_writers_classify_the_active_api_connection() {
    for base in ["https://custom.example/v1", "http://localhost:3435/v1", ""] {
        let fixture = Fixture::new();
        fixture.gateway(3435);
        let key = if base.is_empty() { NATIVE_KEY } else { "" };
        fixture.write(
            ".claude/settings.json",
            &json!({"model":"m", "env":{
                "ANTHROPIC_BASE_URL":base, "ANTHROPIC_API_KEY":key
            }})
            .to_string(),
        );
        fixture.write(".codex/config.toml", &format!("model = 'm'\nmodel_provider = 'custom'\n[model_providers.custom]\nbase_url = '{base}'\nexperimental_bearer_token = '{key}'\n"));
        fixture.write(
            ".config/opencode/opencode.json",
            &json!({"model":"custom/m", "provider":{
                "custom":{"npm":"@ai-sdk/openai", "options":{"baseURL":base, "apiKey":key}}
            }})
            .to_string(),
        );
        fixture.write(
            ".pi/agent/settings.json",
            r#"{"defaultProvider":"custom","defaultModel":"m"}"#,
        );
        fixture.write(".pi/agent/models.json", &json!({"providers":{
            "custom":{"api":"openai-completions", "apiKey":key, "models":[{"id":"m","baseUrl":base}]}
        }}).to_string());
        fixture.write(".kimi-code/config.toml", &format!("default_model = 'm'\n[models.m]\nprovider = 'custom'\nmodel = 'wire-m'\n[providers.custom]\ntype = 'kimi'\nbase_url = '{base}'\napi_key = '{key}'\n"));
        fixture.write(
            ".qwen/settings.json",
            &json!({"model":{"name":"custom/m"},
                "security":{"auth":{"selectedType":"openai"}},
                "providers":{"custom":{"baseUrl":base,"apiKey":key}}
            })
            .to_string(),
        );
        fixture.write(".codebuddy/settings.json", r#"{"model":"custom-local:m"}"#);
        fixture.write(
            ".codebuddy/models.json",
            &json!({"models":[{
                "id":"m", "api":"openai-completions", "url":base, "apiKey":key, "vendor":"custom"
            }]})
            .to_string(),
        );
        fixture.write(".copilot/settings.json", r#"{"model":"custom/m"}"#);
        fixture.write(
            ".copilot/providers.json",
            &json!({"providers":[{
                "name":"custom", "type":"openai", "baseUrl":base, "apiKey":key
            }]})
            .to_string(),
        );
        fixture.write(".factory/settings.json", &json!({"sessionDefaultSettings":{"model":"chosen"},
            "customModels":[{"id":"chosen", "model":"m", "provider":"openai", "baseUrl":base,"apiKey":key}]
        }).to_string());
        let router = fixture.router();
        let expected = if base.starts_with("http://") {
            "magpie"
        } else {
            "custom_api"
        };
        for runtime in [
            "claude",
            "codex",
            "opencode",
            "pi",
            "kimi",
            "qwen",
            "codebuddy",
            "copilot",
            "droid",
        ] {
            let source = get(&router, &format!("/agents/{runtime}/model-source")).await;
            assert_eq!(source["mode"], "api_channel", "{runtime}: {source}");
            assert_eq!(source["source"], expected, "{runtime}: {source}");
            assert!(source["provider_account_id"].is_null());
        }
        let accounts = get(&router, "/provider-accounts").await;
        for runtime in [
            "claude",
            "codex",
            "opencode",
            "pi",
            "kimi",
            "qwen",
            "codebuddy",
            "copilot",
            "droid",
        ] {
            let account = provider_account(&accounts, runtime);
            assert_eq!(account["status"], "overridden_by_channel", "{runtime}");
            assert_eq!(account["active_source"], expected);
            assert!(account["active_model"].is_string());
            if !base.is_empty() {
                assert!(account["active_base_url"].is_string());
            }
        }
    }
}

#[tokio::test]
async fn codex_source_uses_selected_profile_and_builtin_gateway_override() {
    let fixture = Fixture::new();
    fixture.gateway(3435);
    fixture.write(
        ".codex/auth.json",
        &json!({"tokens":{"access_token":NATIVE_KEY}}).to_string(),
    );
    let router = fixture.router();
    fixture.write(".codex/config.toml", "model = 'native'\n[model_providers.unused]\nbase_url = 'https://custom.example/v1'\nexperimental_bearer_token = 'unused'\n");
    assert_eq!(
        get(&router, "/agents/codex/model-source").await["mode"],
        "provider_account"
    );
    fixture.write(".codex/config.toml", "model = 'native'\nprofile = 'active'\n[profiles.active]\nmodel = 'chosen'\nmodel_provider = 'custom'\n[model_providers.custom]\nbase_url = 'https://api.openai.com/v1'\nexperimental_bearer_token = 'api-key'\n");
    let source = get(&router, "/agents/codex/model-source").await;
    assert_eq!(source["source"], "custom_api");
    assert_eq!(source["active_model"], "chosen");
    fixture.write(
        ".codex/config.toml",
        "model = 'native'\nopenai_base_url = 'http://127.0.0.1:3435/backend-api/codex'\n",
    );
    assert_eq!(
        get(&router, "/agents/codex/model-source").await["source"],
        "magpie"
    );
}

#[tokio::test]
async fn put_channel_accepts_large_model_list_above_default_128kib_limit() {
    let fixture = Fixture::new();
    let router = fixture.router();
    let models: Vec<Value> = (0..1200)
        .map(|index| {
            json!({
                "id": format!("provider/model-with-metadata-{index:04}"),
                "label": format!("Model With Metadata #{index:04}"),
                "origin": "remote",
                "observed_at": "2026-12-07T08:00:00Z",
                "reasoning": true,
                "reasoning_efforts": ["low", "medium", "high", "xhigh", "max"],
                "default_effort": "high",
                "service_tiers": ["default", "priority"],
                "fast_mode": true,
                "context_window": 256000,
                "max_output_tokens": 32768
            })
        })
        .collect();
    let body = json!({
        "command_id": "put-large-channel",
        "expected_version": "0",
        "name": "Large Relay",
        "preset_id": null,
        "provider_label": "Relay",
        "protocol": "anthropic-messages",
        "base_url": "https://relay.example/anthropic",
        "auth": "x-api-key",
        "key": { "op": "set", "value": "sk-large-channel-secret" },
        "default_model": "provider/model-with-metadata-0000",
        "models": models
    });
    assert!(
        body.to_string().len() > 200 * 1024,
        "test payload must exceed the global 128 KiB limit"
    );
    let (status, saved) = request(&router, "PUT", "/channels/large-relay", body).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["channel"]["models"].as_array().unwrap().len(), 1200);
    assert_eq!(
        saved["channel"]["models"][0]["reasoning_efforts"],
        json!(["low", "medium", "high", "xhigh", "max"])
    );
}
