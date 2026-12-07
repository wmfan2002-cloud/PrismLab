use super::*;
use axum::{
    body::Body,
    http::{Request, StatusCode},
    response::Response,
};
use http_body_util::BodyExt;
use tower::ServiceExt;

async fn request(
    project: &LiveProject,
    method: &str,
    path: &str,
    body: Value,
    authenticated: bool,
) -> Response {
    let address = project
        .endpoint
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap();
    let router =
        crate::projects::routes(project.projects.clone()).layer(middleware::from_fn_with_state(
            Security {
                host: address.into(),
                origin: format!("http://{address}"),
                token: Arc::new(UI_TOKEN.into()),
            },
            crate::security::protect,
        ));
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", address)
        .header("content-type", "application/json");
    if authenticated {
        request = request.header("authorization", format!("Bearer {UI_TOKEN}"));
    }
    router
        .oneshot(request.body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap()
}
async fn call(project: &LiveProject, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let response = request(project, method, path, body, true).await;
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}
fn note(id: &str, text: &str) -> Value {
    json!({"command_id":format!("create-{id}"),"material_id":id,"title":"Research record","category":"决定","tags":["science"],"content":{"kind":"markdown","text":text},"change_note":"Initial","origin":null,"inputs":[]})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn task_mutation_denial_delivery_failure_exposes_only_a_retry_of_the_recorded_denial() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "mutation-denial").await;
    let prefix = "/api/v1/projects/mutation-denial";
    {
        use prismlab_application::{Command, CommandRequest};
        project
            .state
            .owned
            .lock()
            .unwrap()
            .application
            .execute(
                UI_TOKEN,
                CommandRequest {
                    id: "create-mutation-task".into(),
                    task_id: TaskId::new("task").unwrap(),
                    expected_version: Some(0),
                    command: Command::Create {
                        coordinator: Some("main".into()),
                        requirements: serde_json::from_value(requirement("Original goal")).unwrap(),
                    },
                },
            )
            .unwrap();
    }
    let response = project.bridge("main", vec![tool(json!(1), "lab_revise_task", json!({
        "task_id":"task","expected_version":"1","expected_revision":1,
        "requirements":requirement("A protected goal change"),"reason":"Ask for a user decision"
    }))]).await;
    let proposed = result(&response[0]);
    let id = proposed["approval_id"].as_str().unwrap();
    let path = format!("{prefix}/approvals/{id}");
    let db = rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_mutation_feedback BEFORE INSERT ON messages WHEN NEW.id LIKE '%-task-mutation-feedback' BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    let (status, _) = call(
        &project,
        "POST",
        &path,
        json!({"command_id":"deny","decision":"deny"}),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let (status, snapshot) = call(&project, "GET", prefix, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let approval = &snapshot["pending_approvals"][0];
    assert_eq!(approval["recorded_decision"], "deny");
    assert_eq!(approval["allow_available"], false);
    assert_eq!(approval["deny_available"], true);
    assert_eq!(approval["execution_state"], Value::Null);
    assert_eq!(
        call(
            &project,
            "POST",
            &path,
            json!({"command_id":"late-allow","decision":"allow"})
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    db.execute_batch("DROP TRIGGER fail_mutation_feedback;")
        .unwrap();
    let retry = json!({"command_id":"retry-denial-after-reload","decision":"deny"});
    let (status, repaired) = call(&project, "POST", &path, retry.clone()).await;
    assert_eq!(status, StatusCode::OK, "{repaired}");
    assert_eq!(repaired["pending_approvals"], json!([]));
    assert_eq!(call(&project, "POST", &path, retry).await.0, StatusCode::OK);
    {
        let owner = project.state.owned.lock().unwrap();
        let saved = &owner.state().unwrap().approvals[id];
        assert_eq!(saved.decision, Some(false));
        assert_eq!(
            saved.payload["human_decisions"].as_array().unwrap().len(),
            1
        );
        assert_eq!(
            owner
                .application
                .task(&TaskId::new("task").unwrap())
                .unwrap()
                .task
                .revisions()
                .len(),
            1
        );
        assert_eq!(
            owner
                .conversation
                .messages(None, Some("task"), 256)
                .unwrap()
                .items
                .iter()
                .filter(|message| message.id.ends_with("-task-mutation-feedback"))
                .count(),
            1
        );
    }
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adding_material_counts_keeps_legacy_long_identity_task_cards_visible() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "material-long-ids").await;
    let task = TaskId::new("t".repeat(513)).unwrap();
    let run = "r".repeat(513);
    {
        use prismlab_application::{Command, CommandRequest, Target};
        let mut owner = project.state.owned.lock().unwrap();
        for (version, id, command) in [
            (
                0,
                "long-create",
                Command::Create {
                    coordinator: Some("main".into()),
                    requirements: serde_json::from_value(requirement("Legacy task")).unwrap(),
                },
            ),
            (
                1,
                "long-authorize",
                Command::Authorize {
                    authorization: "long-grant".into(),
                    revision: 1,
                    instance: "worker".into(),
                    target: Target::NewRun,
                },
            ),
            (
                2,
                "long-dispatch",
                Command::Dispatch {
                    run: run.clone(),
                    authorization: "long-grant".into(),
                    retry: None,
                },
            ),
        ] {
            owner
                .application
                .execute(
                    UI_TOKEN,
                    CommandRequest {
                        id: id.into(),
                        task_id: task.clone(),
                        expected_version: Some(version),
                        command,
                    },
                )
                .unwrap();
        }
    }
    let prefix = "/api/v1/projects/material-long-ids";
    let (status, cards) = call(&project, "GET", &format!("{prefix}/tasks"), Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{cards}");
    assert_eq!(cards["items"][0]["task_id"], task.as_str());
    assert_eq!(cards["items"][0]["material_count"], 0);
    assert_eq!(
        call(
            &project,
            "GET",
            &format!("{prefix}/tasks/{task}/materials"),
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &project,
            "GET",
            &format!("{prefix}/tasks/{task}/runs/{run}/materials"),
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn materials_http_creates_reads_revises_and_pages_actual_records() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "material-notes").await;
    let base = "/api/v1/projects/material-notes/materials";
    let (status, first) = call(&project, "POST", base, note("plan", "original plan")).await;
    assert_eq!(status, StatusCode::OK, "{first}");
    assert_eq!(first["version"], "1");
    assert_eq!(first["author"]["role"], "user");
    let mut update = note("plan", "revised plan");
    update.as_object_mut().unwrap().remove("material_id");
    update["command_id"] = json!("update-plan");
    update["expected_version"] = json!("1");
    let (status, second) = call(&project, "PUT", &format!("{base}/plan"), update.clone()).await;
    assert_eq!(status, StatusCode::OK, "{second}");
    assert_eq!(second["version"], "2");
    let (_, old) = call(
        &project,
        "GET",
        &format!("{base}/plan?version=1"),
        Value::Null,
    )
    .await;
    assert_eq!(old["content"]["text"], "original plan");
    assert_eq!(old["latest_version"], "2");
    update["command_id"] = json!("stale");
    assert_eq!(
        call(&project, "PUT", &format!("{base}/plan"), update)
            .await
            .0,
        StatusCode::CONFLICT
    );
    call(&project, "POST", base, note("result", "result")).await;
    let (_, page) = call(&project, "GET", &format!("{base}?limit=1"), Value::Null).await;
    assert_eq!(page["total"], 2);
    assert_eq!(page["next_after"], "plan");
    assert_eq!(page["items"][0]["content"]["text"], Value::Null);
    let (_, next) = call(
        &project,
        "GET",
        &format!("{base}?limit=1&after=plan"),
        Value::Null,
    )
    .await;
    assert_eq!(next["items"][0]["material_id"], "result");
    assert_eq!(next["next_after"], Value::Null);
    let (_, history) = call(
        &project,
        "GET",
        &format!("{base}/plan/versions?limit=1"),
        Value::Null,
    )
    .await;
    assert_eq!(history["items"][0]["version"], "2");
    assert_eq!(history["next_after"], "2");
    assert_eq!(
        call(&project, "GET", &format!("{base}?limit=0"), Value::Null)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn task_material_http_accepts_initial_zero_selection_and_freezes_dispatched_inputs() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "material-inputs").await;
    let prefix = "/api/v1/projects/material-inputs";
    assert_eq!(
        call(
            &project,
            "POST",
            &format!("{prefix}/materials"),
            note("plan", "Selected evidence")
        )
        .await
        .0,
        StatusCode::OK
    );
    let (status, created) = call(&project, "POST", &format!("{prefix}/task-records"), json!({
        "command_id":"create-task","task_id":"task","requirements":requirement("Read the selected evidence")
    })).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let route = format!("{prefix}/tasks/task/materials");
    let (status, empty) = call(&project, "GET", &route, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert_eq!(empty["version"], "0");
    let selection = json!({"command_id":"select-input","expected_task_version":empty["task_version"],
        "expected_version":"0","inputs":[{"material_id":"plan","version":"1"}]});
    let (status, chosen) = call(&project, "PUT", &route, selection.clone()).await;
    assert_eq!(status, StatusCode::OK, "{chosen}");
    assert_eq!(chosen["version"], "1");
    assert_eq!(chosen["inputs"][0]["content"]["text"], Value::Null);
    assert_eq!(
        call(&project, "PUT", &route, selection.clone()).await.1,
        chosen
    );
    let mut stale = selection;
    stale["command_id"] = json!("stale-input");
    assert_eq!(
        call(&project, "PUT", &route, stale).await.0,
        StatusCode::CONFLICT
    );
    let (status, dispatched) = call(
        &project,
        "POST",
        &format!("{prefix}/task-records/task/dispatch"),
        json!({
            "command_id":"dispatch-inputs","expected_version":chosen["task_version"],"revision":1,
            "instance_id":"worker","reason":"Execute with the selected evidence"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{dispatched}");
    let (_, frozen) = call(&project, "GET", &route, Value::Null).await;
    assert_eq!(frozen["editable"], false);
    assert_eq!(frozen["runs_total"], 1);
    let run = frozen["runs"][0]["run_id"].as_str().unwrap();
    let run_route = format!("{prefix}/tasks/task/runs/{run}/materials");
    let (status, run_view) = call(&project, "GET", &run_route, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{run_view}");
    assert_eq!(
        run_view["input_groups"][0]["inputs"][0]["material_id"],
        "plan"
    );
    assert_eq!(run_view["input_groups"][0]["inputs"][0]["version"], "1");
    assert_eq!(
        call(
            &project,
            "GET",
            &format!("{run_route}?input_before=0"),
            Value::Null
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        request(&project, "GET", &run_route, Value::Null, false)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_run_revision_http_keeps_independent_input_groups_and_separate_material_counts() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "material-revisions").await;
    let prefix = "/api/v1/projects/material-revisions";
    assert_eq!(
        call(
            &project,
            "POST",
            &format!("{prefix}/materials"),
            note("plan", "v1 evidence")
        )
        .await
        .0,
        StatusCode::OK
    );
    let mut update = note("plan", "v2 evidence");
    update.as_object_mut().unwrap().remove("material_id");
    update["command_id"] = json!("plan-v2");
    update["expected_version"] = json!("1");
    assert_eq!(
        call(&project, "PUT", &format!("{prefix}/materials/plan"), update)
            .await
            .0,
        StatusCode::OK
    );
    let (status, created) = call(
        &project,
        "POST",
        &format!("{prefix}/task-records"),
        json!({
            "command_id":"create-task","task_id":"task","requirements":requirement("Original study")
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let relation = format!("{prefix}/tasks/task/materials");
    assert_eq!(call(&project, "PUT", &relation, json!({
        "command_id":"select-r1","expected_task_version":created["task"]["version"],"expected_version":"0","inputs":[{"material_id":"plan","version":"1"}]
    })).await.0, StatusCode::OK);
    let (status, dispatched) = call(&project, "POST", &format!("{prefix}/task-records/task/dispatch"), json!({
        "command_id":"dispatch","expected_version":created["task"]["version"],"revision":1,"instance_id":"worker","reason":"Original study"
    })).await;
    assert_eq!(status, StatusCode::OK, "{dispatched}");
    project.tick();
    let response = project
        .bridge(
            "worker",
            vec![tool(json!(1), "lab_adopt_revision", json!({"revision":1}))],
        )
        .await;
    assert_eq!(result(&response[0])["adopted"], true);
    let (_, current) = call(
        &project,
        "GET",
        &format!("{prefix}/task-records/task"),
        Value::Null,
    )
    .await;
    let (status, revised) = call(&project, "POST", &format!("{prefix}/task-records/task/commands"), json!({
        "command_id":"revise","expected_version":current["version"],"action":{"type":"revise","expected_revision":1,"reason":"User updates the study","requirements":requirement("Refined study")}
    })).await;
    assert_eq!(status, StatusCode::OK, "{revised}");
    let (status, selected) = call(&project, "PUT", &relation, json!({
        "command_id":"select-r2","expected_task_version":revised["task"]["version"],"expected_version":"0","inputs":[{"material_id":"plan","version":"2"}]
    })).await;
    assert_eq!(status, StatusCode::OK, "{selected}");
    let run = selected["runs"][0]["run_id"].as_str().unwrap();
    let run_route = format!("{prefix}/tasks/task/runs/{run}/materials");
    let (status, revision) = call(&project, "POST", &format!("{prefix}/task-records/task/revision-delivery"), json!({
        "command_id":"deliver-r2","expected_version":revised["task"]["version"],"revision":2,"run_id":run,"reason":"Use refined evidence on the same Run"
    })).await;
    assert_eq!(status, StatusCode::OK, "{revision}");
    let (_, queued) = call(&project, "GET", &run_route, Value::Null).await;
    assert_eq!(queued["input_groups_total"], 2);
    assert_eq!(queued["input_groups"][0]["revision"], 2);
    assert_eq!(queued["input_groups"][0]["delivered_turn_id"], Value::Null);
    assert_eq!(queued["adopted_revision"], 1);
    project.factory.finish("worker");
    project.tick();
    let (_, delivered) = call(&project, "GET", &run_route, Value::Null).await;
    assert!(delivered["input_groups"][0]["delivered_turn_id"].is_string());
    let outputs = project.bridge("worker", vec![
        tool(json!(1), "lab_adopt_revision", json!({"revision":2})),
        tool(json!(2), "lab_material_adopt", json!({"inputs":[{"material_id":"plan","version":"2"}]})),
        tool(json!(3), "lab_material_write", json!({"material_id":"result","title":"Result","category":"结果","tags":[],"content":{"kind":"markdown","text":"r2 result"},"origin":null,"change_note":"Refined evidence","inputs":[{"material_id":"plan","version":"2"}]})),
    ]).await;
    assert_eq!(result(&outputs[2])["origin"]["revision"], 2);
    let (_, page) = call(&project, "GET", &run_route, Value::Null).await;
    assert_eq!(page["adopted_revision"], 2);
    assert_eq!(page["outputs_total"], 1);
    assert_eq!(page["outputs"][0]["has_origin"], true);
    assert!(page["outputs"][0].get("inputs").is_none());
    let (_, old) = call(
        &project,
        "GET",
        &format!("{run_route}?input_before=2"),
        Value::Null,
    )
    .await;
    assert_eq!(old["input_groups"][0]["revision"], 1);
    assert_eq!(old["input_groups"][0]["inputs"][0]["version"], "1");
    let (_, workers) = call(&project, "GET", &format!("{prefix}/tasks"), Value::Null).await;
    assert_eq!(workers["items"][0]["material_count"], 1);
    assert_eq!(workers["items"][0]["artifacts"], json!([]));
    assert_eq!(selected["runs_total"], 1);
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn material_content_streams_immutable_bytes_with_auth_and_safe_mime() {
    let fixture = Fixture::new();
    let source = fixture.root.join("workspace/metrics.csv");
    fs::write(&source, "method,value\na,1\n").unwrap();
    let project = LiveProject::start(&fixture, "material-files").await;
    let base = "/api/v1/projects/material-files/materials";
    let mut body = note("metrics", "");
    body["content"] = json!({"kind":"workspace_file","path":"metrics.csv"});
    let (status, view) = call(&project, "POST", base, body).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["content"]["file_name"], "metrics.csv");
    fs::write(&source, "replacement").unwrap();
    fs::remove_file(&source).unwrap();
    let route = format!("{base}/metrics/content?version=1");
    let response = request(&project, "GET", &route, Value::Null, true).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert_eq!(response.headers()["cache-control"], "no-store");
    assert!(
        response.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment;")
    );
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        "method,value\na,1\n"
    );
    assert_eq!(
        request(&project, "GET", &route, Value::Null, false)
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    fs::write(
        fixture.root.join("workspace/figure.svg"),
        "<svg onload='alert(1)'/>",
    )
    .unwrap();
    let mut body = note("figure", "");
    body["content"] = json!({"kind":"workspace_file","path":"figure.svg"});
    let (_, view) = call(&project, "POST", base, body).await;
    assert!(
        view["content"]["media_type"]
            .as_str()
            .unwrap()
            .starts_with("text/plain")
    );
    assert_eq!(view["content"]["preview"], "text");
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn material_http_rejects_private_paths_unknown_fields_and_unsnapshotted_link_content() {
    let fixture = Fixture::new();
    fs::write(
        fixture.root.join("workspace/.env"),
        "synthetic-private-config",
    )
    .unwrap();
    let project = LiveProject::start(&fixture, "material-errors").await;
    let base = "/api/v1/projects/material-errors/materials";
    let mut body = note("secret", "");
    body["content"] = json!({"kind":"workspace_file","path":".env"});
    let (status, error) = call(&project, "POST", base, body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(error["error"]["code"], "material_path_forbidden");
    let mut body = note("escape", "");
    body["content"] = json!({"kind":"workspace_file","path":"../outside"});
    assert_eq!(
        call(&project, "POST", base, body).await.0,
        StatusCode::BAD_REQUEST
    );
    let mut body = note("unknown", "");
    body["unexpected"] = json!(true);
    assert_eq!(
        call(&project, "POST", base, body).await.0,
        StatusCode::BAD_REQUEST
    );
    let mut body = note("paper", "");
    body["content"] = json!({"kind":"external_link","url":"https://example.com/paper"});
    assert_eq!(call(&project, "POST", base, body).await.0, StatusCode::OK);
    let (status, error) = call(
        &project,
        "GET",
        &format!("{base}/paper/content?version=1"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(error["error"]["code"], "material_content_unavailable");
    project.close().await;
}
