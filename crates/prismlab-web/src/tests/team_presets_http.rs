use super::*;

use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use prismlab_collaboration::{
    AgentInstance, Availability, ChannelContext, ChannelFactory, CollaborationError, NativeChannel,
};
use prismlab_domain::ProjectId;
use prismlab_host::{
    WorkspaceLease,
    agent_config::{
        AclBackend, AgentConfigError, AgentConfigPaths, AgentConfigService, DiscoveryEnvironment,
        builtin_catalog,
    },
};
use std::path::PathBuf;
use tower::ServiceExt;

const PROJECT: &str = "preset-project";
const TEAM_PATH: &str = "/api/v1/projects/preset-project/team";
const PRESETS_PATH: &str = "/api/v1/agent-config/team-presets";

#[derive(Debug)]
struct FixtureAcl;

impl AclBackend for FixtureAcl {
    fn secure_private_directory(&self, _: &FilePath) -> Result<(), AgentConfigError> {
        Ok(())
    }

    fn copy_acl(&self, _: &FilePath, _: &FilePath) -> Result<(), AgentConfigError> {
        Ok(())
    }
}

struct FixtureFactory;

impl ChannelFactory for FixtureFactory {
    fn availability(&self, _: &AgentInstance) -> Availability {
        Availability {
            availability: "available",
            detail: None,
        }
    }

    fn start(&mut self, _: &ChannelContext) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        panic!("team preset operations must not start an Agent")
    }
}

struct Fixture {
    router: Router,
    projects: Arc<Projects>,
    root: PathBuf,
    _cleanup: FixtureRoot,
}

struct FixtureRoot(PathBuf);

impl Drop for FixtureRoot {
    fn drop(&mut self) {
        // This guard is the fixture's last field, after routers and owners.
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(fresh_id("prismlab-team-presets-").unwrap());
        for directory in ["workspace", "state", "native"] {
            fs::create_dir_all(root.join(directory)).unwrap();
        }
        let configuration = Arc::new(
            AgentConfigService::open_with_acl(
                AgentConfigPaths {
                    private_root: root.join("configuration"),
                    claude_settings: root.join("native/settings.json"),
                    codex_config: root.join("native/config.toml"),
                    forbidden_roots: vec![root.join("workspace"), root.join("state")],
                },
                Arc::new(FixtureAcl),
            )
            .unwrap(),
        );
        let context =
            agent_config::Context::configured(configuration, DiscoveryEnvironment::default(), None)
                .unwrap();
        let agents = Arc::new(
            AgentDirectory::with(builtin_catalog().unwrap(), DiscoveryEnvironment::default())
                .with_channels(context.applied_channels()),
        );
        let lease = WorkspaceLease::acquire(
            &root.join("workspace"),
            &root.join("state"),
            ProjectId::new(PROJECT).unwrap(),
        )
        .unwrap();
        let token = Arc::new("preset-fixture-token".to_owned());
        let owner = ProjectController::open(
            lease,
            "预设测试".into(),
            token.as_str().to_owned(),
            Box::new(FixtureFactory),
            "http://127.0.0.1:3847/api/bridge/v1".into(),
        )
        .unwrap();
        let state = AppState::new(owner, token.clone());
        let projects = Projects::new(
            state,
            token,
            "http://127.0.0.1:3847/api/bridge/v1".into(),
            agents,
        )
        .unwrap();
        // Match the server-level integration, including the conversation
        // wildcard: the explicit preset aliases must win over forwarding.
        let router = routes()
            .with_state(projects.clone())
            .merge(crate::projects::routes(projects.clone()));
        Self {
            router,
            projects,
            _cleanup: FixtureRoot(root.clone()),
            root,
        }
    }

    fn presets_path(&self) -> PathBuf {
        self.root.join("configuration").join(PRESETS_FILE)
    }

    fn default_owner(&self) -> AppState {
        self.projects.project(PROJECT).unwrap()
    }

    fn conversation(&self, name: &str) -> (String, AppState) {
        let identity = self
            .projects
            .registry
            .lock()
            .unwrap()
            .create_conversation(PROJECT, name, name)
            .unwrap();
        let owner = self
            .projects
            .open_conversation(PROJECT, &identity.conversation_id)
            .unwrap();
        let path = format!(
            "/api/v1/projects/{PROJECT}/conversations/{}/team",
            identity.conversation_id
        );
        (path, owner)
    }
}

