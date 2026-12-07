use super::*;
use prismlab_collaboration::{
    ChatMessage, LabControl, MessageAuthor, MessageDelivery, MessageKind, Question,
};

const PROJECT: &str = "/api/v1/projects/test-project";

async fn conversation(server: &LocalServer, command: &str, name: &str) -> (String, String) {
    let body = json!({"command_id":command,"name":name});
    let (status, created) = request(
        server,
        "POST",
        &format!("{PROJECT}/conversations"),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let replay = request(server, "POST", &format!("{PROJECT}/conversations"), body)
        .await
        .1;
    assert_eq!(created["conversation_id"], replay["conversation_id"]);
    let id = created["conversation_id"].as_str().unwrap().to_owned();
    (id.clone(), format!("{PROJECT}/conversations/{id}"))
}

async fn open(server: &LocalServer, prefix: &str) -> Value {
    let (status, value) = request(
        server,
        "POST",
        &format!("{prefix}/open"),
        json!({"command_id":"open"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    value
}

#[tokio::test]
async fn conversation_http_scopes_legacy_and_two_teams_through_all_task_forwarders() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    create_task(&server, "legacy", "Legacy stays in default").await;
    let (aid, a) = conversation(&server, "team-a", "Research A").await;
    let (bid, b) = conversation(&server, "team-b", "Research B").await;
    let opened_a = open(&server, &a).await;
    let opened_b = open(&server, &b).await;
    assert_eq!(opened_a["authorization"]["model_calls"], true);
    assert_eq!(opened_a["coordinator"], Value::Null);
    assert_eq!(opened_a["conversation_count"], 3);
    assert_eq!(opened_b["conversation_name"], "Research B");
    for (prefix, goal) in [(&a, "Team A only"), (&b, "Team B only")] {
        let (status, value) = request(&server, "POST", &format!("{prefix}/task-records"), json!({"command_id":"same-command","task_id":"same-task","requirements":requirements(goal)})).await;
        assert_eq!(status, StatusCode::OK, "{value}");
        let (status, value) = request(
            &server,
            "GET",
            &format!("{prefix}/task-records/same-task"),
            Value::Null,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{value}");
        assert_eq!(value["current_revision"]["requirements"]["goal"], goal);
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
        assert_eq!(
            request(&server, "GET", &format!("{prefix}/sessions"), Value::Null)
                .await
                .0,
            StatusCode::OK
        );
    }
    assert_eq!(
        request(
            &server,
            "GET",
            &format!("{PROJECT}/task-records/same-task"),
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(
            &server,
            "GET",
            &format!("{PROJECT}/task-records/legacy"),
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
    let state = server.projects.conversation("test-project", &aid).unwrap();
    state
        .owned
        .lock()
        .unwrap()
        .conversation
        .append(ChatMessage {
            id: "private-a-message".into(),
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: None,
            task_id: None,
            run_id: None,
            kind: MessageKind::Status,
            text: "Private A message".into(),
            delivery: MessageDelivery::Processed,
            recipient: None,
            turn_id: None,
            source_outbox: None,
            target_run: None,
        })
        .unwrap();
    assert!(
        request(&server, "GET", &format!("{a}/messages"), Value::Null)
            .await
            .1
            .to_string()
            .contains("Private A message")
    );
    assert!(
        !request(&server, "GET", &format!("{b}/messages"), Value::Null)
            .await
            .1
            .to_string()
            .contains("Private A message")
    );
    let snapshot = request(&server, "GET", &a, Value::Null).await.1;
    assert_eq!(
        request(
            &server,
            "POST",
            &format!("{a}/control"),
            json!({"command_id":"pause","expected_version":snapshot["version"],"action":"pause"})
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        state.owned.lock().unwrap().state().unwrap().control,
        LabControl::Paused
    );
    assert_eq!(
        server
            .projects
            .conversation("test-project", &bid)
            .unwrap()
            .owned
            .lock()
            .unwrap()
            .state()
            .unwrap()
            .control,
        LabControl::Active
    );
    assert_eq!(
        request(
            &server,
            "GET",
            &format!("{PROJECT}/conversations/missing/messages"),
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(
            &server,
            "GET",
            &format!("{PROJECT}/conversations"),
            Value::Null
        )
        .await
        .1["items"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[tokio::test]
async fn conversation_http_questions_publications_and_restart_keep_exact_team_scope() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let (aid, a) = conversation(&server, "a", "A").await;
    let (_bid, b) = conversation(&server, "b", "B").await;
    open(&server, &a).await;
    open(&server, &b).await;
    let owner = server.projects.conversation("test-project", &aid).unwrap();
    owner
        .owned
        .lock()
        .unwrap()
        .conversation
        .decide("question", None, &"seed", |state| {
            state.questions.insert(
                "only-a".into(),
                Question {
                    id: "only-a".into(),
                    instance_id: "assistant".into(),
                    question: "A private question".into(),
                    ..Default::default()
                },
            );
            Ok(())
        })
        .unwrap();
    assert_eq!(
        request(
            &server,
            "POST",
            &format!("{b}/questions/only-a/answer"),
            json!({"command_id":"cross-answer","text":"Wrong team"})
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let material = json!({"command_id":"write","material_id":"note","title":"Plan","category":"Evidence","tags":[],"content":{"kind":"markdown","text":"Original A version"},"change_note":"v1","origin":null,"inputs":[]});
    assert_eq!(
        request(&server, "POST", &format!("{a}/materials"), material)
            .await
            .0,
        StatusCode::OK
    );
    let (status, publication) = request(
        &server,
        "POST",
        &format!("{a}/materials/note/publish"),
        json!({"command_id":"publish","version":"1"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{publication}");
    assert_eq!(publication["source_conversation_id"], aid);
    assert_eq!(
        request(&server, "GET", &format!("{b}/materials/note"), Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    let (status, imported) = request(&server, "POST", &format!("{b}/material-imports"), json!({"command_id":"import","publication_id":publication["publication_id"],"material_id":"imported-note"})).await;
    assert_eq!(status, StatusCode::OK, "{imported}");
    assert_eq!(imported["content"]["text"], "Original A version");
    assert_eq!(imported["shared_source"]["conversation_id"], aid);
    assert_eq!(imported["origin"], Value::Null);
    drop(owner);
    drop(server);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    // The catalog and publications are readable before either private team opens.
    assert_eq!(
        request(
            &server,
            "GET",
            &format!("{PROJECT}/conversations"),
            Value::Null
        )
        .await
        .1["items"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(
        request(
            &server,
            "GET",
            &format!("{PROJECT}/published-materials"),
            Value::Null
        )
        .await
        .1["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(open(&server, &a).await["status"], "idle");
    open(&server, &b).await;
    assert_eq!(
        request(
            &server,
            "GET",
            &format!("{b}/materials/imported-note"),
            Value::Null
        )
        .await
        .1["shared_source"]["version"],
        "1"
    );
    assert!(
        request(&server, "GET", &b, Value::Null).await.1["pending_questions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn material_input_currency_is_exact_local_and_does_not_mutate_publications() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let (_, a) = conversation(&server, "material-a", "Experiment team").await;
    let (_, b) = conversation(&server, "material-b", "Independent team").await;
    open(&server, &a).await;
    open(&server, &b).await;
    let draft = |id: &str, category: &str, text: &str, inputs: Value| {
        json!({
            "command_id":format!("create-{id}"),"material_id":id,"title":id,"category":category,
            "tags":[],"content":{"kind":"markdown","text":text},"change_note":"initial",
            "origin":null,"inputs":inputs
        })
    };
    let inputs = json!([{"material_id":"z-method","version":"1"}]);
    for (prefix, body) in [
        (
            &a,
            draft("z-method", "计划", "Evaluation protocol v1", json!([])),
        ),
        (
            &b,
            draft(
                "z-method",
                "自由类别",
                "Independent local protocol",
                json!([]),
            ),
        ),
        (
            &a,
            draft(
                "a-experiment",
                "实验记录",
                "Same protocol; 3 repeats; window 8 scored 0.61",
                inputs.clone(),
            ),
        ),
        (
            &a,
            draft(
                "b-experiment",
                "experiment",
                "Same protocol; 3 repeats; window 16 scored 0.60",
                inputs.clone(),
            ),
        ),
    ] {
        let (status, saved) = request(&server, "POST", &format!("{prefix}/materials"), body).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
    }
    let (status, publication) = request(
        &server,
        "POST",
        &format!("{a}/materials/a-experiment/publish"),
        json!({"command_id":"publish-experiment","version":"1"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{publication}");
    let (status, imported) = request(&server, "POST", &format!("{b}/material-imports"), json!({"command_id":"import-experiment","publication_id":publication["publication_id"],"material_id":"local-copy"})).await;
    assert_eq!(status, StatusCode::OK, "{imported}");
    assert_eq!(imported["inputs"], json!([]));
    assert_eq!(imported["category"], "实验记录");
    for (id, category, text, refs) in [
        ("z-method", "计划", "Evaluation protocol v2", json!([])),
        (
            "a-experiment",
            "实验记录",
            "Later interpretation",
            inputs.clone(),
        ),
    ] {
        let mut update = draft(id, category, text, refs);
        update.as_object_mut().unwrap().remove("material_id");
        update["command_id"] = json!(format!("update-{id}"));
        update["expected_version"] = json!("1");
        let (status, saved) = request(&server, "PUT", &format!("{a}/materials/{id}"), update).await;
        assert_eq!(status, StatusCode::OK, "{saved}");
    }
    let (_, page) = request(
        &server,
        "GET",
        &format!("{a}/materials?limit=1"),
        Value::Null,
    )
    .await;
    assert_eq!(page["items"][0]["material_id"], "a-experiment");
    assert_eq!(page["total"], 3);
    let (_, exact) = request(
        &server,
        "GET",
        &format!("{a}/materials/z-method?version=1"),
        Value::Null,
    )
    .await;
    assert_eq!(exact["version"], "1");
    assert_eq!(exact["latest_version"], "2");
    assert_eq!(exact["content"]["text"], "Evaluation protocol v1");
    let (_, output) = request(
        &server,
        "GET",
        &format!("{a}/materials/a-experiment?version=1"),
        Value::Null,
    )
    .await;
    assert_eq!(output["inputs"], inputs);
    assert_eq!(
        output["content"]["text"],
        "Same protocol; 3 repeats; window 8 scored 0.61"
    );
    assert_eq!(output["category"], "实验记录");
    let (_, local) = request(
        &server,
        "GET",
        &format!("{b}/materials/z-method?version=1"),
        Value::Null,
    )
    .await;
    assert_eq!(local["latest_version"], "1");
    assert_eq!(local["content"]["text"], "Independent local protocol");
    let (_, local_copy) = request(
        &server,
        "GET",
        &format!("{b}/materials/local-copy?version=1"),
        Value::Null,
    )
    .await;
    assert_eq!(local_copy["latest_version"], "1");
    assert_eq!(local_copy["shared_source"]["version"], "1");
    assert_eq!(local_copy["inputs"], json!([]));
    let (_, published) = request(
        &server,
        "GET",
        &format!("{PROJECT}/published-materials"),
        Value::Null,
    )
    .await;
    assert_eq!(published["items"][0]["material"]["version"], "1");
    assert_eq!(published["items"][0]["material"]["latest_version"], "1");
    assert_eq!(published["items"][0]["material"]["inputs"], inputs);
    for suffix in ["a-experiment?version=1", "z-method?version=99"] {
        assert_eq!(
            request(
                &server,
                "GET",
                &format!("{b}/materials/{suffix}"),
                Value::Null
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
    }
}

#[tokio::test]
async fn conversation_service_scope_rejects_stale_preview_and_closes_every_team() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let before = request(&server, "GET", "/api/v1/service", Value::Null)
        .await
        .1;
    let (_, a) = conversation(&server, "a", "A").await;
    let (_, b) = conversation(&server, "b", "B").await;
    open(&server, &a).await;
    open(&server, &b).await;
    let body = |snapshot: &Value, command: &str| json!({"command_id":command,"service_id":snapshot["service_id"],"expected_version":snapshot["version"],"project_ids":["test-project"]});
    let (status, value) = request(
        &server,
        "POST",
        "/api/v1/service/shutdown",
        body(&before, "stale"),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{value}");
    assert_eq!(value["error"]["code"], "service_scope_changed");
    // Re-preview once if parallel tests in the same process toggle the
    // process-global startup_closure_inventory counters between GET and POST.
    let mut value = Value::Null;
    let mut status = StatusCode::CONFLICT;
    for _ in 0..20 {
        let preview = request(&server, "GET", "/api/v1/service", Value::Null)
            .await
            .1;
        assert_eq!(preview["projects"].as_array().unwrap().len(), 3);
        let (next_status, next_value) = request(
            &server,
            "POST",
            "/api/v1/service/shutdown",
            body(&preview, "close-all"),
        )
        .await;
        status = next_status;
        value = next_value;
        if status != StatusCode::CONFLICT
            || value["error"]["code"] != "service_scope_changed"
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(status, StatusCode::ACCEPTED, "{value}");
    let deadline = std::time::Instant::now() + Duration::from_secs(35);
    while value["phase"] == "stopping" && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(25)).await;
        value = request(&server, "GET", "/api/v1/service", Value::Null)
            .await
            .1;
    }
    assert_eq!(value["phase"], "ready_to_exit", "{value}");
    let records = value["shutdown"]["projects"].as_array().unwrap();
    assert_eq!(records.len(), 3);
    let ids: std::collections::BTreeSet<_> = records
        .iter()
        .map(|record| record["conversation_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 3);
    assert!(
        records
            .iter()
            .all(|record| record["paused"] == true && record["closure"] == "confirmed")
    );
}

#[tokio::test]
async fn conversation_sse_push_is_independent_even_with_identical_initial_revisions() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let (aid, a) = conversation(&server, "a", "A").await;
    let (_, b) = conversation(&server, "b", "B").await;
    open(&server, &a).await;
    open(&server, &b).await;
    let stream = |prefix: String| {
        let router = server.router.clone();
        let request = Request::builder()
            .uri(format!("{prefix}/feed/stream"))
            .header("host", server.address.to_string())
            .header("authorization", format!("Bearer {}", server.token))
            .body(Body::empty())
            .unwrap();
        async move {
            let response = router.oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            response.into_body()
        }
    };
    let mut sa = stream(a).await;
    let mut sb = stream(b).await;
    let _ = sa.frame().await.unwrap().unwrap();
    let _ = sb.frame().await.unwrap().unwrap();
    server
        .projects
        .conversation("test-project", &aid)
        .unwrap()
        .owned
        .lock()
        .unwrap()
        .conversation
        .append(ChatMessage {
            id: "new-a".into(),
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: None,
            task_id: None,
            run_id: None,
            kind: MessageKind::Status,
            text: "A only".into(),
            delivery: MessageDelivery::Processed,
            recipient: None,
            turn_id: None,
            source_outbox: None,
            target_run: None,
        })
        .unwrap();
    crate::feed_stream::publish(&server.projects);
    let frame = tokio::time::timeout(Duration::from_secs(2), sa.frame())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .into_data()
        .unwrap();
    assert!(
        String::from_utf8(frame.to_vec())
            .unwrap()
            .contains("event: invalidate")
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(200), sb.frame())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn conversation_catalog_reads_closed_projects_and_rejects_cross_project_ids() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let (foreign, _) = conversation(&server, "first", "First Project team").await;
    let workspace = fixture.root.join("other-workspace");
    fs::create_dir(&workspace).unwrap();
    let (status, project) = request(
        &server,
        "POST",
        "/api/v1/projects",
        json!({"command_id":"register-other","workspace":workspace,"name":"Other Project"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{project}");
    let id = project["project_id"].as_str().unwrap();
    let base = format!("/api/v1/projects/{id}");
    let (status, team) = request(
        &server,
        "POST",
        &format!("{base}/conversations"),
        json!({"command_id":"first","name":"Other team"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{team}");
    let list = request(
        &server,
        "GET",
        &format!("{base}/conversations"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    assert!(
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|team| team["open"] == false)
    );
    let projects = request(&server, "GET", "/api/v1/projects", Value::Null)
        .await
        .1;
    let closed = projects["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|project| project["project_id"] == id)
        .unwrap();
    assert_eq!(closed["conversation_count"], 2);
    assert_eq!(closed["status"], "closed");
    assert_eq!(
        request(
            &server,
            "GET",
            &format!("{base}/conversations/{foreign}/materials"),
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    open(
        &server,
        &format!(
            "{base}/conversations/{}",
            team["conversation_id"].as_str().unwrap()
        ),
    )
    .await;
    // Opening a non-default team opens the real Project without manufacturing
    // or starting a second default controller.
    let projects = request(&server, "GET", "/api/v1/projects", Value::Null)
        .await
        .1;
    let active = projects["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|project| project["project_id"] == id)
        .unwrap();
    assert_eq!(active["conversation_count"], 2);
    assert_eq!(active["status"], "idle");
    assert_eq!(active["open"], true);
    assert_eq!(
        request(&server, "GET", &base, Value::Null).await.0,
        StatusCode::CONFLICT
    );
}
