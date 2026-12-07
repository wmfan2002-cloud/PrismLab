use super::*;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use tower::ServiceExt;

async fn ui(project: &LiveProject, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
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
    let response = router
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("host", address)
                .header("authorization", format!("Bearer {UI_TOKEN}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn task_detail(project: &LiveProject, base: &str) -> Value {
    let (status, body) = ui(project, "GET", base, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_task_revision_rework_and_acceptance_share_one_durable_task() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "manual-web").await;
    let prefix = "/api/v1/projects/manual-web";
    project.factory.finish("main");
    project.tick();
    let preview = ui(
        &project,
        "POST",
        &format!("{prefix}/coordinator/preview"),
        json!({"instance_id":null,"executor_ids":["worker"],"mode":"automatic"}),
    )
    .await
    .1;
    let (status, _) = ui(
        &project,
        "POST",
        &format!("{prefix}/coordinator"),
        json!({
            "command_id":"direct-mode","expected_version":preview["version"],"instance_id":null,
            "executor_ids":["worker"],"mode":"automatic",
            "handoff":{"expected_preview":preview,"note":"用户改为直接执行"},
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let base = format!("{prefix}/task-records/manual-task");
    let (status,created)=ui(&project,"POST",&format!("{prefix}/task-records"),json!({
        "command_id":"create-manual","task_id":"manual-task","requirements":requirement("r1 request"),
    })).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["task"]["coordinator_id"], Value::Null);
    assert_eq!(created["task"]["execution_actions"], json!(["dispatch"]));
    let dispatch = json!({"command_id":"dispatch-r1","expected_version":created["task"]["version"],"revision":1,"instance_id":"worker","reason":"User approved this task"});
    let (status, dispatched) = ui(
        &project,
        "POST",
        &format!("{base}/dispatch"),
        dispatch.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{dispatched}");
    assert_eq!(
        ui(&project, "POST", &format!("{base}/dispatch"), dispatch)
            .await
            .1,
        dispatched
    );
    project.tick();
    let response=project.bridge("worker",vec![tool(json!(1),"lab_submit",json!({
        "adopted_revision":1,"summary":"r1 result","artifacts":["r1.md"],"checks":["synthetic check"],"remaining_work":[],
    }))]).await;
    assert_eq!(result(&response[0])["applied"], true);
    project.factory.finish("worker");
    project.tick();
    let detail = task_detail(&project, &base).await;
    let (status,reviewed)=ui(&project,"POST",&format!("{base}/review"),json!({
        "command_id":"request-rework","expected_version":detail["version"],"revision":1,
        "submission_id":detail["current_review_candidate_id"],"outcome":"rework",
        "rationale":"Need a second comparison","assessments":[{"criterion_index":0,"verdict":"not_satisfied","evidence":[{"source":"user_confirmation","detail":"Missing comparison"}]}],
    })).await;
    assert_eq!(status, StatusCode::OK, "{reviewed}");
    assert_eq!(reviewed["task"]["reviews"][0]["outcome"], "rework");
    let (status,revised)=ui(&project,"POST",&format!("{base}/commands"),json!({
        "command_id":"revise-r2","expected_version":reviewed["task"]["version"],
        "action":{"type":"revise","expected_revision":1,"reason":"Add comparison","requirements":requirement("r2 request")},
    })).await;
    assert_eq!(status, StatusCode::OK, "{revised}");
    let old_card = ui(&project, "GET", &format!("{prefix}/tasks"), Value::Null)
        .await
        .1;
    assert_eq!(old_card["items"][0]["current_revision"], 2);
    assert_eq!(old_card["items"][0]["revision"], 1);
    assert_eq!(old_card["items"][0]["status"], "awaiting_authorization");
    // Submitted workers stay resident while awaiting review; tick closes the
    // review-closed rework Run and records its exit before dispatching rev 2.
    project.tick();
    let (status, again) = ui(
        &project,
        "POST",
        &format!("{base}/dispatch"),
        json!({
            "command_id":"dispatch-r2","expected_version":revised["task"]["version"],"revision":2,
            "instance_id":"worker","reason":"Retry the revised task",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    assert_ne!(again["run_id"], dispatched["run_id"]);
    let new_card = ui(&project, "GET", &format!("{prefix}/tasks"), Value::Null)
        .await
        .1;
    assert_eq!(new_card["items"][0]["revision"], 2);
    assert_eq!(new_card["items"][0]["submitted"], false);
    project.tick();
    project.bridge("worker",vec![tool(json!(1),"lab_submit",json!({
        "adopted_revision":2,"summary":"r2 result","artifacts":["r2.md"],"checks":["comparison added"],"remaining_work":[],
    }))]).await;
    project.factory.finish("worker");
    project.tick();
    let detail = task_detail(&project, &base).await;
    let (status,accepted)=ui(&project,"POST",&format!("{base}/review"),json!({
        "command_id":"accept-r2","expected_version":detail["version"],"revision":2,
        "submission_id":detail["current_review_candidate_id"],"outcome":"accepted","rationale":"Checked all requested work",
        "assessments":[{"criterion_index":0,"verdict":"satisfied","evidence":[{"source":"user_confirmation","detail":"Compared r2 output to criterion"}]}],
    })).await;
    assert_eq!(status, StatusCode::OK, "{accepted}");
    assert_eq!(accepted["task"]["status"], "completed");
    assert_eq!(accepted["task"]["runs"].as_array().unwrap().len(), 2);
    assert_eq!(accepted["task"]["submissions"][0]["summary"], "r1 result");
    assert_eq!(accepted["task"]["submissions"][1]["revision"], 2);
    assert_eq!(accepted["task"]["reviews"][1]["actor"]["kind"], "user");
    assert_eq!(
        project
            .state
            .owned
            .lock()
            .unwrap()
            .application
            .task_page(None, 256)
            .unwrap()
            .items
            .len(),
        1
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_messages_and_scoped_stop_preserve_parallel_project_work() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "scope-web").await;
    let prefix = "/api/v1/projects/scope-web";
    let response = project
        .bridge(
            "main",
            vec![tool(
                json!(1),
                "lab_dispatch",
                json!({"instance_id":"worker","requirements":requirement("independent work")}),
            )],
        )
        .await;
    let assigned = result(&response[0]);
    project.tick();
    let task = assigned["task_id"].as_str().unwrap();
    let run = assigned["run_id"].as_str().unwrap();
    let message_path = format!("{prefix}/tasks/{task}/messages");
    let (status,snapshot)=ui(&project,"POST",&message_path,json!({"command_id":"user-supplement","run_id":run,"text":"Use the already provided input only."})).await;
    assert_eq!(status, StatusCode::OK, "{snapshot}");
    let (_, page) = ui(&project, "GET", &message_path, Value::Null).await;
    let messages = page["items"].as_array().unwrap();
    assert!(messages.iter().any(|message| message["author"] == "user"
        && message["recipient"] == "worker"
        && message["delivery_applicable"] == true));
    assert!(
        messages
            .iter()
            .any(|message| message["author"] == "user" && message["recipient"] == "main")
    );
    let (status,stopped)=ui(&project,"POST",&format!("{prefix}/control"),json!({
        "command_id":"stop-main-only","expected_version":snapshot["version"],"action":"stop","scope":{"kind":"coordinator"},
    })).await;
    assert_eq!(status, StatusCode::OK, "{stopped}");
    project.tick();
    assert!(!project.factory.peer("worker").lock().unwrap().closed);
    assert_eq!(
        project.state.owned.lock().unwrap().state().unwrap().control,
        LabControl::Active
    );
    let before = project
        .state
        .owned
        .lock()
        .unwrap()
        .state()
        .unwrap()
        .version
        .to_string();
    let (status,invalid)=ui(&project,"POST",&format!("{prefix}/control"),json!({
        "command_id":"invalid-scope","expected_version":before,"action":"pause","scope":{"kind":"run","task_id":task,"run_id":run},
    })).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revision_authorization_delivery_and_adoption_are_three_observable_steps() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "revision-web").await;
    let prefix = "/api/v1/projects/revision-web";
    let response = project
        .bridge(
            "main",
            vec![tool(
                json!(1),
                "lab_dispatch",
                json!({"instance_id":"worker","requirements":requirement("r1 method")}),
            )],
        )
        .await;
    let assigned = result(&response[0]);
    project.tick();
    let task = assigned["task_id"].as_str().unwrap();
    let run = assigned["run_id"].as_str().unwrap();
    let base = format!("{prefix}/task-records/{task}");
    let before = task_detail(&project, &base).await;
    let (status,revised)=ui(&project,"POST",&format!("{base}/commands"),json!({
        "command_id":"revise-running","expected_version":before["version"],
        "action":{"type":"revise","expected_revision":1,"reason":"Change method","requirements":requirement("r2 method")},
    })).await;
    assert_eq!(status, StatusCode::OK, "{revised}");
    assert_eq!(
        revised["task"]["execution_actions"],
        json!(["deliver_revision"])
    );
    let body = json!({"command_id":"deliver-running","expected_version":revised["task"]["version"],"revision":2,"run_id":run,"reason":"Approve new requirements for the same worker"});
    let (status, authorized) = ui(
        &project,
        "POST",
        &format!("{base}/revision-delivery"),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{authorized}");
    assert_eq!(
        authorized["task"]["runs"][0]["authorized_revisions"],
        json!([1, 2])
    );
    assert_eq!(
        authorized["task"]["runs"][0]["pending_revision_authorizations"],
        json!([2])
    );
    assert_eq!(
        authorized["task"]["runs"][0]["delivered_revisions"],
        json!([1])
    );
    assert_eq!(authorized["task"]["execution_actions"], json!([]));
    assert_eq!(
        ui(&project, "POST", &format!("{base}/revision-delivery"), body)
            .await
            .1,
        authorized
    );
    project.factory.finish("worker");
    project.tick();
    let delivered = task_detail(&project, &base).await;
    assert_eq!(delivered["runs"][0]["delivered_revisions"], json!([1, 2]));
    assert!(
        !delivered["runs"][0]["adopted_revisions"]
            .as_array()
            .unwrap()
            .contains(&json!(2))
    );
    let response = project
        .bridge(
            "worker",
            vec![tool(json!(2), "lab_adopt_revision", json!({"revision":2}))],
        )
        .await;
    assert_ne!(response[0]["result"]["isError"], true, "{}", response[0]);
    let adopted = task_detail(&project, &base).await;
    assert!(
        adopted["runs"][0]["adopted_revisions"]
            .as_array()
            .unwrap()
            .contains(&json!(2))
    );
    assert_eq!(adopted["runs"].as_array().unwrap().len(), 1);
    assert_eq!(adopted["runs"][0]["id"], run);
    assert_eq!(
        adopted["runs"][0]["pending_revision_authorizations"],
        json!([])
    );
    project.close().await;
}
