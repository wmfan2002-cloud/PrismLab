//! Catalog (ACP) Agents over HTTP with the real Web factory: a copy of the
//! scripted `channel_fixture` stands in for a discovered Agent through an
//! injected discovery environment. No real CLI or model is involved.

use super::*;
use crate::agents::AgentDirectory;
use prismlab_host::agent_config::{AgentCatalog, builtin_catalog};

const PROJECT: &str = "/api/v1/projects/test-project";

fn fixture_program() -> PathBuf {
    std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples")
        .join(format!("channel_fixture{}", std::env::consts::EXE_SUFFIX))
}

/// Installs the scripted peer under Agent executable names and returns a
/// directory whose discovery sees only that private bin directory.
fn directory(fixture: &Fixture, names: &[&str]) -> AgentDirectory {
    scripted_directory(fixture, names, None)
}

fn scripted_directory(fixture: &Fixture, names: &[&str], behavior: Option<&str>) -> AgentDirectory {
    let bin = fixture.root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    for name in names {
        let executable = bin.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        // Reopening this fixture reuses its installed peer. Replacing an image
        // whose final Windows handle is still closing is neither needed nor safe.
        if !executable.exists() {
            fs::copy(fixture_program(), executable).unwrap();
        }
    }
    let mut catalog = builtin_catalog().unwrap();
    if let Some(behavior) = behavior {
        catalog
            .agents
            .iter_mut()
            .find(|entry| entry.id == "opencode")
            .unwrap()
            .control
            .as_mut()
            .unwrap()
            .command
            .push(behavior.into());
    }
    // A custom ACP entry without Lab tools or exact restoration.
    let mut custom = catalog.get("opencode").unwrap().clone();
    custom.id = "tools-less".into();
    custom.display_name = "Tools-less ACP".into();
    custom.executable_names = vec!["toolsless".into()];
    let control = custom.control.as_mut().unwrap();
    control.lab_tools = prismlab_host::agent_config::LabToolsStrategy::None;
    control.resume = prismlab_host::agent_config::ResumeStrategy::None;
    catalog.agents.push(custom);
    // A synthetic unverified pi-rpc entry for verifying blocked launch handling.
    let mut unverified_pi = catalog.get("pi").unwrap().clone();
    unverified_pi.id = "unverified-pi".into();
    unverified_pi.display_name = "Unverified Pi".into();
    unverified_pi.executable_names = vec!["unverified-pi".into()];
    unverified_pi.integration_status =
        prismlab_host::agent_config::IntegrationStatus::NotIntegrated;
    let pi_control = unverified_pi.control.as_mut().unwrap();
    pi_control.lab_tools = prismlab_host::agent_config::LabToolsStrategy::None;
    pi_control.bridge_conflicts = None;
    catalog.agents.push(unverified_pi);
    // A synthetic ACP entry with `model_resume = preserve` for model-binding tests.
    let mut preserved = catalog.get("gemini").unwrap().clone();
    preserved.id = "fast-agent".into();
    preserved.display_name = "fast-agent".into();
    preserved.executable_names = vec!["fast-agent".into()];
    let preserved_control = preserved.control.as_mut().unwrap();
    preserved_control.command = vec!["{exe}".into(), "acp".into(), "-x".into()];
    preserved_control.model_args = vec!["--model".into(), "{model}".into()];
    preserved_control.model_resume = Some(prismlab_host::agent_config::ResumeModelPolicy::Preserve);
    preserved_control.resume = prismlab_host::agent_config::ResumeStrategy::AcpLoad;
    preserved_control.lab_tools = prismlab_host::agent_config::LabToolsStrategy::AcpSessionMcp;
    preserved_control.auto_bypass.as_mut().unwrap().args = vec!["--no-permissions".into()];
    catalog.agents.push(preserved);
    AgentCatalog::from_json(&serde_json::to_string(&catalog).unwrap()).unwrap();
    AgentDirectory::with(
        catalog,
        DiscoveryEnvironment {
            path: vec![bin],
            home: Some(fixture.root.join("home")),
            ..DiscoveryEnvironment::default()
        },
    )
}

async fn put_instance(
    server: &LocalServer,
    id: &str,
    runtime: &str,
    model: Value,
) -> (StatusCode, Value) {
    request(
        server,
        "PUT",
        &format!("{PROJECT}/instances/{id}"),
        json!({"command_id":format!("put-{id}-{runtime}"),"expected_version":"0","label":id,"runtime":runtime,"model":model}),
    )
    .await
}

