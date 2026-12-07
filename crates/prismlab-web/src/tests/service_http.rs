use super::*;
use prismlab_collaboration::{
    ChatMessage, LabControl, MessageAuthor, MessageDelivery, MessageKind,
};

async fn service(server: &LocalServer) -> Value {
    let (status, value) = request(server, "GET", "/api/v1/service", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    value
}
fn shutdown_request(preview: &Value, id: &str) -> Value {
    json!({"command_id":id,"service_id":preview["service_id"],"expected_version":preview["version"],"project_ids":preview["projects"].as_array().unwrap().iter().map(|p|p["project_id"].clone()).collect::<Vec<_>>()})
}
async fn settled(server: &LocalServer) -> Value {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let state = service(server).await;
            if state["phase"] != "stopping" {
                return state;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap()
}
async fn open_second(server: &LocalServer, fixture: &Fixture) -> String {
    let workspace = fixture.root.join("second-workspace");
    fs::create_dir(&workspace).unwrap();
    let (status, registered) = request(
        server,
        "POST",
        "/api/v1/projects",
        json!({"command_id":"register-second","workspace":workspace,"name":"second"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{registered}");
    let id = registered["project_id"].as_str().unwrap().to_owned();
    assert_eq!(
        request(
            server,
            "POST",
            &format!("/api/v1/projects/{id}/open"),
            json!({"command_id":"open-second"})
        )
        .await
        .0,
        StatusCode::OK
    );
    id
}
fn feedback(id: &str) -> ChatMessage {
    ChatMessage {
        id: id.into(),
        sequence: 0,
        author: MessageAuthor::Lab,
        instance_id: None,
        task_id: None,
        run_id: None,
        kind: MessageKind::Status,
        text: "saved feedback".into(),
        delivery: MessageDelivery::Queued,
        turn_id: None,
        recipient: Some("main".into()),
        source_outbox: None,
        target_run: None,
    }
}

#[tokio::test]
async fn service_build_identity_is_read_only_and_separate_from_state_version() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let before = service(&server).await;
    let unauthenticated = server
        .router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/service/build")
                .header("host", server.address.to_string())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauthenticated.status(), StatusCode::UNAUTHORIZED);
    let (status, build) = request(&server, "GET", "/api/v1/service/build", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{build}");
    assert_eq!(
        build,
        json!({
            "service_id": before["service_id"],
            "schema_version": 1,
            "backend_version": env!("CARGO_PKG_VERSION"),
            "capabilities": {"desktop_cors": true, "unified_events": true, "has_web_dir": true},
        })
    );
    assert_eq!(
        service(&server).await,
        before,
        "Reading a build must not change lifecycle state or its version"
    );
    let (status, _) = request(
        &server,
        "POST",
        "/api/v1/service/shutdown",
        shutdown_request(&before, "build-read-exit"),
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    let stopped = settled(&server).await;
    let (status, during_exit) = request(&server, "GET", "/api/v1/service/build", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        during_exit, build,
        "Build identity stays fixed while shutdown state changes"
    );
    assert_eq!(service(&server).await, stopped);
    drop(server);
}

#[tokio::test]
async fn service_exit_covers_all_open_projects_and_persists_pause_across_restart() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let old = service(&server).await;
    // The test harness never binds itself; only the real binary does at start.
    assert_eq!(
        old["descendant_binding"],
        json!({"status":"not_requested","code":null})
    );
    let second = open_second(&server, &fixture).await;
    let (status, error) = request(
        &server,
        "POST",
        "/api/v1/service/shutdown",
        shutdown_request(&old, "stale"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(error["error"]["code"], "service_scope_changed");
    let current = service(&server).await;
    assert_eq!(current["projects"].as_array().unwrap().len(), 2);
    let body = shutdown_request(&current, "exit-all");
    let (status, accepted) =
        request(&server, "POST", "/api/v1/service/shutdown", body.clone()).await;
    assert_eq!(status, StatusCode::ACCEPTED);
    assert_eq!(accepted["phase"], "stopping");
    for path in [
        "/api/v1/tasks".to_owned(),
        format!("/api/v1/projects/{second}/task-records"),
    ] {
        let (status, value) = request(
            &server,
            "POST",
            &path,
            json!({"command_id":"too-late","task_id":"late","requirements":requirements("late")}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(value["error"]["code"], "service_stopping");
        assert_eq!(
            request(&server, "GET", &path, Value::Null).await.0,
            StatusCode::OK
        );
    }
    let stopped = settled(&server).await;
    assert_eq!(stopped["phase"], "ready_to_exit");
    for outcome in stopped["shutdown"]["projects"].as_array().unwrap() {
        assert_eq!(outcome["paused"], true);
        assert_eq!(outcome["closure"], "confirmed");
    }
    assert_eq!(
        request(&server, "POST", "/api/v1/service/shutdown", body)
            .await
            .1["shutdown"]["attempts"],
        1
    );
    let finish = json!({"service_id":current["service_id"],"acknowledge_unconfirmed":false});
    assert_eq!(
        request(
            &server,
            "POST",
            "/api/v1/service/shutdown/exit-all/finish",
            finish.clone()
        )
        .await
        .1["phase"],
        "exiting"
    );
    assert_eq!(
        request(
            &server,
            "POST",
            "/api/v1/service/shutdown/exit-all/finish",
            finish
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    let stable: Value =
        serde_json::from_slice(&fs::read(fixture.root.join("private/web-service.json")).unwrap())
            .unwrap();
    assert_eq!(stable["service_id"], current["service_id"]);
    let ready: Value =
        serde_json::from_slice(&fs::read(stable["ready_file"].as_str().unwrap()).unwrap()).unwrap();
    assert_eq!(ready["service_id"], current["service_id"]);
    let log = fs::read_to_string(fixture.root.join("private/web-lifecycle.jsonl")).unwrap();
    assert!(
        log.contains("shutdown_confirmed")
            && log.contains("finish_accepted")
            && log.contains("candidate")
    );
    assert!(!log.contains(server.token.as_str()));
    drop(server);
    let reopened = LocalServer::bind(fixture.config()).await.unwrap();
    let state = service(&reopened).await;
    assert_ne!(state["service_id"], current["service_id"]);
    assert_eq!(state["last_shutdown"]["command_id"], "exit-all");
    assert_eq!(state["projects"][0]["control"], "active");
    assert_eq!(
        request(
            &reopened,
            "POST",
            &format!("/api/v1/projects/{second}/open"),
            json!({"command_id":"reopen-second"})
        )
        .await
        .1["status"],
        "idle"
    );
    assert_eq!(
        request(
            &reopened,
            "POST",
            "/api/v1/service/shutdown",
            shutdown_request(&current, "old-service")
        )
        .await
        .1["error"]["code"],
        "service_mismatch"
    );
}

#[tokio::test]
async fn service_preview_versions_scope_not_natural_output_and_rejects_missing_projects() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let initial = service(&server).await;
    server
        .state
        .owned
        .lock()
        .unwrap()
        .conversation
        .append(feedback("natural-feedback"))
        .unwrap();
    let natural = service(&server).await;
    assert_eq!(natural["version"], initial["version"]);
    assert_eq!(natural["projects"][0]["pending_inputs"], 1);
    create_task(&server, "new-task", "new scope").await;
    assert_eq!(
        request(
            &server,
            "POST",
            "/api/v1/service/shutdown",
            shutdown_request(&initial, "old-scope")
        )
        .await
        .1["error"]["code"],
        "service_scope_changed"
    );
    let latest = service(&server).await;
    assert_eq!(latest["projects"][0]["pending_tasks"], 1);
    let mut incomplete = shutdown_request(&latest, "omit");
    incomplete["project_ids"] = json!([]);
    assert_eq!(
        request(&server, "POST", "/api/v1/service/shutdown", incomplete)
            .await
            .1["error"]["code"],
        "service_scope_changed"
    );
    assert_eq!(service(&server).await["phase"], "running");
    let (status, error) = request(
        &server,
        "POST",
        "/api/v1/service/shutdown/no-request/finish",
        json!({"service_id":latest["service_id"],"acknowledge_unconfirmed":false}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(error["error"]["code"], "shutdown_not_ready");
}

#[tokio::test]
async fn exit_confirmation_rechecks_first_execution_permissions_and_new_user_work() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let mut seed = Application::new(fixture.database(), SeedPolicy);
    seed_run(&mut seed, "scope-run");
    server
        .state
        .owned
        .lock()
        .unwrap()
        .conversation
        .decide("pending-permission", None, &"pending", |state| {
            state.approvals.insert(
                "permission".into(),
                prismlab_collaboration::Approval {
                    id: "permission".into(),
                    task_id: Some("scope-run".into()),
                    instance_id: "worker".into(),
                    kind: "native".into(),
                    summary: "known action".into(),
                    payload: json!({}),
                    decision: None,
                },
            );
            Ok(())
        })
        .unwrap();
    let before_start = service(&server).await;
    seed_fact(&mut seed, "scope-run", FactKind::Delivery);
    seed_fact(&mut seed, "scope-run", FactKind::Started);
    assert_eq!(
        request(
            &server,
            "POST",
            "/api/v1/service/shutdown",
            shutdown_request(&before_start, "stale-start")
        )
        .await
        .1["error"]["code"],
        "service_scope_changed"
    );
    let before_permission = service(&server).await;
    server
        .state
        .owned
        .lock()
        .unwrap()
        .conversation
        .decide("allow-permission", None, &true, |state| {
            state.approvals.get_mut("permission").unwrap().decision = Some(true);
            Ok(())
        })
        .unwrap();
    assert_eq!(
        request(
            &server,
            "POST",
            "/api/v1/service/shutdown",
            shutdown_request(&before_permission, "stale-authority")
        )
        .await
        .1["error"]["code"],
        "service_scope_changed"
    );
    let before_usage = service(&server).await;
    server
        .state
        .owned
        .lock()
        .unwrap()
        .conversation
        .decide("usage", None, &1, |state| {
            state.authorization.used_turns += 1;
            Ok(())
        })
        .unwrap();
    assert_eq!(service(&server).await["version"], before_usage["version"]);
    let mut message = feedback("new-user-input");
    message.author = MessageAuthor::User;
    server
        .state
        .owned
        .lock()
        .unwrap()
        .conversation
        .append(message)
        .unwrap();
    assert_eq!(
        request(
            &server,
            "POST",
            "/api/v1/service/shutdown",
            shutdown_request(&before_usage, "stale-input")
        )
        .await
        .1["error"]["code"],
        "service_scope_changed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_drains_nondefault_project_detached_operation_before_pausing() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let second = open_second(&server, &fixture).await;
    let before = service(&server).await;
    let project = server.projects.project(&second).unwrap();
    let (entered, ready) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let operation = tokio::spawn(async move {
        project
            .inspect(move |owner| {
                let _ = entered.send(());
                wait.recv().unwrap();
                assert!(owner.state()?.control == LabControl::Active);
                owner.conversation.append(feedback("entered-before-exit"))?;
                Ok(())
            })
            .await
    });
    ready.await.unwrap();
    operation.abort(); // committed blocking work survives a disconnected caller
    let router = server.router.clone();
    let host = server.address.to_string();
    let token = server.token.clone();
    let body = shutdown_request(&before, "drain-every-project");
    let mut stopping = tokio::spawn(async move {
        router
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/service/shutdown")
                    .header("host", host)
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap()
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(30), &mut stopping)
            .await
            .is_err()
    );
    release.send(()).unwrap();
    assert_eq!(stopping.await.unwrap().status(), StatusCode::ACCEPTED);
    let result = settled(&server).await;
    assert_eq!(result["phase"], "ready_to_exit");
    let second = server.projects.project(&second).unwrap();
    let owner = second.owned.lock().unwrap();
    assert_eq!(
        owner
            .conversation
            .message("entered-before-exit")
            .unwrap()
            .delivery,
        MessageDelivery::Queued
    );
    assert!(owner.state().unwrap().control == LabControl::Paused);
}

#[tokio::test]
async fn concurrent_shutdown_commands_cannot_start_two_exit_jobs() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let preview = service(&server).await;
    let (left, right) = tokio::join!(
        request(
            &server,
            "POST",
            "/api/v1/service/shutdown",
            shutdown_request(&preview, "first")
        ),
        request(
            &server,
            "POST",
            "/api/v1/service/shutdown",
            shutdown_request(&preview, "second")
        )
    );
    assert_eq!(
        [left.0, right.0]
            .iter()
            .filter(|s| **s == StatusCode::ACCEPTED)
            .count(),
        1
    );
    let failed = if left.0 == StatusCode::CONFLICT {
        left
    } else {
        right
    };
    assert_eq!(failed.1["error"]["code"], "service_stopping");
    assert_eq!(settled(&server).await["shutdown"]["attempts"], 1);
}

#[tokio::test]
async fn explicit_finish_closes_listener_but_disconnecting_a_page_does_not() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let address = server.address();
    let router = server.router.clone();
    let token = server.token.clone();
    let running = tokio::spawn(server.run_until(std::future::pending()));
    let socket = tokio::net::TcpStream::connect(address).await.unwrap();
    drop(socket);
    let send = |method: &'static str, path: String, body: Value| {
        let router = router.clone();
        let token = token.clone();
        async move {
            let response = router
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(path)
                        .header("host", address.to_string())
                        .header("authorization", format!("Bearer {token}"))
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice::<Value>(&bytes).unwrap())
        }
    };
    let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
    socket.write_all(format!("GET /api/v1/service HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
    let mut response = vec![];
    socket.read_to_end(&mut response).await.unwrap();
    assert!(response.starts_with(b"HTTP/1.1 200"));
    assert!(!running.is_finished());
    let preview = send("GET", "/api/v1/service".into(), Value::Null).await.1;
    assert_eq!(
        send(
            "POST",
            "/api/v1/service/shutdown".into(),
            shutdown_request(&preview, "stop-listener")
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    loop {
        let current = send("GET", "/api/v1/service".into(), Value::Null).await.1;
        if current["phase"] == "ready_to_exit" {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(!running.is_finished());
    assert_eq!(
        send(
            "POST",
            "/api/v1/service/shutdown/stop-listener/finish".into(),
            json!({"service_id":preview["service_id"],"acknowledge_unconfirmed":false})
        )
        .await
        .0,
        StatusCode::ACCEPTED
    );
    drop(router);
    tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(tokio::net::TcpStream::connect(address).await.is_err());
}

#[tokio::test]
async fn lifecycle_routes_require_existing_launch_auth_and_strict_inputs() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    for (method, path) in [
        ("GET", "/api/v1/service"),
        ("POST", "/api/v1/service/shutdown"),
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
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    let preview = service(&server).await;
    let mut body = shutdown_request(&preview, "malformed");
    body["extra"] = json!(true);
    assert_eq!(
        request(&server, "POST", "/api/v1/service/shutdown", body)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let body = shutdown_request(&preview, "exit");
    assert_eq!(
        request(&server, "POST", "/api/v1/service/shutdown", body.clone())
            .await
            .0,
        StatusCode::ACCEPTED
    );
    let mut different = body;
    different["expected_version"] = json!("999");
    assert_eq!(
        request(&server, "POST", "/api/v1/service/shutdown", different)
            .await
            .1["error"]["code"],
        "idempotency_conflict"
    );
    settled(&server).await;
}
