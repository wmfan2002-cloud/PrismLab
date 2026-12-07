use super::*;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use tower::ServiceExt;

async fn call(
    project: &LiveProject,
    method: &str,
    suffix: &str,
    body: Value,
) -> (StatusCode, Value) {
    let address = project
        .endpoint
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap();
    let id = project
        .state
        .owned
        .lock()
        .unwrap()
        .registration
        .project_id
        .clone();
    let router =
        crate::projects::routes(project.projects.clone()).layer(middleware::from_fn_with_state(
            Security {
                host: address.into(),
                origin: format!("http://{address}"),
                token: Arc::new(UI_TOKEN.into()),
            },
            crate::security::protect,
        ));
    let response = router
        .oneshot(
            Request::builder()
                .method(method)
                .uri(format!("/api/v1/projects/{id}/{suffix}"))
                .header("host", address)
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {UI_TOKEN}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}
async fn source(project: &LiveProject) -> Value {
    let (status, body) = call(project,"POST","materials",json!({"command_id":"source-create","material_id":"source","title":"Exact evidence","category":"evidence","tags":[],"content":{"kind":"markdown","text":"head\r\n第二行🧪\r\ntail"},"change_note":"first","origin":null,"inputs":[]})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(
        project,
        "POST",
        "materials/source/excerpt",
        json!({"version":"1","range":{"start_line":2,"end_line":2}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["reference"].clone()
}
fn version(project: &LiveProject) -> String {
    project
        .state
        .owned
        .lock()
        .unwrap()
        .state()
        .unwrap()
        .version
        .to_string()
}
fn send(command: &str, version: String, reference: Value) -> Value {
    json!({"command_id":command,"expected_version":version,"text":"","evidence_refs":[reference]})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_evidence_is_atomic_replayable_in_feed_and_in_real_native_input() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "message-evidence").await;
    let reference = source(&project).await;
    let request = send("quoted", version(&project), reference.clone());
    let (status, body) = call(&project, "POST", "messages", request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let committed = version(&project);
    assert_eq!(
        call(&project, "POST", "messages", request.clone()).await.0,
        StatusCode::OK
    );
    assert_eq!(version(&project), committed);
    let mut conflict = request.clone();
    conflict["text"] = json!("changed");
    assert_eq!(
        call(&project, "POST", "messages", conflict).await.0,
        StatusCode::CONFLICT
    );
    let (_, page) = call(&project, "GET", "messages", Value::Null).await;
    let quoted = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == "quoted")
        .unwrap();
    assert_eq!(quoted["text"], "");
    assert_eq!(quoted["evidence_refs"], json!([reference]));
    assert!(quoted.get("excerpts").is_none());
    let (status, feed) = call(&project, "GET", "feed?since=0", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{feed}");
    assert!(
        feed["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == "quoted" && item["evidence_refs"] == json!([reference]))
    );
    project.factory.finish("main");
    project.tick();
    let peer = project.factory.peer("main");
    let inputs = peer.lock().unwrap().inputs.clone();
    assert!(inputs.last().unwrap().contains("第二行🧪\\r\\n"));
    assert!(inputs.last().unwrap().contains("\"message_id\":\"quoted\""));
    assert!(
        inputs
            .last()
            .unwrap()
            .contains(reference["content_digest"].as_str().unwrap())
    );
    let (status, resolved) = call(
        &project,
        "POST",
        "materials/evidence/resolve",
        json!({"reference":reference}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resolved}");
    assert_eq!(resolved["text"], "第二行🧪\r\n");
    project.close().await;
    let stored = prismlab_collaboration::ConversationStore::open(
        &fixture.root.join("private/collaboration.sqlite"),
        "message-evidence",
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(stored.message_references("quoted").unwrap().evidence_refs).unwrap(),
        json!([reference])
    );
    assert!(
        stored
            .reference_send_replay(
                "quoted",
                request["expected_version"]
                    .as_str()
                    .unwrap()
                    .parse()
                    .unwrap(),
                "",
                &serde_json::from_value(json!({"evidence_refs":[reference]})).unwrap()
            )
            .unwrap()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_evidence_rejects_forged_scope_digest_span_and_duplicates_without_writes() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "message-invalid").await;
    let reference = source(&project).await;
    let original = version(&project);
    let mut cases = vec![];
    for (field, value) in [("project_id", "another"), ("conversation_id", "another")] {
        let mut altered = reference.clone();
        altered["owner"][field] = json!(value);
        cases.push(altered);
    }
    let mut altered = reference.clone();
    altered["content_digest"] = json!("00".repeat(32));
    cases.push(altered);
    let mut altered = reference.clone();
    altered["location"]["start_byte"] = json!("7");
    cases.push(altered);
    for (index, reference) in cases.into_iter().enumerate() {
        let (status, _) = call(
            &project,
            "POST",
            "messages",
            send(&format!("bad-{index}"), original.clone(), reference),
        )
        .await;
        assert!(!status.is_success());
        assert_eq!(version(&project), original);
    }
    let duplicate = json!({"command_id":"duplicate","expected_version":original,"text":"","evidence_refs":[reference,reference]});
    assert_eq!(
        call(&project, "POST", "messages", duplicate).await.0,
        StatusCode::BAD_REQUEST
    );
    let (_, page) = call(&project, "GET", "messages", Value::Null).await;
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_evidence_late_preparation_respects_control_cas_and_read_remains_available() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "message-pause").await;
    let reference = source(&project).await;
    let request = send("racing", version(&project), reference.clone());
    let gate = Arc::new((std::sync::Barrier::new(2), std::sync::Barrier::new(2)));
    *project.state.evidence_gate.lock().unwrap() = Some(gate.clone());
    let pending = call(&project, "POST", "messages", request);
    let other = async {
        let entered = gate.clone();
        tokio::task::spawn_blocking(move || {
            entered.0.wait();
        })
        .await
        .unwrap();
        let (status, body) = call(
            &project,
            "POST",
            "control",
            json!({"command_id":"pause","expected_version":version(&project),"action":"pause"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let released = gate.clone();
        tokio::task::spawn_blocking(move || {
            released.1.wait();
        })
        .await
        .unwrap();
    };
    let ((status, body), ()) = tokio::join!(pending, other);
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "version_conflict");
    let (status, resolved) = call(
        &project,
        "POST",
        "materials/evidence/resolve",
        json!({"reference":reference}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{resolved}");
    let (_, page) = call(&project, "GET", "messages", Value::Null).await;
    assert!(
        !page["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == "racing")
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_evidence_large_queue_is_delivered_in_order_across_bounded_native_frames() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "message-batch").await;
    // 96 KiB is a valid captured text file, beyond the separate inline-note
    // write limit. Exercise the attachment budget rather than that old limit.
    fs::write(fixture.root.join("workspace/long.txt"), "汉".repeat(32_000)).unwrap();
    let(status,body)=call(&project,"POST","materials",json!({"command_id":"large-source","material_id":"long","title":"Long Unicode source","category":"evidence","tags":[],"content":{"kind":"workspace_file","path":"long.txt"},"change_note":"first","origin":null,"inputs":[]})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut references = vec![];
    let mut cursor = Value::Null;
    for _ in 0..8 {
        let (status, body) = call(
            &project,
            "POST",
            "materials/long/excerpt",
            json!({"version":"1","range":{"start_line":1,"end_line":1},"cursor":cursor}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        references.push(body["reference"].clone());
        cursor = body["next_cursor"].clone();
    }
    for n in 0..16 {
        let(status,body)=call(&project,"POST","messages",json!({"command_id":format!("large-{n}"),"expected_version":version(&project),"text":"","evidence_refs":references})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let used_before = project
        .state
        .owned
        .lock()
        .unwrap()
        .state()
        .unwrap()
        .authorization
        .used_turns;
    assert_eq!(used_before, 1);
    let peer = project.factory.peer("main");
    for _ in 0..16 {
        project.factory.finish("main");
        project.tick();
        let inputs = peer.lock().unwrap().inputs.clone();
        let delivered = (0..16)
            .filter(|n| {
                inputs
                    .iter()
                    .any(|input| input.contains(&format!("\"message_id\":\"large-{n}\"")))
            })
            .count();
        if delivered == 16 {
            break;
        }
    }
    let inputs = peer.lock().unwrap().inputs.clone();
    assert!(inputs.len() > 2);
    assert!(inputs.len() <= 17);
    for n in 0..16 {
        assert_eq!(
            inputs
                .iter()
                .filter(|input| input.contains(&format!("\"message_id\":\"large-{n}\"")))
                .count(),
            1
        );
    }
    let all = inputs.join("\n");
    let mut previous = 0;
    for n in 0..16 {
        let offset = all.find(&format!("\"message_id\":\"large-{n}\"")).unwrap();
        assert!(offset > previous);
        previous = offset;
    }
    assert!(inputs.iter().all(|input| {
        json!({"params":{"input":[{"type":"text","text":input}]}})
            .to_string()
            .len()
            < 1024 * 1024
    }));
    assert!(
        project
            .state
            .owned
            .lock()
            .unwrap()
            .conversation
            .active_turns()
            .unwrap()
            .iter()
            .all(|turn| turn.state != TurnState::Reconcile)
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn message_resource_proposal_checks_saved_version_and_retries_without_granting_execution() {
    use prismlab_host::agent_config::{
        AclBackend, AgentConfigError, AgentConfigPaths, AgentConfigService, DiscoveryEnvironment,
    };
    struct TestAcl;
    impl AclBackend for TestAcl {
        fn secure_private_directory(&self, _: &std::path::Path) -> Result<(), AgentConfigError> {
            Ok(())
        }
        fn copy_acl(
            &self,
            _: &std::path::Path,
            _: &std::path::Path,
        ) -> Result<(), AgentConfigError> {
            Ok(())
        }
    }
    let fixture = Fixture::new();
    fs::create_dir(fixture.root.join("native")).unwrap();
    let service = Arc::new(
        AgentConfigService::open_with_acl(
            AgentConfigPaths {
                private_root: fixture.root.join("resource-private"),
                claude_settings: fixture.root.join("native/claude.json"),
                codex_config: fixture.root.join("native/codex.toml"),
                forbidden_roots: vec![fixture.root.join("workspace")],
            },
            Arc::new(TestAcl),
        )
        .unwrap(),
    );
    let definition = |description: &str| {
        serde_json::from_value(json!({"kind":"mcp","name":"docs","description":description,"transport":"http","command":null,"url":"https://docs.example.invalid/mcp","args":{"op":"clear"},"env":{},"headers":{"Authorization":{"op":"set","value":"synthetic-proposal-private-value"}}})).unwrap()
    };
    service
        .put_resource("add", "docs", 0, definition("first"))
        .unwrap();
    let context = crate::agent_config::Context::configured(
        service.clone(),
        DiscoveryEnvironment::default(),
        None,
    )
    .unwrap();
    let directory = crate::agents::AgentDirectory::load(None, |_| None)
        .with_channels(context.applied_channels());
    let project = LiveProject::start_in_with_directory(
        &fixture,
        "message-proposal",
        ControlMode::Automatic,
        directory,
    )
    .await;
    let proposal =
        json!({"source":"library","kind":"mcp","name":"docs","resource_id":"docs","version":"1"});
    let request = json!({"command_id":"proposal","expected_version":version(&project),"text":"建议使用这个资源","resource_refs":[proposal]});
    let (status, body) = call(&project, "POST", "messages", request.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    service
        .put_resource("update", "docs", 1, definition("changed"))
        .unwrap();
    assert_eq!(
        call(&project, "POST", "messages", request.clone()).await.0,
        StatusCode::OK
    );
    let mut stale = request;
    stale["command_id"] = json!("stale");
    stale["expected_version"] = json!(version(&project));
    let (status, body) = call(&project, "POST", "messages", stale).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"]["code"], "configuration_changed");
    project.factory.finish("main");
    project.tick();
    let peer = project.factory.peer("main");
    let inputs = peer.lock().unwrap().inputs.clone();
    let last = inputs.last().unwrap();
    assert!(last.contains("resource_proposals"));
    assert!(last.contains("\"resource_id\":\"docs\""));
    assert!(!last.contains("synthetic-proposal-private-value"));
    assert!(!last.contains("docs.example.invalid"));
    assert!(!fixture.root.join("native/codex.toml").exists());
    assert!(
        !fixture
            .root
            .join("resource-private/resource-snapshots")
            .exists()
    );
    let (_, page) = call(&project, "GET", "messages", Value::Null).await;
    assert!(
        !page
            .to_string()
            .contains("synthetic-proposal-private-value")
    );
    let saved = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|value| value["id"] == "proposal")
        .unwrap();
    assert_eq!(saved["resource_refs"], json!([proposal]));
    project.close().await;
}
