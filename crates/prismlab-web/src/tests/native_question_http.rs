//! Native user questions through the actual HTTP schema and durable owner.
use super::*;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use prismlab_host::{ChannelQuestionAnswer as Answer, ChannelQuestionInput as Input};
use tower::ServiceExt;

async fn call(project: &LiveProject, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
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

fn ask(project: &LiveProject, input: Input) -> String {
    let peer = project.factory.peer("main");
    let turn = peer.lock().unwrap().turns[0].clone();
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::QuestionRequested {
            turn_key: turn.clone(),
            request_id: "select-1".into(),
            question: "请选择这次验收的标记".into(),
            input,
        });
    project.tick();
    format!("{turn}:question:select-1")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_question_http_keeps_choice_shape_and_never_exposes_native_binding() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "native-question").await;
    let id = ask(
        &project,
        Input::Select {
            options: vec!["1. A — first".into(), "2. B — second".into()],
        },
    );
    let prefix = "/api/v1/projects/native-question";
    let (status, snapshot) = call(&project, "GET", prefix, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        snapshot["pending_questions"][0]["native"]["input"],
        json!({"kind":"select","options":["1. A — first","2. B — second"]})
    );
    assert_eq!(snapshot["pending_approvals"], json!([]));
    assert!(
        snapshot["question_history"][0]["native"]
            .get("binding")
            .is_none()
    );
    assert!(
        snapshot["question_history"][0]["native"]
            .get("request_id")
            .is_none()
    );
    let (_, feed) = call(
        &project,
        "GET",
        &format!("{prefix}/feed?scope=main"),
        Value::Null,
    )
    .await;
    assert!(
        feed["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["id"] == id
                && message["display_text"] == "提问：请选择这次验收的标记")
    );
    let path = format!("{prefix}/questions/{id}/answer");
    for body in [
        json!({"command_id":"invalid","text":"yes"}),
        json!({"command_id":"invalid","text":"1. A — first","cancel":true}),
        json!({"command_id":"invalid"}),
        json!({"command_id":"invalid","text":"1. A — first","sender":"main"}),
    ] {
        assert!(!call(&project, "POST", &path, body).await.0.is_success());
    }
    let body = json!({"command_id":"choice","text":"2. B — second"});
    let (status, snapshot) = call(&project, "POST", &path, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{snapshot}");
    assert_eq!(snapshot["pending_questions"], json!([]));
    assert_eq!(
        snapshot["question_history"][0]["native"]["response_delivery"],
        "queued"
    );
    assert_eq!(call(&project, "POST", &path, body).await.0, StatusCode::OK);
    assert_eq!(
        project.factory.peer("main").lock().unwrap().questions,
        [("select-1".into(), Answer::Select(1))]
    );
    assert_eq!(project.factory.peer("main").lock().unwrap().turns.len(), 1);
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_question_http_accepts_explicit_cancel_and_empty_native_input() {
    for cancel in [true, false] {
        let fixture = Fixture::new();
        let project = LiveProject::start(&fixture, "native-input").await;
        let id = ask(
            &project,
            Input::Input {
                placeholder: Some("1,3".into()),
            },
        );
        let body = if cancel {
            json!({"command_id":"response","cancel":true})
        } else {
            json!({"command_id":"response","text":""})
        };
        let (status, snapshot) = call(
            &project,
            "POST",
            &format!("/api/v1/projects/native-input/questions/{id}/answer"),
            body,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{snapshot}");
        assert_eq!(
            snapshot["question_history"][0]["native"]["cancelled"],
            cancel
        );
        assert_eq!(
            project.factory.peer("main").lock().unwrap().questions[0].1,
            if cancel {
                Answer::Cancel
            } else {
                Answer::Text(String::new())
            }
        );
        project.close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn closed_worker_native_questions_leave_history_not_a_pending_worker_card() {
    for end_turn in [false, true] {
        let fixture = Fixture::new();
        let project = LiveProject::start(&fixture, "worker-question-closure").await;
        let dispatch = result(&project.bridge("main", vec![tool(
            json!(1), "lab_dispatch", json!({"instance_id":"worker","requirements":requirement("Native question closure")}),
        )]).await[0]);
        project.tick();
        let task_id = dispatch["task_id"].as_str().unwrap();
        let peer = project.factory.peer("worker");
        let turn = peer.lock().unwrap().turns.last().unwrap().clone();
        peer.lock()
            .unwrap()
            .events
            .push_back(ChannelEvent::QuestionRequested {
                turn_key: turn.clone(),
                request_id: "worker-dialog".into(),
                question: "A worker question that will close unanswered".into(),
                input: Input::Input { placeholder: None },
            });
        project.tick();
        let prefix = "/api/v1/projects/worker-question-closure";
        let (_, snapshot) = call(&project, "GET", prefix, Value::Null).await;
        assert_eq!(snapshot["pending_questions"].as_array().unwrap().len(), 1);
        let id = snapshot["pending_questions"][0]["id"].clone();
        let (_, cards) = call(&project, "GET", &format!("{prefix}/tasks"), Value::Null).await;
        let worker = cards["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["task_id"] == task_id)
            .unwrap();
        assert_eq!(
            worker["pending_question"],
            "A worker question that will close unanswered"
        );
        peer.lock().unwrap().events.push_back(if end_turn {
            ChannelEvent::TurnEnded {
                turn_key: turn.clone(),
                outcome: ChannelTurnOutcome::Completed,
                usage: None,
            }
        } else {
            ChannelEvent::QuestionClosed {
                turn_key: turn.clone(),
                request_id: "worker-dialog".into(),
            }
        });
        project.tick();
        let (_, snapshot) = call(&project, "GET", prefix, Value::Null).await;
        assert_eq!(snapshot["pending_questions"], json!([]));
        let historical = snapshot["question_history"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["id"] == id)
            .unwrap();
        assert!(historical["closed_reason"].is_string());
        assert!(historical["answer"].is_null());
        let (_, cards) = call(&project, "GET", &format!("{prefix}/tasks"), Value::Null).await;
        let worker = cards["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["task_id"] == task_id)
            .unwrap();
        assert!(worker["pending_question"].is_null());
        assert_eq!(
            worker["turn_state"],
            if end_turn { "completed" } else { "running" }
        );
        project.close().await;
    }
}