async fn version(server: &LocalServer) -> String {
    request(server, "GET", PROJECT, Value::Null).await.1["version"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Ticks the project until `done` holds for its snapshot (bounded).
async fn until(server: &LocalServer, done: impl Fn(&Value) -> bool) -> Value {
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        server.projects.tick();
        let snapshot = request(server, "GET", PROJECT, Value::Null).await.1;
        if done(&snapshot) {
            return snapshot;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out: {snapshot}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn recorded(fixture: &Fixture, name: &str) -> Option<Value> {
    fs::read_to_string(fixture.root.join("workspace").join(name))
        .ok()
        .map(|text| serde_json::from_str(&text).unwrap())
}

async fn bridge_catalog(server: &LocalServer, token: &str) -> Value {
    let response = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/bridge/v1")
                .header("host", server.address.to_string())
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    json!({"jsonrpc":"2.0","id":"catalog","method":"tools/list"}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap()
}

fn session_bridge_token(session: &Value) -> &str {
    session["mcpServers"][0]["env"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "PRISMLAB_BRIDGE_TOKEN")
        .unwrap()["value"]
        .as_str()
        .unwrap()
}

#[tokio::test]
async fn catalog_agents_are_listed_with_detection_launch_state_and_roles() {
    let fixture = Fixture::new();
    let server =
        LocalServer::bind_with_agents(fixture.config(), directory(&fixture, &["opencode"]))
            .await
            .unwrap();
    let (status, listing) = request(&server, "GET", "/api/v1/agent-runtimes", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let item = |id: &str| {
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["runtime"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(item("opencode")["detection"]["status"], "found");
    assert_eq!(item("opencode")["launch"]["state"], "launchable");
    assert_eq!(item("opencode")["launch"]["verified"], true);
    assert_eq!(item("opencode")["integration_status"], "integrated");
    assert_eq!(item("kimi")["detection"]["status"], "missing");
    assert_eq!(item("kimi")["launch"]["verified"], true);
    assert_eq!(item("kimi")["integration_status"], "integrated");
    assert_eq!(item("pi")["launch"]["state"], "launchable");
    assert_eq!(item("pi")["launch"]["verified"], true);
    assert_eq!(item("pi")["integration_status"], "integrated");
    assert_eq!(item("pi")["detection"]["status"], "missing");
    for (id, version, approval_status, approval_tested) in [
        ("opencode", "1.19.3", "unsupported", true),
        ("pi", "1.3.0", "unsupported", false),
        ("kimi", "2.2.0", "unknown", false),
    ] {
        let view = item(id);
        let capabilities = view["capabilities"].as_array().unwrap();
        for key in [
            "coordinator",
            "worker",
            "exact_resume",
            "structured_events",
            "lab_tool_injection",
        ] {
            let capability = capabilities
                .iter()
                .find(|capability| capability["key"] == key)
                .unwrap();
            assert_eq!(capability["status"], "supported", "{id}/{key}");
            assert_eq!(capability["verified"], true, "{id}/{key}");
            assert_eq!(capability["versions"], json!([version]), "{id}/{key}");
        }
        let approval = capabilities
            .iter()
            .find(|capability| capability["key"] == "pre_execution_approval")
            .unwrap();
        assert_eq!(approval["status"], approval_status, "{id}");
        assert_eq!(approval["verified"], approval_tested, "{id}");
        assert_eq!(view["modes"]["fine"], true);
        assert_eq!(view["modes"]["summary_only"], false);
    }
    assert_eq!(
        item("unverified-pi")["launch"]["code"],
        "catalog_pi_extension_unverified"
    );
    assert_eq!(item("tools-less")["custom"], true);
    assert_eq!(item("tools-less")["roles"], json!(["executor"]));
    // How Automatic mode avoids per-call prompts (2026-10-25 decision).
    for (id, state) in [
        ("claude", "native_bypass"),
        ("codex", "native_bypass"),
        ("opencode", "native_bypass"),
        ("gemini", "native_bypass"),
        ("kimi", "lab_approves_requests"),
        ("omp", "lab_approves_requests"),
        ("pi", "no_approval_requests"),
        ("unverified-pi", "unavailable"),
    ] {
        let approval = &item(id)["automatic_approval"];
        assert_eq!(approval["state"], state, "{id}");
        assert!(
            approval["label"]
                .as_str()
                .is_some_and(|label| !label.is_empty())
        );
    }
    // Unknown and unlaunchable choices are refused; protocol models are saved for startup confirmation.
    let (status, error) = put_instance(&server, "x", "no-such-agent", Value::Null).await;
    assert_eq!(
        (status, error["error"]["code"].clone()),
        (StatusCode::BAD_REQUEST, json!("invalid_request"))
    );
    let (status, error) = put_instance(&server, "x", "unverified-pi", Value::Null).await;
    assert_eq!(
        (status, error["error"]["code"].clone()),
        (
            StatusCode::CONFLICT,
            json!("catalog_pi_extension_unverified")
        )
    );
    let (status, created) =
        put_instance(&server, "protocol-model", "opencode", json!("some/model")).await;
    assert_eq!(
        (status, created["model"].clone()),
        (StatusCode::OK, json!("some/model"))
    );
    let (status, launch) = request(
        &server,
        "GET",
        &format!("{PROJECT}/instances/protocol-model/launch"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(launch["model"], "some/model");
    assert_eq!(launch["model_args"], json!([]));
    assert_eq!(launch["model_selection"], "session_config");
    assert_eq!(
        launch["model_selection"],
        item("opencode")["model_selection"]
    );
    let (status, _) = put_instance(&server, "x", "Bad Runtime", Value::Null).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, error) = put_instance(&server, "x", "gemini", json!("-flag")).await;
    assert_eq!(
        (status, error["error"]["code"].clone()),
        (StatusCode::BAD_REQUEST, json!("catalog_model_invalid"))
    );
    let (status, created) = put_instance(&server, "g", "gemini", json!("gemini-pro")).await;
    assert_eq!(
        (status, created["model"].clone()),
        (StatusCode::OK, json!("gemini-pro")),
        "{created}"
    );
    // A later model edit is checked against the same recipe; the runtime stays.
    let (status, created) = put_instance(&server, "o", "opencode", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let edit = |label: &str, model: Value| json!({"command_id":format!("edit-o-{label}-{model}"),"expected_version":created["version"],"label":label,"runtime":"opencode","model":model});
    let (status, error) = request(
        &server,
        "PUT",
        &format!("{PROJECT}/instances/o"),
        edit("o", json!("bad model")),
    )
    .await;
    assert_eq!(
        (status, error["error"]["code"].clone()),
        (StatusCode::BAD_REQUEST, json!("catalog_model_invalid"))
    );
    let (status, renamed) = request(
        &server,
        "PUT",
        &format!("{PROJECT}/instances/o"),
        edit("renamed", Value::Null),
    )
    .await;
    assert_eq!(
        (status, renamed["label"].clone()),
        (StatusCode::OK, json!("renamed")),
        "{renamed}"
    );
    // An executor-only Agent cannot be chosen as coordinator.
    let (status, created) = put_instance(&server, "helper", "tools-less", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["roles"], json!(["executor"]));
    assert_eq!(created["runtime_label"], "Tools-less ACP");
    // Its launch view does not claim a bridge it will not inject.
    let (status, view) = request(
        &server,
        "GET",
        &format!("{PROJECT}/instances/helper/launch"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["lab_tools"], "none");
    let notes = view["notes"].to_string();
    assert!(
        notes.contains("不注入 Lab 工具桥") && !notes.contains("mcpServers"),
        "{notes}"
    );
    let (status, error) = request(
        &server,
        "POST",
        &format!("{PROJECT}/coordinator"),
        json!({"command_id":"lead-helper","expected_version":version(&server).await,"instance_id":"helper","executor_ids":[],"mode":"automatic"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    assert_eq!(error["error"]["code"], "unsupported_capability");
}

#[tokio::test]
async fn a_saved_protocol_model_reaches_the_native_session_before_its_first_prompt() {
    let fixture = Fixture::new();
    let agents = scripted_directory(&fixture, &["opencode"], Some("select-model-delayed"));
    let server = LocalServer::bind_with_agents(fixture.config(), agents)
        .await
        .unwrap();
    let (status, created) = put_instance(&server, "lead", "opencode", json!("vendor/chosen")).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    confirm(&server, "lead", &created["version"]).await;
    assert!(recorded(&fixture, "acp-model.json").is_none());
    start_conversation(&server, "lead").await;
    until(&server, |snapshot| {
        snapshot["coordinator_process"]["state"] == "ready"
            && snapshot["coordinator_process"]["native_confirmed"] == true
    })
    .await;
    assert_eq!(
        recorded(&fixture, "acp-model.json"),
        Some(json!({"sessionId":"acp-session-1","configId":"llm","value":"vendor/chosen"}))
    );
    let methods = fs::read_to_string(fixture.root.join("workspace/acp-methods.log")).unwrap();
    let methods = methods.lines().collect::<Vec<_>>();
    let selected = methods
        .iter()
        .position(|method| *method == "session/set_config_option")
        .unwrap();
    let prompted = methods
        .iter()
        .position(|method| *method == "session/prompt")
        .unwrap();
    assert!(selected < prompted);
    server.state.owned.lock().unwrap().shutdown().unwrap();
}

#[tokio::test]
async fn dsh_launch_configures_the_session_and_restores_its_registered_identity() {
    let fixture = Fixture::new();
    let agents = || directory(&fixture, &["dsh"]);
    let server = LocalServer::bind_with_agents(fixture.config(), agents())
        .await
        .unwrap();
    let (status, created) = put_instance(&server, "lead", "dsh", json!("vendor/chosen")).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["roles"], json!(["coordinator", "executor"]));
    let launch = request(
        &server,
        "GET",
        &format!("{PROJECT}/instances/lead/launch"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(launch["resume"], "acp_resume");
    assert_eq!(launch["auto_bypass"]["adapter"], "dsh_permission");
    assert_eq!(launch["automatic_approval"]["state"], "native_bypass");
    assert_eq!(launch["model_selection"], "session_config");
    assert_eq!(launch["capabilities"]["fine"], true);
    let notes = launch["notes"].to_string();
    assert!(notes.contains("权限状态保存在该原生会话记录中"));
    assert!(notes.contains("不改写用户全局配置文件"));
    assert!(!notes.contains("只在本次启动的 Agent 进程中生效"));
    confirm(&server, "lead", &created["version"]).await;
    start_conversation(&server, "lead").await;
    until(&server, |snapshot| {
        snapshot["coordinator_process"]["state"] == "ready"
            && snapshot["coordinator_process"]["native_confirmed"] == true
    })
    .await;
    let initial = recorded(&fixture, "acp-session.json").unwrap();
    assert_eq!(initial["mcpServers"][0]["name"], "prismlab");
    let token = session_bridge_token(&initial);
    let tools = bridge_catalog(&server, token).await;
    assert!(
        tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "lab_dispatch")
    );
    assert_eq!(
        recorded(&fixture, "acp-model.json").unwrap()["value"],
        "vendor/chosen"
    );
    let started = recorded(&fixture, "dsh-launch.json").unwrap();
    let first_patch = PathBuf::from(started["args"][3].as_str().unwrap());
    assert!(first_patch.is_file());
    assert!(first_patch.with_extension("mjs").is_file());
    server.state.owned.lock().unwrap().shutdown().unwrap();
    assert!(!first_patch.exists());
    assert!(!first_patch.with_extension("mjs").exists());
    drop(server);

    let server = LocalServer::bind_with_agents(fixture.config(), agents())
        .await
        .unwrap();
    let (status, opened) = request(
        &server,
        "POST",
        &format!("{PROJECT}/open"),
        json!({"command_id":"reopen"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    until(&server, |snapshot| {
        snapshot["coordinator_process"]["state"] == "ready"
    })
    .await;
    let resumed = recorded(&fixture, "acp-resume.json").unwrap();
    assert_eq!(resumed["sessionId"], "acp-session-1");
    assert_eq!(resumed["cwd"], initial["cwd"]);
    assert_eq!(resumed["mcpServers"][0]["name"], "prismlab");
    let resumed_token = session_bridge_token(&resumed);
    assert_ne!(token, resumed_token);
    assert!(bridge_catalog(&server, resumed_token).await["result"]["tools"].is_array());
    assert!(!bridge_catalog(&server, token).await["result"]["tools"].is_array());
    assert!(recorded(&fixture, "acp-load.json").is_none());
    assert_eq!(
        recorded(&fixture, "acp-model.json").unwrap()["sessionId"],
        "acp-session-1"
    );
    let restored = recorded(&fixture, "dsh-launch.json").unwrap();
    let second_patch = PathBuf::from(restored["args"][3].as_str().unwrap());
    assert_ne!(first_patch, second_patch);
    let methods = fs::read_to_string(fixture.root.join("workspace/acp-methods.log")).unwrap();
    assert_eq!(
        methods
            .lines()
            .filter(|method| *method == "session/new")
            .count(),
        1
    );
    assert_eq!(
        methods
            .lines()
            .filter(|method| *method == "session/resume")
            .count(),
        1
    );
    server.state.owned.lock().unwrap().shutdown().unwrap();
    assert!(!second_patch.exists());
    assert!(!second_patch.with_extension("mjs").exists());
}

#[tokio::test]
async fn amp_bridge_confirms_mode_and_permissions_with_scoped_tools_and_no_implicit_recovery() {
    let fixture = Fixture::new();
    let agents = || directory(&fixture, &["amp-acp"]);
    let server = LocalServer::bind_with_agents(fixture.config(), agents())
        .await
        .unwrap();
    let (status, created) = put_instance(&server, "lead", "amp", json!("high")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(created["roles"], json!(["coordinator", "executor"]));
    let view = request(
        &server,
        "GET",
        &format!("{PROJECT}/instances/lead/launch"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(view["auto_bypass"]["adapter"], "amp_session");
    assert_eq!(view["model_selection"], "session_config");
    assert_eq!(view["resume"], "none");
    assert_eq!(view["exact_resume"], false);
    assert_eq!(view["launch"]["verified"], false);
    assert_eq!(view["capabilities"]["fine"], true);
    assert!(!view["notes"].to_string().contains("--patch"));
    confirm(&server, "lead", &created["version"]).await;
    start_conversation(&server, "lead").await;
    let messages = until_reply(&server, "Hello 1").await;
    let session = recorded(&fixture, "acp-session.json").unwrap();
    assert_eq!(session["mcpServers"][0]["name"], "prismlab");
    assert_eq!(session["mcpServers"][0]["env"], json!([]));
    let launched = recorded(&fixture, "amp-launch.json").unwrap();
    let token = launched["bridge_token"].as_str().unwrap();
    let tools = bridge_catalog(&server, token).await;
    assert!(
        tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "lab_dispatch")
    );
    let amp_env = recorded(&fixture, "amp-environment.json").unwrap();
    assert_eq!(amp_env["latest"], "");
    assert!(
        matches!(amp_env["transport"].as_str(), Some("cli" | "sdk")),
        "unexpected amp transport: {amp_env}"
    );
    assert_eq!(
        recorded(&fixture, "amp-permission.json").unwrap()["value"],
        "bypass"
    );
    assert_eq!(
        recorded(&fixture, "amp-amp-mode.json").unwrap()["value"],
        "high"
    );
    assert!(!messages.to_string().contains(token));
    assert!(!view.to_string().contains(token));
    server.state.owned.lock().unwrap().shutdown().unwrap();
    drop(server);
    let server = LocalServer::bind_with_agents(fixture.config(), agents())
        .await
        .unwrap();
    request(
        &server,
        "POST",
        &format!("{PROJECT}/open"),
        json!({"command_id":"open-amp-again"}),
    )
    .await;
    let snapshot = settle(&server).await;
    assert_ne!(snapshot["coordinator_process"]["state"], "ready");
    assert!(
        snapshot["recovery_items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["can_start_new"] == true)
    );
    let methods = fs::read_to_string(fixture.root.join("workspace/acp-methods.log")).unwrap();
    assert_eq!(
        methods
            .lines()
            .filter(|method| *method == "session/new")
            .count(),
        1
    );
    assert_eq!(
        methods
            .lines()
            .filter(|method| *method == "session/prompt")
            .count(),
        1
    );
    assert!(
        !methods
            .lines()
            .any(|method| matches!(method, "session/load" | "session/resume"))
    );
    server.state.owned.lock().unwrap().shutdown().unwrap();
}

#[tokio::test]
async fn amp_setup_failure_returns_to_the_conversation_without_delivering_the_queued_prompt() {
    let fixture = Fixture::new();
    fs::write(
        fixture.root.join("workspace/amp-fixture-behavior"),
        "amp-empty",
    )
    .unwrap();
    let server = LocalServer::bind_with_agents(fixture.config(), directory(&fixture, &["amp-acp"]))
        .await
        .unwrap();
    let (_, created) = put_instance(&server, "lead", "amp", json!("high")).await;
    confirm(&server, "lead", &created["version"]).await;
    start_conversation(&server, "lead").await;
    let snapshot = until(&server, |state| {
        state["coordinator_process"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("Amp 桥未确认"))
    })
    .await;
    assert_eq!(snapshot["coordinator_process"]["native_confirmed"], false);
    let messages = request(&server, "GET", &format!("{PROJECT}/messages"), Value::Null)
        .await
        .1;
    assert!(
        messages["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["author"] == "user" && message["delivery"] == "queued")
    );
    let methods = fs::read_to_string(fixture.root.join("workspace/acp-methods.log")).unwrap();
    assert!(!methods.lines().any(|method| method == "session/prompt"));
    server.state.owned.lock().unwrap().shutdown().unwrap();
}

#[tokio::test]
async fn fast_agent_preserves_registered_model_choices_and_blocks_changes_before_starting() {
    for chosen in [Value::Null, json!("provider/original")] {
        let fixture = Fixture::new();
        let agents = || directory(&fixture, &["fast-agent"]);
        let server = LocalServer::bind_with_agents(fixture.config(), agents())
            .await
            .unwrap();
        let (status, created) = put_instance(&server, "lead", "fast-agent", chosen.clone()).await;
        assert_eq!(status, StatusCode::OK, "{created}");
        assert_eq!(created["roles"], json!(["coordinator", "executor"]));
        let view = request(
            &server,
            "GET",
            &format!("{PROJECT}/instances/lead/launch"),
            Value::Null,
        )
        .await
        .1;
        assert_eq!(view["model_resume"], "preserve");
        assert_eq!(view["model_selection"], "arguments");
        assert_eq!(view["automatic_approval"]["state"], "native_bypass");
        confirm(&server, "lead", &created["version"]).await;
        start_conversation(&server, "lead").await;
        let first = until(&server, |state| {
            state["coordinator_process"]["state"] == "ready"
                && state["coordinator_process"]["native_confirmed"] == true
        })
        .await;
        let session = first["coordinator"]["session_id"].clone();
        let launch = recorded(&fixture, "fast-agent-launch.json").unwrap();
        assert_eq!(launch["model"], chosen);
        assert_eq!(launch["args"][0], "acp");
        assert_eq!(launch["args"][1], "-x");
        assert_eq!(launch["args"][2], "--no-permissions");
        let initial = recorded(&fixture, "acp-session.json").unwrap();
        assert!(
            bridge_catalog(&server, session_bridge_token(&initial)).await["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool["name"] == "lab_dispatch")
        );
        let registrations = files(&fixture.root.join("private"), &|name| {
            name.starts_with("acp-model-")
        });
        assert_eq!(registrations.len(), 1);
        let binding: Value =
            serde_json::from_str(&fs::read_to_string(&registrations[0]).unwrap()).unwrap();
        assert_eq!(binding["model"], chosen);
        assert_eq!(binding["lab_session"], session);
        assert_eq!(binding["native_session"], "acp-session-1");
        let observations = server
            .state
            .owned
            .lock()
            .unwrap()
            .conversation
            .attempt_observations(session.as_str().unwrap())
            .unwrap();
        assert!(
            observations
                .iter()
                .all(|item| item.observed_model.is_none())
        );
        server.state.owned.lock().unwrap().shutdown().unwrap();
        drop(server);

        let server = LocalServer::bind_with_agents(fixture.config(), agents())
            .await
            .unwrap();
        let (status, _) = request(
            &server,
            "POST",
            &format!("{PROJECT}/open"),
            json!({"command_id":"same-model-reopen"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        until(&server, |state| {
            state["coordinator_process"]["state"] == "ready"
        })
        .await;
        let loaded = recorded(&fixture, "acp-load.json").unwrap();
        assert_eq!(loaded["sessionId"], binding["native_session"]);
        assert_eq!(loaded["cwd"], initial["cwd"]);
        assert_ne!(
            session_bridge_token(&initial),
            session_bridge_token(&loaded)
        );
        assert!(
            bridge_catalog(&server, session_bridge_token(&loaded)).await["result"]["tools"]
                .is_array()
        );
        assert!(
            recorded(&fixture, "acp-model.json").is_none(),
            "CLI models never use the protocol setter"
        );
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(&registrations[0]).unwrap()).unwrap();
        assert_eq!(saved, binding);
        let instances = request(&server, "GET", &format!("{PROJECT}/instances"), Value::Null)
            .await
            .1;
        let instance = instances["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["instance_id"] == "lead")
            .unwrap();
        let (status, _) = request(&server, "PUT", &format!("{PROJECT}/instances/lead"), json!({"command_id":"change-model","expected_version":instance["version"],"label":"lead","runtime":"fast-agent","model":"provider/new"})).await;
        assert_eq!(status, StatusCode::OK);
        let methods = fs::read_to_string(fixture.root.join("workspace/acp-methods.log")).unwrap();
        let snapshot = request(&server, "GET", PROJECT, Value::Null).await.1;
        let pending = &snapshot["instance_restarts"][0]["pending"];
        assert!(
            pending["launch_blocked"]
                .as_str()
                .is_some_and(|text| text.contains("重启不能应用新模型")),
            "{snapshot}"
        );
        let (status, restarted) = request(&server, "POST", &format!("{PROJECT}/instances/lead/restart"), json!({"command_id":"try-model-restart","expected_instance_version":pending["instance_version"],"target_revision":pending["revision"],"when":"now"})).await;
        assert_eq!(status, StatusCode::OK, "{restarted}");
        assert_eq!(restarted["restart"]["state"], "blocked");
        let (status, _) = request(&server, "POST", &format!("{PROJECT}/control"), json!({"command_id":"stop-for-new-model","expected_version":version(&server).await,"action":"stop"})).await;
        assert_eq!(status, StatusCode::OK);
        let (status, blocked) = request(
            &server,
            "POST",
            &format!("{PROJECT}/open"),
            json!({"command_id":"changed-model-reopen"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{blocked}");
        let blocked = until(&server, |state| {
            state["coordinator_process"]["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("保留原模型") && reason.contains("交接材料"))
        })
        .await;
        assert_eq!(
            fs::read_to_string(fixture.root.join("workspace/acp-methods.log")).unwrap(),
            methods
        );
        assert_eq!(blocked["coordinator"]["session_id"], session);
        let recovery = blocked["recovery_items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["session_id"] == session)
            .unwrap();
        assert_eq!(recovery["can_resume"], false);
        assert_eq!(recovery["can_start_new"], true);
        let (status, handoff) = request(&server, "POST", &format!("{PROJECT}/session-recovery"), json!({"command_id":"new-model-handoff","expected_version":blocked["version"],"session_id":session,"action":"new_coordinator_session","process_stopped":true,"effects_checked":true,"reason":"Use the newly selected model with prior results preserved"})).await;
        assert_eq!(status, StatusCode::OK, "{handoff}");
        request(
            &server,
            "POST",
            &format!("{PROJECT}/open"),
            json!({"command_id":"open-new-model-session"}),
        )
        .await;
        let fresh = until(&server, |state| {
            state["coordinator_process"]["native_confirmed"] == true
                && state["coordinator_process"]["state"] == "ready"
        })
        .await;
        assert_ne!(fresh["coordinator"]["session_id"], session);
        assert_eq!(
            recorded(&fixture, "fast-agent-launch.json").unwrap()["model"],
            "provider/new"
        );
        assert_eq!(
            recorded(&fixture, "fast-agent-session.json").unwrap()["sessionId"],
            "acp-session-2"
        );
        assert_eq!(
            files(&fixture.root.join("private"), &|name| name
                .starts_with("acp-model-"))
            .len(),
            2
        );
        server.state.owned.lock().unwrap().shutdown().unwrap();
    }
}

#[tokio::test]
async fn a_catalog_coordinator_is_authorized_started_and_resumed_through_acp() {
    let fixture = Fixture::new();
    let agents = || directory(&fixture, &["opencode"]);
    let server = LocalServer::bind_with_agents(fixture.config(), agents())
        .await
        .unwrap();
    let (status, created) = put_instance(&server, "lead", "opencode", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["runtime"], "opencode");
    assert_eq!(created["runtime_label"], "OpenCode");
    assert_eq!(created["roles"], json!(["coordinator", "executor"]));
    assert_eq!(created["availability"], "available");
    let profile = request(
        &server,
        "GET",
        &format!("{PROJECT}/instances/lead/profile"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(profile["kind"], "catalog");
    assert_eq!(profile["configured"], true);
    assert_eq!(profile["capabilities"]["automatic"], true);
    assert_eq!(profile["capabilities"]["fine"], true);
    // The launch view names the discovered program and the recipe.
    let (status, view) = request(
        &server,
        "GET",
        &format!("{PROJECT}/instances/lead/launch"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["command"], json!(["{exe}", "acp"]));
    assert_eq!(view["lab_tools"], "acp_session_mcp");
    assert!(view["notes"].to_string().contains("mcpServers"), "{view}");
    // Automatic mode's catalog bypass is shown before it is confirmed.
    assert_eq!(view["auto_bypass"]["args"], json!([]));
    assert_eq!(
        view["auto_bypass"]["env"][0]["name"],
        "OPENCODE_CONFIG_CONTENT"
    );
    assert!(
        view["auto_bypass"]["env"][0]["value"]
            .as_str()
            .unwrap()
            .contains(r#""*":"allow""#)
    );
    assert_eq!(view["automatic_approval"]["state"], "native_bypass");
    assert!(view["notes"].to_string().contains("原生免审批"), "{view}");
    assert_eq!(view["resume"], "acp_load");
    // Local discovery fills the default launch profile, so the executable is
    // already authorized without a separate confirmation step.
    assert_eq!(view["authorization"]["current"], true);
    let executable = view["executables"][0]["executable"].clone();
    assert_eq!(view["executables"][0]["authorized"], true);
    let (status, error) = request(
        &server,
        "PUT",
        &format!("{PROJECT}/instances/lead/launch"),
        json!({"command_id":"confirm-other","expected_version":"1","executable":fixture.root.join("bin").join("other.exe")}),
    )
    .await;
    assert_eq!(
        (status, error["error"]["code"].clone()),
        (StatusCode::CONFLICT, json!("catalog_executable_changed"))
    );
    let (status, confirmed) = request(
        &server,
        "PUT",
        &format!("{PROJECT}/instances/lead/launch"),
        json!({"command_id":"confirm","expected_version":"1","executable":executable}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{confirmed}");
    assert_eq!(confirmed["availability"], "available");
    let view = request(
        &server,
        "GET",
        &format!("{PROJECT}/instances/lead/launch"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(view["authorization"]["current"], true);
    assert_eq!(view["executables"][0]["authorized"], true);
    // Nothing has run so far: choosing and confirming start no process.
    assert!(recorded(&fixture, "acp-initialize.json").is_none());
    start_conversation(&server, "lead").await;
    let snapshot = until(&server, |snapshot| {
        snapshot["coordinator_process"]["state"] == "ready"
            && snapshot["coordinator_process"]["native_confirmed"] == true
    })
    .await;
    let session = snapshot["coordinator"]["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    // The Lab bridge reached the ACP session; its token is not on argv.
    let new_session = recorded(&fixture, "acp-session.json").unwrap();
    assert_eq!(new_session["mcpServers"][0]["name"], "prismlab");
    assert_eq!(
        new_session["mcpServers"][0]["env"][1]["name"],
        "PRISMLAB_BRIDGE_TOKEN"
    );
    let messages = request(&server, "GET", &format!("{PROJECT}/messages"), Value::Null)
        .await
        .1;
    assert!(
        messages["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["author"] == "coordinator" && message["text"] == "Hello 1"),
        "{messages}"
    );
    let record = server
        .state
        .owned
        .lock()
        .unwrap()
        .application
        .session(&session)
        .unwrap();
    assert_eq!(record.intent.runtime, "opencode");
    assert_eq!(record.native_session_id.as_deref(), Some("acp-session-1"));
    // Reopening resumes exactly the registered native session.
    server.state.owned.lock().unwrap().shutdown().unwrap();
    drop(server);
    let server = LocalServer::bind_with_agents(fixture.config(), agents())
        .await
        .unwrap();
    let (status, opened) = request(
        &server,
        "POST",
        &format!("{PROJECT}/open"),
        json!({"command_id":"reopen"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    until(&server, |snapshot| {
        snapshot["coordinator_process"]["state"] == "ready"
    })
    .await;
    assert_eq!(
        recorded(&fixture, "acp-load.json").unwrap()["sessionId"],
        "acp-session-1"
    );
    server.state.owned.lock().unwrap().shutdown().unwrap();
}

#[tokio::test]
async fn fast_agent_missing_records_or_wrong_workspace_never_create_replacement_sessions() {
    for failure in ["missing", "wrong-cwd", "missing-binding"] {
        let fixture = Fixture::new();
        let agents = || directory(&fixture, &["fast-agent"]);
        let server = LocalServer::bind_with_agents(fixture.config(), agents())
            .await
            .unwrap();
        let (_, created) = put_instance(&server, "lead", "fast-agent", Value::Null).await;
        confirm(&server, "lead", &created["version"]).await;
        start_conversation(&server, "lead").await;
        until(&server, |state| {
            state["coordinator_process"]["state"] == "ready"
                && state["coordinator_process"]["native_confirmed"] == true
        })
        .await;
        close_server(server).await;
        let saved = fixture.root.join("workspace/fast-agent-session.json");
        match failure {
            "missing" => fs::remove_file(&saved).unwrap(),
            "wrong-cwd" => {
                let mut record: Value =
                    serde_json::from_str(&fs::read_to_string(&saved).unwrap()).unwrap();
                record["cwd"] = json!(fixture.root.join("other-workspace"));
                fs::write(&saved, record.to_string()).unwrap();
            }
            _ => fs::remove_file(
                files(&fixture.root.join("private"), &|name| {
                    name.starts_with("acp-model-")
                })
                .pop()
                .unwrap(),
            )
            .unwrap(),
        }
        let server = LocalServer::bind_with_agents(fixture.config(), agents())
            .await
            .unwrap();
        let (status, _) = request(
            &server,
            "POST",
            &format!("{PROJECT}/open"),
            json!({"command_id":"open-missing"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let expected_reason = if failure == "missing-binding" {
            "最初的模型选择"
        } else {
            "登记会话不存在"
        };
        let stopped = until(&server, |state| {
            matches!(
                state["coordinator_process"]["state"].as_str(),
                Some("needs_attention" | "not_started")
            ) && state["coordinator_process"]["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains(expected_reason))
        })
        .await;
        assert_eq!(stopped["coordinator_process"]["native_confirmed"], false);
        let session = stopped["coordinator"]["session_id"].clone();
        assert!(
            stopped["coordinator_process"]["reason"]
                .as_str()
                .unwrap()
                .contains(expected_reason),
            "{stopped}"
        );
        let methods = fs::read_to_string(fixture.root.join("workspace/acp-methods.log")).unwrap();
        assert_eq!(
            methods
                .lines()
                .filter(|method| *method == "session/new")
                .count(),
            1
        );
        assert_eq!(
            methods
                .lines()
                .filter(|method| *method == "session/prompt")
                .count(),
            1
        );
        assert_eq!(
            methods
                .lines()
                .filter(|method| *method == "session/load")
                .count(),
            usize::from(failure != "missing-binding")
        );
        close_server(server).await;
        // Silent reopen convergence (2026-11-24) clears the closed prior-owner
        // startup failure marker so reopening attempts exact restoration once
        // more (unless blocked locally by a missing model binding), while still
        // never creating a replacement session or replaying prompts.
        let server = LocalServer::bind_with_agents(fixture.config(), agents())
            .await
            .unwrap();
        let (_, _opened) = request(
            &server,
            "POST",
            &format!("{PROJECT}/open"),
            json!({"command_id":"open-failed-startup"}),
        )
        .await;
        let reopened = until(&server, |state| {
            state["recovery_items"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item["session_id"] == session))
        })
        .await;
        let item = reopened["recovery_items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["session_id"] == session)
            .unwrap();
        assert_eq!(item["can_start_new"], true, "{reopened}");
        assert!(
            item["reason"].as_str().unwrap().contains(expected_reason),
            "{reopened}"
        );
        let reopened_methods =
            fs::read_to_string(fixture.root.join("workspace/acp-methods.log")).unwrap();
        let expected_methods = if failure == "missing-binding" {
            methods.clone()
        } else {
            format!("{methods}initialize\nsession/load\n")
        };
        assert_eq!(reopened_methods, expected_methods);
        assert_eq!(
            reopened_methods
                .lines()
                .filter(|method| *method == "session/new")
                .count(),
            1
        );
        assert_eq!(
            reopened_methods
                .lines()
                .filter(|method| *method == "session/prompt")
                .count(),
            1
        );
        let action = if failure == "wrong-cwd" {
            let mut native: Value =
                serde_json::from_str(&fs::read_to_string(&saved).unwrap()).unwrap();
            native["cwd"] = recorded(&fixture, "acp-session.json").unwrap()["cwd"].clone();
            fs::write(&saved, native.to_string()).unwrap();
            assert_eq!(item["can_resume"], true);
            "resume_original"
        } else {
            "new_coordinator_session"
        };
        let (status, recovered) = request(&server, "POST", &format!("{PROJECT}/session-recovery"), json!({"command_id":"confirm-replacement","expected_version":reopened["version"],"session_id":session,"action":action,"process_stopped":true,"effects_checked":true,"reason":"Original records checked; continue through the selected recovery path"})).await;
        assert_eq!(status, StatusCode::OK, "{recovered}");
        request(
            &server,
            "POST",
            &format!("{PROJECT}/open"),
            json!({"command_id":"open-replacement"}),
        )
        .await;
        let ready = until(&server, |state| {
            state["coordinator_process"]["native_confirmed"] == true
        })
        .await;
        assert_eq!(
            ready["coordinator"]["session_id"] == session,
            failure == "wrong-cwd"
        );
        assert!(ready["recovery_items"].as_array().unwrap().is_empty());
        assert_eq!(
            recorded(&fixture, "fast-agent-session.json").unwrap()["sessionId"],
            if failure == "wrong-cwd" {
                "acp-session-1"
            } else {
                "acp-session-2"
            }
        );
        server.state.owned.lock().unwrap().shutdown().unwrap();
    }
}

#[tokio::test]
async fn antigravity_confirms_the_model_and_reinjects_tools_on_exact_restoration() {
    for selected in [Value::Null, json!("vendor/chosen")] {
        let fixture = Fixture::new();
        let agents = || directory(&fixture, &["agy"]);
        let server = LocalServer::bind_with_agents(fixture.config(), agents())
            .await
            .unwrap();
        let (status, created) =
            put_instance(&server, "lead", "antigravity", selected.clone()).await;
        assert_eq!(status, StatusCode::OK, "{created}");
        assert_eq!(created["roles"], json!(["coordinator", "executor"]));
        assert_eq!(created["availability"], "available");
        let (_, view) = request(
            &server,
            "GET",
            &format!("{PROJECT}/instances/lead/launch"),
            Value::Null,
        )
        .await;
        assert_eq!(view["command"], json!(["{exe}", "acp"]));
        assert_eq!(
            view["auto_bypass"]["args"],
            json!(["--dangerously-skip-permissions"])
        );
        assert_eq!(view["model_selection"], "session_config");
        assert_eq!(view["model_resume"], Value::Null);
        assert_eq!(view["lab_tools"], "acp_session_mcp");
        assert_eq!(view["resume"], "acp_load");
        assert!(
            view["executables"][0]["executable"]
                .as_str()
                .unwrap()
                .contains("agy")
        );
        confirm(&server, "lead", &created["version"]).await;
        assert!(recorded(&fixture, "antigravity-launch.json").is_none());
        start_conversation(&server, "lead").await;
        let first = until(&server, |state| {
            state["coordinator_process"]["state"] == "ready"
                && state["coordinator_process"]["native_confirmed"] == true
        })
        .await;
        let session = first["coordinator"]["session_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let initialize = recorded(&fixture, "acp-initialize.json").unwrap();
        assert_eq!(initialize["clientInfo"]["name"], "prismlab");
        assert!(initialize.get("_meta").is_none());
        let initial = recorded(&fixture, "acp-session.json").unwrap();
        assert!(initial.get("_meta").is_none());
        assert!(initial.get("additionalDirectories").is_none());
        assert_eq!(
            recorded(&fixture, "antigravity-launch.json").unwrap()["args"],
            json!(["acp", "--dangerously-skip-permissions"])
        );
        assert!(
            bridge_catalog(&server, session_bridge_token(&initial)).await["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool["name"] == "lab_dispatch")
        );
        let methods = fs::read_to_string(fixture.root.join("workspace/acp-methods.log")).unwrap();
        let methods: Vec<_> = methods.lines().collect();
        if selected.is_null() {
            assert!(!methods.contains(&"session/set_config_option"));
        } else {
            let model = methods
                .iter()
                .position(|method| *method == "session/set_config_option")
                .unwrap();
            assert!(
                model
                    < methods
                        .iter()
                        .position(|method| *method == "session/prompt")
                        .unwrap()
            );
        }
        close_server(server).await;
        let server = LocalServer::bind_with_agents(fixture.config(), agents())
            .await
            .unwrap();
        let (status, _) = request(
            &server,
            "POST",
            &format!("{PROJECT}/open"),
            json!({"command_id":"reopen-agy"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let restored = until(&server, |state| {
            state["coordinator_process"]["state"] == "ready"
        })
        .await;
        assert_eq!(restored["coordinator"]["session_id"], session);
        let loaded = recorded(&fixture, "acp-load.json").unwrap();
        assert_eq!(loaded["sessionId"], "acp-session-1");
        assert_eq!(loaded["cwd"], initial["cwd"]);
        assert!(loaded.get("_meta").is_none());
        assert!(loaded.get("additionalDirectories").is_none());
        assert_ne!(
            session_bridge_token(&loaded),
            session_bridge_token(&initial)
        );
        assert!(
            bridge_catalog(&server, session_bridge_token(&loaded)).await["result"]["tools"]
                .is_array()
        );
        let methods = fs::read_to_string(fixture.root.join("workspace/acp-methods.log")).unwrap();
        assert_eq!(
            recorded(&fixture, "acp-authenticate.json"),
            Some(json!({"methodId": "oauth-personal"}))
        );
        assert_eq!(
            methods
                .lines()
                .filter(|method| *method == "authenticate")
                .count(),
            2
        );
        assert_eq!(
            methods
                .lines()
                .filter(|method| *method == "session/new")
                .count(),
            1
        );
        assert_eq!(
            methods
                .lines()
                .filter(|method| *method == "session/load")
                .count(),
            1
        );
        assert_eq!(
            methods
                .lines()
                .filter(|method| *method == "session/set_config_option")
                .count(),
            if selected.is_null() { 0 } else { 2 }
        );
        let owner = server.state.owned.lock().unwrap();
        let observations = owner.conversation.attempt_observations(&session).unwrap();
        let expected = selected.as_str().unwrap_or("vendor/original");
        assert_eq!(
            observations.last().unwrap().observed_model.as_deref(),
            Some(expected)
        );
        assert_eq!(
            owner
                .application
                .session(&session)
                .unwrap()
                .native_session_id
                .as_deref(),
            Some("acp-session-1")
        );
        drop(owner);
        server.state.owned.lock().unwrap().shutdown().unwrap();
    }
}

#[tokio::test]
async fn antigravity_unsupported_entry_auth_model_and_restore_failures_stay_actionable() {
    for (behavior, restored, reason) in [
        ("legacy-cli", false, "agy acp --help"),
        ("antigravity-legacy", false, "1.5.1"),
        ("auth", false, "需要登录"),
        ("select-model-wrong", false, "未确认所选模型"),
        ("no-load", true, "未提供 ACP 登记会话加载入口"),
        ("load-not-found", true, "登记会话不存在"),
        ("load-wrong-id", true, "未能按登记身份恢复"),
    ] {
        let fixture = Fixture::new();
        let agents = || directory(&fixture, &["agy"]);
        let mut server = LocalServer::bind_with_agents(fixture.config(), agents())
            .await
            .unwrap();
        let (_, created) =
            put_instance(&server, "lead", "antigravity", json!("vendor/chosen")).await;
        confirm(&server, "lead", &created["version"]).await;
        let behavior_file = fixture.root.join("workspace/antigravity-fixture-behavior");
        if !restored {
            fs::write(&behavior_file, behavior).unwrap();
        }
        start_conversation(&server, "lead").await;
        if restored {
            until(&server, |state| {
                state["coordinator_process"]["state"] == "ready"
                    && state["coordinator_process"]["native_confirmed"] == true
            })
            .await;
            close_server(server).await;
            fs::write(&behavior_file, behavior).unwrap();
            server = LocalServer::bind_with_agents(fixture.config(), agents())
                .await
                .unwrap();
            request(
                &server,
                "POST",
                &format!("{PROJECT}/open"),
                json!({"command_id":"restore-agy-failure"}),
            )
            .await;
        }
        let failed = until(&server, |state| {
            state["coordinator_process"]["reason"]
                .as_str()
                .is_some_and(|message| message.contains(reason))
        })
        .await;
        assert_eq!(failed["coordinator_process"]["native_confirmed"], false);
        assert!(matches!(
            failed["coordinator_process"]["state"].as_str(),
            Some("needs_attention" | "not_started")
        ));
        let methods =
            fs::read_to_string(fixture.root.join("workspace/acp-methods.log")).unwrap_or_default();
        assert_eq!(
            methods
                .lines()
                .filter(|method| *method == "session/new")
                .count(),
            usize::from(!matches!(
                behavior,
                "legacy-cli" | "antigravity-legacy" | "auth"
            )),
            "{behavior}"
        );
        assert_eq!(
            methods
                .lines()
                .filter(|method| *method == "session/prompt")
                .count(),
            usize::from(restored),
            "{behavior}"
        );
        assert_eq!(
            methods
                .lines()
                .filter(|method| *method == "authenticate")
                .count(),
            if matches!(behavior, "legacy-cli" | "antigravity-legacy") {
                0
            } else if restored {
                2
            } else {
                1
            },
            "{behavior}"
        );
        assert!(!methods.lines().any(|method| method == "session/resume"));
        server.state.owned.lock().unwrap().shutdown().unwrap();
        let (_, closed) = request(&server, "GET", PROJECT, Value::Null).await;
        assert!(
            closed["recovery_items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["can_start_new"] == true),
            "{closed}"
        );
    }
}

#[tokio::test]
async fn an_unlisted_catalog_instance_stays_and_reports_why_it_cannot_start() {
    let fixture = Fixture::new();
    let server = LocalServer::bind_with_agents(fixture.config(), directory(&fixture, &[]))
        .await
        .unwrap();
    let (status, created) = put_instance(&server, "lost", "kimi", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(created["availability"], "missing");
    assert!(created["detail"].as_str().unwrap().contains("未在 PATH"));
    // The catalog no longer lists this id (e.g. a deleted custom entry).
    {
        let mut owner = server.state.owned.lock().unwrap();
        owner
            .conversation
            .decide("retire", None, &"retire", |state| {
                state.instances.get_mut("lost").unwrap().runtime =
                    prismlab_collaboration::AgentRuntime::parse("deleted-custom").unwrap();
                Ok(())
            })
            .unwrap();
    }
    let items = request(&server, "GET", &format!("{PROJECT}/instances"), Value::Null)
        .await
        .1;
    let lost = &items["items"][0];
    assert_eq!(lost["runtime"], "deleted-custom");
    assert_eq!(lost["availability"], "unsupported");
    assert!(
        lost["detail"]
            .as_str()
            .unwrap()
            .contains("不会改用其他运行时")
    );
    let launch = request(
        &server,
        "GET",
        &format!("{PROJECT}/instances/lost/launch"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(launch["launch"]["code"], "catalog_agent_missing");
    assert_eq!(launch["model_selection"], "none");
    let profile = request(
        &server,
        "GET",
        &format!("{PROJECT}/instances/lost/profile"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(profile["capabilities"]["automatic"], false);
    let (status, error) = request(
        &server,
        "PUT",
        &format!("{PROJECT}/instances/lost/launch"),
        json!({"command_id":"confirm","expected_version":"1","executable":"C:/x.exe"}),
    )
    .await;
    assert_eq!(
        (status, error["error"]["code"].clone()),
        (StatusCode::CONFLICT, json!("unknown_runtime"))
    );
    // A label edit keeps the unlisted runtime rather than rejecting the instance.
    let (status, edited) = request(
        &server,
        "PUT",
        &format!("{PROJECT}/instances/lost"),
        json!({"command_id":"rename","expected_version":"1","label":"renamed","runtime":"deleted-custom","model":null}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    assert_eq!(edited["label"], "renamed");
    // A native instance's launch view is not a catalog view.
    let (status, _) = put_instance(&server, "native", "codex", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = request(
        &server,
        "GET",
        &format!("{PROJECT}/instances/native/launch"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

/// Files below `root` whose name satisfies `keep`, recursively.
fn files(root: &std::path::Path, keep: &dyn Fn(&str) -> bool) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(root) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(files(&path, keep));
        } else if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(keep)
        {
            found.push(path);
        }
    }
    found
}

fn pi_commands(fixture: &Fixture) -> Vec<String> {
    fs::read_to_string(fixture.root.join("workspace").join("pi-commands.log"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

async fn until_reply(server: &LocalServer, expected_text: &str) -> Value {
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    loop {
        server.projects.tick();
        let messages = request(server, "GET", &format!("{PROJECT}/messages"), Value::Null)
            .await
            .1;
        if messages["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["author"] == "coordinator" && message["text"] == expected_text)
        {
            return messages;
        }
        assert!(std::time::Instant::now() < deadline, "no reply: {messages}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Confirms the discovered entry of a catalog instance.
async fn confirm(server: &LocalServer, id: &str, version: &Value) -> Value {
    let view = request(
        server,
        "GET",
        &format!("{PROJECT}/instances/{id}/launch"),
        Value::Null,
    )
    .await
    .1;
    let (status, confirmed) = request(
        server,
        "PUT",
        &format!("{PROJECT}/instances/{id}/launch"),
        json!({"command_id":format!("confirm-{id}"),"expected_version":version,"executable":view["executables"][0]["executable"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{confirmed}");
    confirmed
}

/// Posts an idempotent command and retries a transient optimistic conflict.
/// Background coordinator warmup may commit a session right after the
/// selection; a real client refreshes the snapshot and repeats the command.
pub(super) async fn post_versioned(server: &LocalServer, path: &str, mut body: Value) {
    for attempt in 0..40 {
        body["expected_version"] = json!(version(server).await);
        let (status, value) =
            request(server, "POST", &format!("{PROJECT}/{path}"), body.clone()).await;
        if status == StatusCode::OK {
            return;
        }
        assert_eq!(
            (status, value["error"]["code"].as_str()),
            (StatusCode::CONFLICT, Some("version_conflict")),
            "{path}: {value}"
        );
        assert!(attempt < 39, "{path}: {value}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Selects the coordinator, authorizes and sends the first message.
async fn start_conversation(server: &LocalServer, instance: &str) {
    let steps = [
        (
            "coordinator",
            json!({"command_id":"lead","instance_id":instance,"executor_ids":[],"mode":"automatic"}),
        ),
        (
            "authorize",
            json!({"command_id":"auth","allow_native_config":true,"allow_model_calls":true,"max_turns":5}),
        ),
        ("messages", json!({"command_id":"hello","text":"hello"})),
    ];
    for (path, body) in steps {
        post_versioned(server, path, body).await;
    }
}

/// Drains background restore/warmup tasks holding `Arc<Projects>` before
/// shutting down native channels so the workspace lease is released before a
/// test immediately rebinds the same fixture.
async fn close_server(server: LocalServer) {
    server.projects.drain_background_tasks().await;
    server.state.owned.lock().unwrap().shutdown().unwrap();
    drop(server);
}

async fn settle(server: &LocalServer) -> Value {
    for _ in 0..10 {
        server.projects.tick();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    request(server, "GET", PROJECT, Value::Null).await.1
}

/// Pi through the real Web factory: instance, launch confirmation, automatic
/// coordinator with a private extension, one reply, closure cleanup, and an
/// exact resume of the registered record after reopening. A lost record is
/// refused rather than replaced by a new session.
#[tokio::test]
async fn a_pi_coordinator_starts_with_a_private_extension_and_resumes_its_registered_record() {
    let fixture = Fixture::new();
    let agents = || directory(&fixture, &["pi"]);
    let server = LocalServer::bind_with_agents(fixture.config(), agents())
        .await
        .unwrap();
    let (status, created) = put_instance(&server, "lead", "pi", json!("provider/model-1")).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["runtime_label"], "Pi");
    assert_eq!(created["roles"], json!(["coordinator", "executor"]));
    assert_eq!(created["availability"], "available");
    let profile = request(
        &server,
        "GET",
        &format!("{PROJECT}/instances/lead/profile"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(profile["capabilities"]["automatic"], true);
    assert_eq!(profile["capabilities"]["fine"], true);
    assert_eq!(profile["capabilities"]["summary_only"], false);
    let view = request(
        &server,
        "GET",
        &format!("{PROJECT}/instances/lead/launch"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(
        view["command"],
        json!(["{exe}", "--mode", "rpc", "--session-id", "{session_id}"])
    );
    assert_eq!(view["model_args"], json!(["--model", "{model}"]));
    assert_eq!(view["model_selection"], "arguments");
    assert_eq!(view["lab_tools"], "pi_extension");
    assert_eq!(view["resume"], "session_id_arg");
    assert_eq!(view["exact_resume"], true);
    let notes = view["notes"].to_string();
    assert!(
        notes.contains("私有 Pi 扩展") && notes.contains(".pi/mcp.json"),
        "{notes}"
    );
    let confirmed = confirm(&server, "lead", &created["version"]).await;
    assert_eq!(confirmed["availability"], "available");
    assert!(pi_commands(&fixture).is_empty());
    start_conversation(&server, "lead").await;
    until(&server, |snapshot| {
        snapshot["coordinator_process"]["state"] == "ready"
            && snapshot["coordinator_process"]["native_confirmed"] == true
    })
    .await;
    let launched = recorded(&fixture, "pi-launch.json").unwrap();
    let args = launched["args"].as_array().unwrap().clone();
    assert_eq!(
        args[..3],
        [json!("--mode"), json!("rpc"), json!("--session-id")]
    );
    let native = args[3].as_str().unwrap().to_owned();
    assert_eq!(native.len(), 36);
    assert_eq!(args[4], "-e");
    assert_eq!(args[6..], [json!("--model"), json!("provider/model-1")]);
    let token = launched["bridge_token"].as_str().unwrap().to_owned();
    assert!(!token.is_empty());
    assert!(
        !args
            .iter()
            .any(|arg| arg.as_str().unwrap().contains(&token))
    );
    let text = launched["extension"].as_str().unwrap();
    assert!(text.contains("registerMcpServer(\"prismlab\"") && !text.contains(&token));
    let private = fixture.root.join("private");
    let extension =
        |private: &std::path::Path| files(private, &|name| name.starts_with("pi-extension-"));
    assert_eq!(extension(&private).len(), 1);
    // The record Pi reported is registered privately and never exposed.
    let registrations = files(&private, &|name| name == format!("{native}.json"));
    assert_eq!(registrations.len(), 1);
    let registration: Value =
        serde_json::from_str(&fs::read_to_string(&registrations[0]).unwrap()).unwrap();
    assert_eq!(registration["native_session"], native.as_str());
    let record = fixture
        .root
        .join("workspace")
        .join("pi-sessions")
        .join(format!("{native}.jsonl"));
    let messages = until_reply(&server, "Answer 1").await;
    // Pi writes the record lazily; it exists once the first prompt ran.
    assert_eq!(
        fs::canonicalize(registration["record"].as_str().unwrap()).unwrap(),
        fs::canonicalize(&record).unwrap()
    );
    let snapshot = request(&server, "GET", PROJECT, Value::Null).await.1;
    for public in [snapshot.to_string(), messages.to_string()] {
        assert!(!public.contains("pi-sessions") && !public.contains(&token));
    }
    let session = snapshot["coordinator"]["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let stored = server
        .state
        .owned
        .lock()
        .unwrap()
        .application
        .session(&session)
        .unwrap();
    assert_eq!(stored.intent.runtime, "pi");
    assert_eq!(stored.native_session_id.as_deref(), Some(native.as_str()));
    // Closing completes the shutdown and removes exactly that extension.
    server.state.owned.lock().unwrap().shutdown().unwrap();
    drop(server);
    assert!(extension(&private).is_empty());
    // Reopening resumes the same UUID with the registered record.
    let server = LocalServer::bind_with_agents(fixture.config(), agents())
        .await
        .unwrap();
    let (status, opened) = request(
        &server,
        "POST",
        &format!("{PROJECT}/open"),
        json!({"command_id":"reopen"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    until(&server, |snapshot| {
        snapshot["coordinator_process"]["state"] == "ready" && pi_commands(&fixture).len() >= 5
    })
    .await;
    let resumed = recorded(&fixture, "pi-launch.json").unwrap();
    assert_eq!(resumed["args"][3], native.as_str());
    assert_ne!(
        resumed["args"][5], args[5],
        "a new extension file per launch"
    );
    assert_eq!(
        pi_commands(&fixture),
        [
            "get_state",
            "get_commands",
            "prompt",
            "get_state",
            "get_commands"
        ]
    );
    server.state.owned.lock().unwrap().shutdown().unwrap();
    drop(server);
    assert!(extension(&private).is_empty());
    // A lost record: the resume is refused before any process starts.
    fs::remove_file(&record).unwrap();
    let server = LocalServer::bind_with_agents(fixture.config(), agents())
        .await
        .unwrap();
    let _ = request(
        &server,
        "POST",
        &format!("{PROJECT}/open"),
        json!({"command_id":"reopen-lost"}),
    )
    .await;
    let snapshot = settle(&server).await;
    assert_ne!(
        snapshot["coordinator_process"]["state"], "ready",
        "{snapshot}"
    );
    assert_eq!(pi_commands(&fixture).len(), 5);
    assert!(extension(&private).is_empty());
    server.state.owned.lock().unwrap().shutdown().unwrap();
}

/// A `prismlab` server in Pi's user-level mcp.json would override the Lab
/// bridge: the launch is refused and leaves no extension behind.
#[tokio::test]
async fn a_conflicting_pi_mcp_configuration_refuses_the_launch_without_leftovers() {
    let fixture = Fixture::new();
    let agent_dir = fixture.root.join("home").join(".pi").join("agent");
    fs::create_dir_all(&agent_dir).unwrap();
    fs::write(
        agent_dir.join("mcp.json"),
        br#"{"mcpServers":{"prismlab":{"command":"elsewhere"}}}"#,
    )
    .unwrap();
    let server = LocalServer::bind_with_agents(fixture.config(), directory(&fixture, &["pi"]))
        .await
        .unwrap();
    let (status, created) = put_instance(&server, "lead", "pi", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    confirm(&server, "lead", &created["version"]).await;
    // Authorize before selecting the coordinator so background warmup attempts
    // the Pi launch and reports the bridge conflict without a competing write.
    post_versioned(
        &server,
        "authorize",
        json!({"command_id":"auth","allow_native_config":true,"allow_model_calls":true,"max_turns":5}),
    )
    .await;
    post_versioned(
        &server,
        "coordinator",
        json!({"command_id":"lead","instance_id":"lead","executor_ids":[],"mode":"automatic"}),
    )
    .await;
    let snapshot = until(&server, |snapshot| {
        snapshot["coordinator_process"]["reason"]
            .as_str()
            .is_some_and(|message| {
                message.contains(prismlab_host::CatalogLaunchError::BridgeNameConflict.reason())
            })
    })
    .await;
    assert_eq!(
        snapshot["coordinator_process"]["state"], "not_started",
        "{snapshot}"
    );
    assert!(!snapshot.to_string().contains("elsewhere"));
    // Sending user input after the refusal still launches nothing and keeps
    // the unsent input queued without leaving a Pi extension behind.
    post_versioned(
        &server,
        "messages",
        json!({"command_id":"hello","text":"hello"}),
    )
    .await;
    let after = settle(&server).await;
    assert_ne!(after["coordinator_process"]["state"], "ready", "{after}");
    let messages = request(&server, "GET", &format!("{PROJECT}/messages"), Value::Null)
        .await
        .1;
    assert!(!messages.to_string().contains("elsewhere"));
    assert!(
        messages["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| { message["author"] == "user" && message["delivery"] == "queued" }),
        "unsent input must stay queued: {messages}"
    );
    assert!(pi_commands(&fixture).is_empty());
    assert!(recorded(&fixture, "pi-launch.json").is_none());
    let private = fixture.root.join("private");
    assert!(files(&private, &|name| name.starts_with("pi-extension-")).is_empty());
    server.state.owned.lock().unwrap().shutdown().unwrap();
}

#[tokio::test]
async fn opening_a_pi_with_a_bridge_conflict_shows_the_reason_before_any_prompt() {
    let fixture = Fixture::new();
    let config = fixture.root.join("home").join(".pi").join("agent");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("mcp.json"),
        br#"{"mcpServers":{"prismlab":{"disabled":true,"command":"elsewhere"}}}"#,
    )
    .unwrap();
    let server = LocalServer::bind_with_agents(fixture.config(), directory(&fixture, &["pi"]))
        .await
        .unwrap();
    let (status, created) = put_instance(&server, "lead", "pi", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    confirm(&server, "lead", &created["version"]).await;
    for (path, body) in [
        (
            "coordinator",
            json!({"command_id":"lead","instance_id":"lead","executor_ids":[],"mode":"automatic"}),
        ),
        (
            "authorize",
            json!({"command_id":"auth","allow_native_config":true,"allow_model_calls":true,"max_turns":5}),
        ),
    ] {
        post_versioned(&server, path, body).await;
    }
    let (status, opened) = request(
        &server,
        "POST",
        &format!("{PROJECT}/open"),
        json!({"command_id":"open-conflict"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    let opened = until(&server, |state| {
        state["coordinator_process"]["reason"]
            .as_str()
            .is_some_and(|message| {
                message.contains(prismlab_host::CatalogLaunchError::BridgeNameConflict.reason())
            })
    })
    .await;
    assert_eq!(opened["coordinator_process"]["state"], "not_started");
    assert!(!opened.to_string().contains("elsewhere"));
    assert!(pi_commands(&fixture).is_empty());
    let messages = request(&server, "GET", &format!("{PROJECT}/messages"), Value::Null)
        .await
        .1;
    assert!(
        !messages["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["author"] == "user")
    );
    server.state.owned.lock().unwrap().shutdown().unwrap();
}

#[tokio::test]
async fn instances_and_team_expose_concrete_configured_model_when_instance_model_is_null() {
    let fixture = Fixture::new();
    let pi_agent_dir = fixture.root.join("home").join(".pi").join("agent");
    fs::create_dir_all(&pi_agent_dir).unwrap();
    fs::write(
        pi_agent_dir.join("settings.json"),
        r#"{"defaultProvider":"openai","defaultModel":"gpt-5.4-mini"}"#,
    )
    .unwrap();
    let server = LocalServer::bind_with_agents(fixture.config(), directory(&fixture, &["pi"]))
        .await
        .unwrap();
    let (status, created) = put_instance(&server, "lead", "pi", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["model"], Value::Null);
    assert_eq!(created["configured_model"], "openai/gpt-5.4-mini");

    let confirmed = confirm(&server, "lead", &created["version"]).await;
    assert_eq!(confirmed["configured_model"], "openai/gpt-5.4-mini");

    let (status, team) = request(&server, "GET", &format!("{PROJECT}/team"), Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{team}");
    let members = team["members"].as_array().unwrap();
    let lead = members
        .iter()
        .find(|member| member["instance_id"] == "lead")
        .expect("lead in team");
    assert_eq!(lead["configured_model"], "openai/gpt-5.4-mini");

    let (status, instances) =
        request(&server, "GET", &format!("{PROJECT}/instances"), Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{instances}");
    let listed = instances["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["instance_id"] == "lead")
        .unwrap();
    assert_eq!(listed, &confirmed);
    let (status, overview) = request(
        &server,
        "GET",
        &format!("{PROJECT}/team-overview"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{overview}");
    let member = overview["items"][0]["detail"]["collaborators"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["instance_id"] == "lead")
        .unwrap();
    assert_eq!(member["configured_model"], "openai/gpt-5.4-mini");
    let mut fields = member
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect::<Vec<_>>();
    fields.sort_unstable();
    assert_eq!(
        fields,
        [
            "configured_model",
            "instance_id",
            "label",
            "model",
            "runtime",
            "runtime_label",
            "version"
        ]
    );
    let scans = server.projects.agents.read_cache_scan_counts();
    fs::write(
        pi_agent_dir.join("settings.json"),
        r#"{"defaultProvider":"openai","defaultModel":"changed-model"}"#,
    )
    .unwrap();
    for _ in 0..3 {
        assert_eq!(
            request(&server, "GET", &format!("{PROJECT}/instances"), Value::Null)
                .await
                .1,
            instances
        );
        assert_eq!(
            request(
                &server,
                "GET",
                &format!("{PROJECT}/team-overview"),
                Value::Null
            )
            .await
            .1,
            overview
        );
    }
    assert_eq!(server.projects.agents.read_cache_scan_counts(), scans);
    server.projects.agents.invalidate_runtimes_cache();
    let refreshed = request(&server, "GET", &format!("{PROJECT}/instances"), Value::Null)
        .await
        .1;
    assert_eq!(
        refreshed["items"][0]["configured_model"],
        "openai/changed-model"
    );
    let refreshed = request(
        &server,
        "GET",
        &format!("{PROJECT}/team-overview"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(
        refreshed["items"][0]["detail"]["collaborators"][0]["configured_model"],
        "openai/changed-model"
    );
    server.state.owned.lock().unwrap().shutdown().unwrap();
}

#[path = "catalog_pi_recovery.rs"]
mod pi_recovery;
