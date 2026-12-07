//! Actual factory + engine recovery of a Pi process that never ran a prompt.
use super::*;

#[tokio::test]
async fn a_zero_turn_pi_keeps_its_lab_identity_through_restart_and_cold_reopen() {
    let fixture = Fixture::new();
    let agents = || directory(&fixture, &["pi"]);
    let server = LocalServer::bind_with_agents(fixture.config(), agents())
        .await
        .unwrap();
    let (status, created) = put_instance(&server, "lead", "pi", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let confirmed = confirm(&server, "lead", &created["version"]).await;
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
        super::post_versioned(&server, path, body).await;
    }
    let (status, opened) = request(
        &server,
        "POST",
        &format!("{PROJECT}/open"),
        json!({"command_id":"first-open"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    let ready = until(&server, |snapshot| {
        snapshot["coordinator_process"]["state"] == "ready"
            && snapshot["coordinator_process"]["native_confirmed"] == true
            && pi_commands(&fixture).len() >= 2
    })
    .await;
    let lab_session = ready["coordinator"]["session_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let native = recorded(&fixture, "pi-launch.json").unwrap()["args"][3]
        .as_str()
        .unwrap()
        .to_owned();
    let registrations = files(&fixture.root.join("private"), &|name| {
        name == format!("{native}.json")
    });
    assert_eq!(registrations.len(), 1);
    let read = || serde_json::from_slice::<Value>(&fs::read(&registrations[0]).unwrap()).unwrap();
    assert_eq!(read()["format"], 2);
    assert_eq!(read()["prompt_attempted"], false);
    assert_eq!(read()["lab_session"], lab_session);
    let native_record = PathBuf::from(read()["record"].as_str().unwrap());
    assert!(!native_record.exists());
    let first_attempt = server
        .state
        .owned
        .lock()
        .unwrap()
        .application
        .session(&lab_session)
        .unwrap()
        .current_attempt()
        .id
        .clone();
    // Model edit through the existing instance route opens a real restart intent.
    let (status, edited) = request(&server, "PUT", &format!("{PROJECT}/instances/lead"),
        json!({"command_id":"edit-model","expected_version":confirmed["version"],"label":"lead","runtime":"pi","model":"synthetic-new"})).await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    let snapshot = request(&server, "GET", PROJECT, Value::Null).await.1;
    let pending = &snapshot["instance_restarts"][0]["pending"];
    let (status, restarting) = request(&server, "POST", &format!("{PROJECT}/instances/lead/restart"),
        json!({"command_id":"restart-empty","expected_instance_version":pending["instance_version"],"target_revision":pending["revision"],"when":"now"})).await;
    assert_eq!(status, StatusCode::OK, "{restarting}");
    until(&server, |snapshot| {
        snapshot["coordinator_process"]["state"] == "ready"
            && snapshot["instance_restarts"] == json!([])
            && pi_commands(&fixture).len() >= 4
    })
    .await;
    assert_eq!(
        pi_commands(&fixture),
        ["get_state", "get_commands", "get_state", "get_commands"]
    );
    assert_eq!(
        recorded(&fixture, "pi-launch.json").unwrap()["args"][3],
        native
    );
    let session = server
        .state
        .owned
        .lock()
        .unwrap()
        .application
        .session(&lab_session)
        .unwrap();
    assert_ne!(session.current_attempt().id, first_attempt);
    assert_eq!(session.native_session_id.as_deref(), Some(native.as_str()));
    assert_eq!(read()["prompt_attempted"], false);
    server.state.owned.lock().unwrap().shutdown().unwrap();
    drop(server);
    let server = LocalServer::bind_with_agents(fixture.config(), agents())
        .await
        .unwrap();
    let (status, reopened) = request(
        &server,
        "POST",
        &format!("{PROJECT}/open"),
        json!({"command_id":"cold-open"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reopened}");
    let ready = until(&server, |snapshot| {
        snapshot["coordinator_process"]["state"] == "ready"
            && snapshot["coordinator_process"]["native_confirmed"] == true
            && pi_commands(&fixture).len() >= 6
    })
    .await;
    assert_eq!(ready["coordinator"]["session_id"], lab_session);
    assert_eq!(
        pi_commands(&fixture),
        [
            "get_state",
            "get_commands",
            "get_state",
            "get_commands",
            "get_state",
            "get_commands"
        ]
    );
    assert_eq!(
        recorded(&fixture, "pi-launch.json").unwrap()["args"][3],
        native
    );
    assert_eq!(read()["prompt_attempted"], false);
    assert!(!native_record.exists());
    server.state.owned.lock().unwrap().shutdown().unwrap();
}