async fn request(router: &Router, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes)
        .unwrap_or_else(|_| panic!("non-JSON response: {}", String::from_utf8_lossy(&bytes)));
    (status, value)
}

async fn ok(router: &Router, method: &str, path: &str, body: Value) -> Value {
    let (status, value) = request(router, method, path, body).await;
    assert_eq!(status, StatusCode::OK, "{method} {path}: {value}");
    value
}

fn input(name: &str, model: &str) -> Value {
    json!({
        "name": name,
        "description": "研究与实现",
        "coordinator_runtime": "codex",
        "coordinator_model": model,
        "control_mode": "fine",
        "parallel_limit": 3,
        "mode": "selected",
        "members": {
            "codex": {"enabled": true, "default_model": model, "role_description": "实现与实验"},
            "custom-runtime": {"enabled": false, "default_model": null, "role_description": null}
        }
    })
}

fn seed(state: &AppState, id: &str, runtime: &str, model: &str) {
    state
        .owned
        .lock()
        .unwrap()
        .put_instance(
            &format!("seed-{id}"),
            0,
            AgentInstance {
                instance_id: id.into(),
                version: 0,
                label: id.into(),
                runtime: AgentRuntime::parse(runtime).unwrap(),
                model: Some(model.into()),
                role_description: Some("初始分工".into()),
                reasoning_effort: None,
                service_tier: None,
                fast_mode: None,
                ultracode: None,
                reasoning_native_reset: false,
                profile: None,
            },
        )
        .unwrap();
}

fn preferences_bytes(state: &AppState) -> Vec<u8> {
    fs::read(
        state
            .owned
            .lock()
            .unwrap()
            .private_state()
            .join(agent_config::CONVERSATION_TEAM_PREFERENCES_FILE),
    )
    .unwrap()
}

fn instances_value(state: &AppState) -> Value {
    serde_json::to_value(state.owned.lock().unwrap().state().unwrap().instances).unwrap()
}

