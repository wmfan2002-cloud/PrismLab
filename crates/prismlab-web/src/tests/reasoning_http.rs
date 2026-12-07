//! Instance effort writes use durable versions; no Agent or native config is touched.
use super::*;

#[tokio::test]
async fn reasoning_http_preserves_omission_clears_null_and_replays_old_requests() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let path = format!("{PROJECT}/instances/reasoning");
    let create = json!({"command_id":"effort-create","expected_version":"0","label":"Effort","runtime":"codex","model":"synthetic-model","reasoning_effort":"high"});
    let (status, first) = request(&server, "PUT", &path, create.clone()).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["reasoning_effort"], "high");
    let legacy = json!({"command_id":"effort-legacy","expected_version":first["version"],"label":"Renamed","runtime":"codex","model":"second-model"});
    let (status, preserved) = request(&server, "PUT", &path, legacy.clone()).await;
    assert_eq!(status, StatusCode::OK, "{preserved}");
    assert_eq!(preserved["reasoning_effort"], "high");
    let clear = json!({"command_id":"effort-clear","expected_version":preserved["version"],"label":"Renamed","runtime":"codex","model":"second-model","reasoning_effort":null});
    let (status, cleared) = request(&server, "PUT", &path, clear.clone()).await;
    assert_eq!(status, StatusCode::OK, "{cleared}");
    assert_eq!(cleared["reasoning_effort"], Value::Null);
    let after = json!({"command_id":"effort-after","expected_version":cleared["version"],"label":"After clear","runtime":"codex","model":"second-model"});
    let (status, current) = request(&server, "PUT", &path, after).await;
    assert_eq!(status, StatusCode::OK, "{current}");
    let before = server.state.owned.lock().unwrap().state().unwrap();
    assert!(before.instances["reasoning"].reasoning_native_reset);
    assert!(before.instance_versions["reasoning"][&3].reasoning_native_reset);
    for original in [create, legacy, clear] {
        let (status, replayed) = request(&server, "PUT", &path, original).await;
        assert_eq!(status, StatusCode::OK, "{replayed}");
        assert_eq!(replayed, current);
    }
    assert_eq!(
        server.state.owned.lock().unwrap().state().unwrap().version,
        before.version
    );
    assert!(!fixture.root.join("private/native").exists());
    drop(server);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let state = server.state.owned.lock().unwrap().state().unwrap();
    assert!(state.instances["reasoning"].reasoning_native_reset);
    assert_eq!(
        state.instance_versions["reasoning"][&1]
            .reasoning_effort
            .as_deref(),
        Some("high")
    );
}

#[tokio::test]
async fn reasoning_http_rejects_unsupported_values_and_runtime_changes_inherit() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let path = format!("{PROJECT}/instances/reasoning");
    for (runtime, value) in [("claude", "none"), ("codex", "")] {
        assert_error(&server, "PUT", &path, json!({"command_id":"unsupported-effort","expected_version":"0","label":"Effort","runtime":runtime,"model":null,"reasoning_effort":value}), StatusCode::BAD_REQUEST, "unsupported_reasoning_effort").await;
    }
    let (status, saved) = request(&server, "PUT", &path, json!({"command_id":"codex-none","expected_version":"0","label":"Effort","runtime":"codex","model":null,"reasoning_effort":"none"})).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["reasoning_effort"], "none");
    let (status, switched) = request(&server, "PUT", &path, json!({"command_id":"claude-inherit","expected_version":saved["version"],"label":"Effort","runtime":"claude","model":null})).await;
    assert_eq!(status, StatusCode::OK, "{switched}");
    assert_eq!(switched["reasoning_effort"], Value::Null);
    assert!(
        !server
            .state
            .owned
            .lock()
            .unwrap()
            .state()
            .unwrap()
            .instances["reasoning"]
            .reasoning_native_reset
    );
}

