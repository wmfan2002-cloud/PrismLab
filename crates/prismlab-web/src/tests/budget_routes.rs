use super::*;

#[tokio::test]
async fn report_budget_authorization_is_optional_exact_and_persistent() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    change_lab(&server, "paused", |state| {
        state.control = prismlab_collaboration::LabControl::Paused
    });
    let first = request(&server, "GET", PROJECT, Value::Null).await.1;
    assert_eq!(first["reported_budget"]["reported_tokens"], "0");
    assert_eq!(first["reported_budget"]["unknown_token_turns"], 0);
    let path = format!("{PROJECT}/authorize");
    let limits = json!({"tokens":"9007199254740993","cost_usd":"0.100000001","allow_unpriced":false,"count_estimates":false});
    let body = json!({"command_id":"limits","expected_version":first["version"],"allow_native_config":true,"allow_model_calls":true,"max_turns":10,"reported_budget":limits});
    let (status, configured) = request(&server, "POST", &path, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{configured}");
    assert_eq!(configured["status"], "paused");
    assert_eq!(configured["authorization"]["reported_budget"], limits);
    assert_eq!(request(&server, "POST", &path, body).await.1, configured);
    let legacy = json!({"command_id":"legacy","expected_version":configured["version"],"allow_native_config":true,"allow_model_calls":true,"max_turns":20});
    let updated = request(&server, "POST", &path, legacy.clone()).await.1;
    assert_eq!(updated["authorization"]["reported_budget"], limits);
    assert_eq!(request(&server, "POST", &path, legacy).await.1, updated);
    assert_error(&server, "POST", &path, json!({"command_id":"zero","expected_version":updated["version"],"allow_native_config":true,"allow_model_calls":true,"max_turns":20,"reported_budget":{"tokens":"0"}}), StatusCode::BAD_REQUEST, "invalid_request").await;
    drop(server);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let saved = request(&server, "GET", PROJECT, Value::Null).await.1;
    assert_eq!(saved["authorization"]["reported_budget"], limits);
    let partial_body = json!({"command_id":"partial","expected_version":saved["version"],"allow_native_config":true,"allow_model_calls":true,"max_turns":20,"reported_budget":{"tokens":"100"}});
    let partial = request(&server, "POST", &path, partial_body.clone())
        .await
        .1;
    assert_eq!(
        partial["authorization"]["reported_budget"],
        json!({"tokens":"100","cost_usd":"0.100000001","allow_unpriced":false,"count_estimates":false})
    );
    assert_eq!(
        request(&server, "POST", &path, partial_body).await.1,
        partial
    );
    let cleared = request(&server, "POST", &path, json!({"command_id":"clear","expected_version":partial["version"],"allow_native_config":true,"allow_model_calls":true,"max_turns":20,"reported_budget":{"tokens":null,"cost_usd":null}})).await.1;
    assert_eq!(
        cleared["authorization"]["reported_budget"],
        json!({"tokens":null,"cost_usd":null,"allow_unpriced":false,"count_estimates":false})
    );
    assert_eq!(cleared["status"], "paused");
}

#[tokio::test]
async fn unpriced_cost_choice_is_explicit_replayable_and_preserved_by_old_requests() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    change_lab(&server, "paused", |state| {
        state.control = prismlab_collaboration::LabControl::Paused
    });
    let path = format!("{PROJECT}/authorize");
    let before = request(&server, "GET", PROJECT, Value::Null).await.1;
    let body = json!({"command_id":"allow-unpriced","expected_version":before["version"],
        "allow_native_config":true,"allow_model_calls":true,"max_turns":10,
        "reported_budget":{"cost_usd":"1","allow_unpriced":true}});
    let (status, allowed) = request(&server, "POST", &path, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{allowed}");
    assert_eq!(allowed["reported_budget"]["limits"]["allow_unpriced"], true);
    assert_eq!(allowed["status"], "paused");
    assert_eq!(request(&server, "POST", &path, body).await.1, allowed);
    let legacy = json!({"command_id":"legacy-keep","expected_version":allowed["version"],
        "allow_native_config":true,"allow_model_calls":true,"max_turns":11,
        "reported_budget":{"tokens":"100"}});
    let preserved = request(&server, "POST", &path, legacy).await.1;
    assert_eq!(
        preserved["reported_budget"]["limits"]["allow_unpriced"],
        true
    );
    assert_eq!(preserved["status"], "paused");
    drop(server);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let saved = request(&server, "GET", PROJECT, Value::Null).await.1;
    assert_eq!(saved["reported_budget"]["limits"]["allow_unpriced"], true);
    let denied = request(
        &server,
        "POST",
        &path,
        json!({"command_id":"deny-unpriced",
        "expected_version":saved["version"],"allow_native_config":true,
        "allow_model_calls":true,"max_turns":11,"reported_budget":{"allow_unpriced":false}}),
    )
    .await
    .1;
    assert_eq!(denied["reported_budget"]["limits"]["allow_unpriced"], false);
    assert_eq!(denied["reported_budget"]["limits"]["cost_usd"], "1");
    assert_eq!(denied["reported_budget"]["limits"]["tokens"], "100");
}