#[tokio::test]
async fn crud_default_switch_and_delete_are_persistent_and_independent_of_global_preferences() {
    let fixture = Fixture::new();
    let global_path = fixture.root.join("configuration/team-preferences.json");
    let global = br#"{"mode":"all_installed","members":{}}"#;
    fs::write(&global_path, global).unwrap();
    assert_eq!(
        ok(&fixture.router, "GET", PRESETS_PATH, Value::Null).await,
        json!({"default_preset_id": null, "items": []})
    );
    let first = ok(
        &fixture.router,
        "POST",
        PRESETS_PATH,
        input("  研究团队  ", "model-a"),
    )
    .await;
    let second = ok(
        &fixture.router,
        "POST",
        PRESETS_PATH,
        input("备选团队", "model-b"),
    )
    .await;
    assert_eq!(first["name"], "研究团队");
    assert_ne!(first["id"], second["id"]);
    assert!(first["created_at_ms"].as_u64().unwrap() > 0);
    assert_eq!(first["created_at_ms"], first["updated_at_ms"]);

    for selected in [
        first["id"].clone(),
        second["id"].clone(),
        Value::Null,
        first["id"].clone(),
    ] {
        assert_eq!(
            ok(
                &fixture.router,
                "PUT",
                &format!("{PRESETS_PATH}/default"),
                json!({"preset_id": selected})
            )
            .await["default_preset_id"],
            selected
        );
    }
    let first_path = format!("{PRESETS_PATH}/{}", first["id"].as_str().unwrap());
    let updated = ok(
        &fixture.router,
        "PUT",
        &first_path,
        input("修订团队", "model-c"),
    )
    .await;
    assert_eq!(updated["id"], first["id"]);
    assert_eq!(updated["created_at_ms"], first["created_at_ms"]);
    assert!(updated["updated_at_ms"].as_u64().unwrap() >= first["updated_at_ms"].as_u64().unwrap());
    let saved: Value = serde_json::from_slice(&fs::read(fixture.presets_path()).unwrap()).unwrap();
    assert_eq!(saved["version"], 1);
    assert_eq!(saved["items"], json!([updated, second]));

    let missing = request(
        &fixture.router,
        "PUT",
        &format!("{PRESETS_PATH}/default"),
        json!({"preset_id":"missing"}),
    )
    .await;
    assert_eq!(missing.0, StatusCode::NOT_FOUND);
    let removed = ok(
        &fixture.router,
        "DELETE",
        &format!("{PRESETS_PATH}/{}", second["id"].as_str().unwrap()),
        Value::Null,
    )
    .await;
    assert_eq!(removed["default_preset_id"], first["id"]);
    assert_eq!(
        ok(&fixture.router, "DELETE", &first_path, Value::Null).await,
        json!({"deleted": true, "id": first["id"], "default_preset_id": null})
    );
    assert_eq!(
        request(&fixture.router, "PUT", &first_path, input("missing", "m"))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(&fixture.router, "DELETE", &first_path, Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        ok(&fixture.router, "GET", PRESETS_PATH, Value::Null).await,
        json!({"default_preset_id":null,"items":[]})
    );
    assert_eq!(fs::read(global_path).unwrap(), global);
    assert!(
        !fs::read_dir(fixture.root.join("configuration"))
            .unwrap()
            .any(|entry| entry
                .unwrap()
                .path()
                .extension()
                .is_some_and(|extension| extension == "tmp"))
    );
}

#[tokio::test]
async fn applied_snapshots_isolate_both_conversations_the_preset_and_global_defaults() {
    let fixture = Fixture::new();
    let first = fixture.default_owner();
    let (second_path, second) = fixture.conversation("second");
    seed(&first, "auto-codex", "codex", "before");
    seed(&second, "auto-codex", "codex", "before");
    let global_path = fixture.root.join("configuration/team-preferences.json");
    let global = br#"{"mode":"selected","members":{"codex":{"enabled":true,"default_model":"global-model"}}}"#;
    fs::write(&global_path, global).unwrap();
    let preset = ok(
        &fixture.router,
        "POST",
        PRESETS_PATH,
        input("预设 A", "model-a"),
    )
    .await;
    let preset_bytes = fs::read(fixture.presets_path()).unwrap();
    let initial_mode = first.owned.lock().unwrap().state().unwrap().mode;
    for (path, command) in [
        (TEAM_PATH, "apply-first"),
        (second_path.as_str(), "apply-second"),
    ] {
        let applied = ok(
            &fixture.router,
            "POST",
            &format!("{path}/apply-preset"),
            json!({"command_id":command,"preset_id":preset["id"]}),
        )
        .await;
        assert_eq!(applied["applied_preset_id"], preset["id"]);
        assert_eq!(applied["applied_preset_name"], "预设 A");
        assert_eq!(applied["recommended_coordinator_instance_id"], "auto-codex");
        assert_eq!(applied["control_mode"], "fine");
        assert_eq!(applied["team"]["parallel_limit"], 3);
    }
    assert_eq!(
        first.owned.lock().unwrap().state().unwrap().mode,
        initial_mode
    );
    assert!(
        first
            .owned
            .lock()
            .unwrap()
            .state()
            .unwrap()
            .coordinator
            .is_none()
    );
    assert_eq!(instances_value(&first)["auto-codex"]["model"], "model-a");
    assert_eq!(instances_value(&second)["auto-codex"]["model"], "model-a");
    assert_eq!(preferences_bytes(&first), preferences_bytes(&second));
    {
        let mut owner = second.owned.lock().unwrap();
        let version = owner.state().unwrap().version;
        let mode = owner.state().unwrap().mode;
        owner
            .select_coordinator(
                "select-second",
                version,
                "auto-codex",
                vec!["auto-codex".into()],
                mode,
            )
            .unwrap();
    }
    let second_preferences = preferences_bytes(&second);
    let second_instances = instances_value(&second);
    let second_team = serde_json::to_value(second.owned.lock().unwrap().team().unwrap()).unwrap();
    assert_eq!(second_team["members"].as_array().unwrap().len(), 1);

    ok(&fixture.router, "PUT", &format!("{TEAM_PATH}/preferences"), json!({
        "scope":"custom",
        "preferences":{"mode":"selected","members":{"codex":{"enabled":true,"default_model":"conversation-model","role_description":"本对话分工"}}}
    })).await;
    {
        let mut owner = first.owned.lock().unwrap();
        let mut instance = owner.state().unwrap().instances["auto-codex"].clone();
        instance.model = Some("live-model".into());
        owner
            .put_instance("change-first-model", instance.version, instance)
            .unwrap();
    }
    assert_eq!(fs::read(fixture.presets_path()).unwrap(), preset_bytes);
    assert_eq!(
        ok(&fixture.router, "GET", PRESETS_PATH, Value::Null).await["items"],
        json!([preset])
    );
    assert_eq!(preferences_bytes(&second), second_preferences);
    assert_eq!(instances_value(&second), second_instances);
    assert_eq!(
        serde_json::to_value(second.owned.lock().unwrap().team().unwrap()).unwrap(),
        second_team
    );
    let first_preferences = preferences_bytes(&first);
    let first_instances = instances_value(&first);
    let first_team = serde_json::to_value(first.owned.lock().unwrap().team().unwrap()).unwrap();

    let preset_path = format!("{PRESETS_PATH}/{}", preset["id"].as_str().unwrap());
    ok(
        &fixture.router,
        "PUT",
        &preset_path,
        input("预设 A 修订", "later-preset-model"),
    )
    .await;
    assert_eq!(preferences_bytes(&first), first_preferences);
    assert_eq!(preferences_bytes(&second), second_preferences);
    assert_eq!(instances_value(&first), first_instances);
    assert_eq!(instances_value(&second), second_instances);
    assert_eq!(
        serde_json::to_value(first.owned.lock().unwrap().team().unwrap()).unwrap(),
        first_team
    );
    assert_eq!(
        serde_json::to_value(second.owned.lock().unwrap().team().unwrap()).unwrap(),
        second_team
    );
    assert_eq!(fs::read(&global_path).unwrap(), global);
    ok(&fixture.router, "DELETE", &preset_path, Value::Null).await;
    assert_eq!(preferences_bytes(&first), first_preferences);
    assert_eq!(preferences_bytes(&second), second_preferences);
    let saved_second = ok(
        &fixture.router,
        "POST",
        &format!("{second_path}/save-as-preset"),
        json!({"name":"第二个对话快照"}),
    )
    .await;
    assert_eq!(saved_second["members"]["codex"]["default_model"], "model-a");
    assert_eq!(saved_second["coordinator_runtime"], "codex");
}

#[tokio::test]
async fn save_as_reports_unrepresentable_same_runtime_members_without_losing_a_model() {
    let fixture = Fixture::new();
    let owner = fixture.default_owner();
    seed(&owner, "first", "custom-agent", "first-model");
    seed(&owner, "second", "custom-agent", "second-model");
    let (status, value) = request(
        &fixture.router,
        "POST",
        &format!("{TEAM_PATH}/save-as-preset"),
        json!({"name":"两个模型"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(value["error"]["code"], "team_preset_runtime_conflict");
    assert!(!fixture.presets_path().exists());
    assert_eq!(instances_value(&owner)["first"]["model"], "first-model");
    assert_eq!(instances_value(&owner)["second"]["model"], "second-model");
}

#[tokio::test]
async fn preset_application_and_save_as_do_not_read_global_preferences() {
    let fixture = Fixture::new();
    let owner = fixture.default_owner();
    seed(&owner, "auto-codex", "codex", "before");
    let global_path = fixture.root.join("configuration/team-preferences.json");
    fs::write(&global_path, b"unreadable legacy preferences").unwrap();
    let preset = ok(
        &fixture.router,
        "POST",
        PRESETS_PATH,
        input("独立预设", "preset-model"),
    )
    .await;
    ok(
        &fixture.router,
        "POST",
        &format!("{TEAM_PATH}/apply-preset"),
        json!({"command_id":"apply","preset_id":preset["id"]}),
    )
    .await;
    let saved = ok(
        &fixture.router,
        "POST",
        &format!("{TEAM_PATH}/save-as-preset"),
        json!({"name":"快照"}),
    )
    .await;
    assert_eq!(saved["members"]["codex"]["default_model"], "preset-model");
    assert_eq!(
        fs::read(global_path).unwrap(),
        b"unreadable legacy preferences"
    );
}

#[tokio::test]
async fn a_different_process_store_lock_returns_busy_without_overwriting() {
    let fixture = Fixture::new();
    let preset = ok(&fixture.router, "POST", PRESETS_PATH, input("原预设", "m")).await;
    let before = fs::read(fixture.presets_path()).unwrap();
    let lock = lock_store(&fixture.root.join("configuration")).unwrap();
    assert_eq!(
        request(
            &fixture.router,
            "PUT",
            &format!("{PRESETS_PATH}/{}", preset["id"].as_str().unwrap()),
            input("冲突修改", "m2")
        )
        .await
        .0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(fs::read(fixture.presets_path()).unwrap(), before);
    drop(lock);
    ok(
        &fixture.router,
        "PUT",
        &format!("{PRESETS_PATH}/{}", preset["id"].as_str().unwrap()),
        input("重试修改", "m2"),
    )
    .await;
}

#[tokio::test]
async fn save_as_uses_live_roster_models_roles_mode_and_limit_without_mutating_the_source() {
    let fixture = Fixture::new();
    let owner = fixture.default_owner();
    seed(&owner, "lead", "research-agent", "leader-model");
    seed(&owner, "worker", "implementation-agent", "live-model");
    seed(&owner, "unselected", "unselected-agent", "unused-model");
    {
        let mut state = owner.owned.lock().unwrap();
        let version = state.state().unwrap().version;
        state
            .select_coordinator(
                "select",
                version,
                "lead",
                vec!["worker".into()],
                ControlMode::Fine,
            )
            .unwrap();
        state.set_parallel_limit("parallel", Some(6)).unwrap();
        agent_config::write_team_preferences_in(
            state.private_state(),
            agent_config::CONVERSATION_TEAM_PREFERENCES_FILE,
            TeamPreferences::default(),
        )
        .unwrap();
    }
    let before = preferences_bytes(&owner);
    let before_state = serde_json::to_value(owner.owned.lock().unwrap().state().unwrap()).unwrap();
    let saved = ok(
        &fixture.router,
        "POST",
        &format!("{TEAM_PATH}/save-as-preset"),
        json!({"name":"  当前团队  ","description":"保存实时配置"}),
    )
    .await;
    assert_eq!(saved["name"], "当前团队");
    assert_eq!(saved["coordinator_runtime"], "research-agent");
    assert_eq!(saved["coordinator_model"], "leader-model");
    assert_eq!(saved["control_mode"], "fine");
    assert_eq!(saved["parallel_limit"], 6);
    assert_eq!(saved["mode"], "selected");
    assert_eq!(
        saved["members"]["implementation-agent"]["default_model"],
        "live-model"
    );
    assert_eq!(
        saved["members"]["implementation-agent"]["role_description"],
        "初始分工"
    );
    assert!(saved["members"].get("unselected-agent").is_none());
    assert_eq!(preferences_bytes(&owner), before);
    assert_eq!(
        serde_json::to_value(owner.owned.lock().unwrap().state().unwrap()).unwrap(),
        before_state
    );
    let second = ok(
        &fixture.router,
        "POST",
        &format!("{TEAM_PATH}/save-as-preset"),
        json!({"name":"另一份"}),
    )
    .await;
    assert_ne!(saved["id"], second["id"]);

    let mut preset_input = input("另一个主控", "model-z");
    preset_input["members"] = json!({});
    preset_input["coordinator_runtime"] = json!("implementation-agent");
    preset_input["parallel_limit"] = Value::Null;
    let preset = ok(&fixture.router, "POST", PRESETS_PATH, preset_input).await;
    let applied = ok(
        &fixture.router,
        "POST",
        &format!("{TEAM_PATH}/apply-preset"),
        json!({"command_id":"existing-coordinator","preset_id":preset["id"]}),
    )
    .await;
    assert_eq!(applied["recommended_coordinator_instance_id"], Value::Null);
    let retained = owner.owned.lock().unwrap().state().unwrap();
    assert_eq!(retained.coordinator.unwrap().instance_id, "lead");
    assert_eq!(retained.mode, ControlMode::Fine);
    assert_eq!(retained.parallel_limit, Some(6));
}

#[tokio::test]
async fn invalid_inputs_and_missing_presets_leave_storage_and_conversations_unchanged() {
    let fixture = Fixture::new();
    let valid = ok(
        &fixture.router,
        "POST",
        PRESETS_PATH,
        input("合法预设", "m"),
    )
    .await;
    let before = fs::read(fixture.presets_path()).unwrap();
    let mut invalid_inputs = Vec::new();
    for (key, value) in [
        ("name", json!("  ")),
        ("name", json!("字".repeat(81))),
        ("description", json!("字".repeat(401))),
        ("parallel_limit", json!(0)),
        ("parallel_limit", json!(33)),
        ("coordinator_runtime", json!("../codex")),
        ("members", json!({"Bad Runtime":{"enabled":true}})),
        ("unknown", json!(true)),
        ("members", json!({"codex":{"enabled":true,"unknown":true}})),
    ] {
        let mut body = input("无效", "m");
        body[key] = value;
        invalid_inputs.push(body);
    }
    for body in invalid_inputs {
        assert_eq!(
            request(&fixture.router, "POST", PRESETS_PATH, body).await.0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(fs::read(fixture.presets_path()).unwrap(), before);
    }
    for (body, expected) in [
        (
            json!({"command_id":"missing","preset_id":"missing"}),
            StatusCode::NOT_FOUND,
        ),
        (
            json!({"command_id":"unknown","preset_id":valid["id"],"extra":true}),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        assert_eq!(
            request(
                &fixture.router,
                "POST",
                &format!("{TEAM_PATH}/apply-preset"),
                body
            )
            .await
            .0,
            expected
        );
    }
    assert!(
        !fixture
            .default_owner()
            .owned
            .lock()
            .unwrap()
            .private_state()
            .join(agent_config::CONVERSATION_TEAM_PREFERENCES_FILE)
            .exists()
    );
    assert_eq!(fs::read(fixture.presets_path()).unwrap(), before);
    let mut custom_parallel = input("高并行预设", "m");
    custom_parallel["parallel_limit"] = json!(16);
    let created_custom = ok(&fixture.router, "POST", PRESETS_PATH, custom_parallel).await;
    assert_eq!(created_custom["parallel_limit"], 16);
    let applied_custom = ok(
        &fixture.router,
        "POST",
        &format!("{TEAM_PATH}/apply-preset"),
        json!({"command_id": "apply-custom-16", "preset_id": created_custom["id"]}),
    )
    .await;
    assert_eq!(applied_custom["team"]["parallel_limit"], 16);

    let mut boundary = input(&"字".repeat(80), "m");
    boundary["description"] = json!("字".repeat(400));
    boundary["parallel_limit"] = json!(32);
    let created_boundary = ok(&fixture.router, "POST", PRESETS_PATH, boundary).await;
    assert_eq!(created_boundary["parallel_limit"], 32);
}

#[tokio::test]
async fn count_and_byte_limits_reject_writes_without_replacing_the_file() {
    let fixture = Fixture::new();
    for index in 0..MAX_PRESETS {
        ok(
            &fixture.router,
            "POST",
            PRESETS_PATH,
            input(&format!("team-{index}"), "m"),
        )
        .await;
    }
    let before = fs::read(fixture.presets_path()).unwrap();
    assert_eq!(
        request(
            &fixture.router,
            "POST",
            PRESETS_PATH,
            input("overflow", "m")
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    assert_eq!(fs::read(fixture.presets_path()).unwrap(), before);
    let mut stored: TeamPresetsFile = serde_json::from_slice(&before).unwrap();
    for preset in &mut stored.items {
        preset.members = (0..24)
            .map(|index| {
                (
                    format!("runtime-{index}"),
                    TeamMemberPreference {
                        enabled: true,
                        default_model: Some("m".repeat(200)),
                        role_description: Some("r".repeat(500)),
                    },
                )
            })
            .collect();
    }
    assert_eq!(
        write_presets(&fixture.root.join("configuration"), &stored)
            .unwrap_err()
            .status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(fs::read(fixture.presets_path()).unwrap(), before);
}

#[tokio::test]
async fn corrupt_or_oversized_existing_storage_is_not_overwritten() {
    let fixture = Fixture::new();
    for bytes in [
        b"{".to_vec(),
        br#"{"version":2,"default_preset_id":null,"items":[]}"#.to_vec(),
        vec![b' '; MAX_BYTES + 1],
    ] {
        fs::write(fixture.presets_path(), &bytes).unwrap();
        assert_eq!(
            request(&fixture.router, "GET", PRESETS_PATH, Value::Null)
                .await
                .0,
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(
            request(&fixture.router, "POST", PRESETS_PATH, input("new", "m"))
                .await
                .0,
            StatusCode::INTERNAL_SERVER_ERROR
        );
        assert_eq!(fs::read(fixture.presets_path()).unwrap(), bytes);
    }
}

#[tokio::test]
async fn concurrent_creates_retain_every_preset() {
    let fixture = Fixture::new();
    let mut tasks = Vec::new();
    for index in 0..8 {
        let router = fixture.router.clone();
        tasks.push(tokio::spawn(async move {
            ok(
                &router,
                "POST",
                PRESETS_PATH,
                input(&format!("parallel-{index}"), "m"),
            )
            .await
        }));
    }
    let mut created = BTreeSet::new();
    for task in tasks {
        created.insert(task.await.unwrap()["id"].as_str().unwrap().to_owned());
    }
    let list = ok(&fixture.router, "GET", PRESETS_PATH, Value::Null).await;
    let listed: BTreeSet<_> = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(listed, created);
    assert_eq!(listed.len(), 8);
}