#[tokio::test]
async fn claude_ultracode_accepts_third_party_model_and_respects_channel_metadata() {
    let fixture = Fixture::new();
    let mut config = fixture.config();
    config.agent_config_root = Some(fixture.root.join("agent-config"));
    let server = LocalServer::bind(config).await.unwrap();
    for _ in 0..100 {
        let (status, _) =
            request(&server, "GET", "/api/v1/agent-config/channels", Value::Null).await;
        if status == StatusCode::OK {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let claude_path = format!("{PROJECT}/instances/claude-relay");

    // 1. Third-party model not listed in native_models.items still allows Ultracode on modern Claude Code.
    let (status, saved) = request(
        &server,
        "PUT",
        &claude_path,
        json!({
            "command_id": "claude-ultracode-third-party",
            "expected_version": "0",
            "label": "Claude Relay",
            "runtime": "claude",
            "model": "auto/deepseek-v4.1-flash[1m]",
            "ultracode": true
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["ultracode"], true);

    // 2. Save an Anthropic channel declaring fast_offered on one model and reasoning_disabled on another.
    let (status, ch) = request(
        &server,
        "PUT",
        "/api/v1/agent-config/channels/relay-ant",
        json!({
            "command_id": "save-ant-channel",
            "expected_version": "0",
            "name": "Relay Anthropic",
            "preset_id": null,
            "provider_label": "Relay",
            "protocol": "anthropic-messages",
            "base_url": "https://relay.example/anthropic",
            "auth": "x-api-key",
            "key": { "op": "set", "value": "sk-relay-secret" },
            "default_model": "auto/deepseek-v4.1-flash[1m]",
            "models": [
                {
                    "id": "auto/deepseek-v4.1-flash[1m]",
                    "origin": "remote",
                    "reasoning": true,
                    "reasoning_efforts": ["low", "high", "max"],
                    "fast_offered": true
                },
                {
                    "id": "no-think-model",
                    "origin": "remote",
                    "reasoning_disabled": true
                }
            ]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ch}");

    // 3. fast_mode=true is accepted via ChannelModel fast_offered metadata.
    let (status, fast_saved) = request(
        &server,
        "PUT",
        &claude_path,
        json!({
            "command_id": "claude-fast-channel",
            "expected_version": saved["version"],
            "label": "Claude Relay",
            "runtime": "claude",
            "model": "auto/deepseek-v4.1-flash[1m]",
            "fast_mode": true,
            "ultracode": true
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{fast_saved}");
    assert_eq!(fast_saved["fast_mode"], true);
    assert_eq!(fast_saved["ultracode"], true);

    // 4. Explicitly reasoning_disabled model rejects ultracode=true with 422.
    assert_error(
        &server,
        "PUT",
        &claude_path,
        json!({
            "command_id": "claude-disabled-ultracode",
            "expected_version": fast_saved["version"],
            "label": "Claude Relay",
            "runtime": "claude",
            "model": "no-think-model",
            "ultracode": true
        }),
        StatusCode::UNPROCESSABLE_ENTITY,
        "unsupported_runtime_option",
    )
    .await;

    // 5. Codex channel declaring service_tiers=["priority"] unlocks priority tier without 422.
    let (status, codex_ch) = request(
        &server,
        "PUT",
        "/api/v1/agent-config/channels/relay-codex",
        json!({
            "command_id": "save-codex-channel",
            "expected_version": "0",
            "name": "Relay Codex",
            "preset_id": null,
            "provider_label": "Relay",
            "protocol": "openai-responses",
            "base_url": "https://relay.example/v1",
            "auth": "bearer",
            "key": { "op": "set", "value": "sk-codex-secret" },
            "default_model": "custom-fast-codex",
            "models": [
                {
                    "id": "custom-fast-codex",
                    "origin": "remote",
                    "service_tiers": ["priority"]
                }
            ]
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{codex_ch}");

    let codex_path = format!("{PROJECT}/instances/codex-relay");
    let (status, codex_saved) = request(
        &server,
        "PUT",
        &codex_path,
        json!({
            "command_id": "codex-priority-channel",
            "expected_version": "0",
            "label": "Codex Relay",
            "runtime": "codex",
            "model": "custom-fast-codex",
            "service_tier": "priority"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{codex_saved}");
    assert_eq!(codex_saved["service_tier"], "priority");
}
