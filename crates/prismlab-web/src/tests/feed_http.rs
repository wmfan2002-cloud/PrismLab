//! Agent console feed over the real routes, security layer, owner and stores.
//! Native frames come from the synthetic channel; nothing calls an Agent.

use super::*;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use prismlab_collaboration::{ChatMessage, ChatTurn, MessageDelivery};
use prismlab_host::{ChannelPlanStep, ChannelPlanStepStatus};
use tower::ServiceExt;

const PROJECT: &str = "/api/v1/projects/feed-project";

async fn call(project: &LiveProject, path: &str, headers: &[(&str, &str)]) -> (StatusCode, Value) {
    let address = project
        .endpoint
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap()
        .to_owned();
    let router =
        crate::projects::routes(project.projects.clone()).layer(middleware::from_fn_with_state(
            Security {
                host: address.clone(),
                origin: format!("http://{address}"),
                token: Arc::new(UI_TOKEN.into()),
            },
            crate::security::protect,
        ));
    let mut request = Request::builder()
        .method("GET")
        .uri(path)
        .header("host", &address);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = router
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

const AUTH: (&str, &str) = (
    "authorization",
    "Bearer synthetic-browser-token-not-a-bridge-capability",
);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn native_activity_time_is_exposed_for_the_exact_turn_and_text_only_run() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "feed-project").await;
    let turn = main_turn(&project);
    let initial = get(&project, &format!("{PROJECT}/feed")).await;
    let live = initial["turns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == turn)
        .unwrap();
    assert!(live["last_activity_at_ms"].is_u64());
    assert_eq!(live["last_activity_at_ms"], live["started_at_ms"]);

    push(
        &project,
        vec![ChannelEvent::AssistantText {
            turn_key: turn.clone(),
            message_id: "clock-text".into(),
            text: "A native streaming reply".into(),
            delta: true,
        }],
    );
    let update = get(
        &project,
        &format!("{PROJECT}/feed?since={}", initial["rev"].as_str().unwrap()),
    )
    .await;
    let live = update["turns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == turn)
        .unwrap();
    assert!(
        live["last_activity_at_ms"].as_u64().unwrap() >= live["started_at_ms"].as_u64().unwrap()
    );

    seed_turn(
        &project,
        "text-only-executor",
        MessageAuthor::Executor,
        Some("text-only-run"),
    );
    let before = get(&project, &format!("{PROJECT}/feed")).await;
    push(
        &project,
        vec![ChannelEvent::AssistantText {
            turn_key: "text-only-executor".into(),
            message_id: "text".into(),
            text: "Executor is still streaming".into(),
            delta: true,
        }],
    );
    let update = get(
        &project,
        &format!("{PROJECT}/feed?since={}", before["rev"].as_str().unwrap()),
    )
    .await;
    let run = update["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["run_id"] == "text-only-run")
        .unwrap();
    assert!(run["last_activity_at_ms"].is_u64());
    assert_eq!(run["turn_state"], "running");
    assert!(run["latest_activity"].is_null());
    assert!(!update.to_string().contains("Executor is still streaming"));
    project.close().await;
}

async fn get(project: &LiveProject, path: &str) -> Value {
    let (status, body) = call(project, path, &[AUTH]).await;
    assert_eq!(status, StatusCode::OK, "{path}: {body}");
    body
}

fn main_turn(project: &LiveProject) -> String {
    project
        .factory
        .peer("main")
        .lock()
        .unwrap()
        .turns
        .last()
        .unwrap()
        .clone()
}

fn push(project: &LiveProject, events: Vec<ChannelEvent>) {
    project
        .factory
        .peer("main")
        .lock()
        .unwrap()
        .events
        .extend(events);
    project.tick();
}

fn observed(turn: &str, item: &str, name: &str, completed: bool, payload: Value) -> ChannelEvent {
    ChannelEvent::ToolObserved {
        turn_key: turn.into(),
        item_id: item.into(),
        name: name.into(),
        completed,
        payload,
        duration_ms: completed.then_some(42),
    }
}

fn path_id(id: &str) -> String {
    id.replace(':', "%3A")
}

/// Seeds a stored native turn without a channel, as a historical record.
fn seed_turn(project: &LiveProject, id: &str, role: MessageAuthor, run: Option<&str>) {
    let mut owner = project.state.owned.lock().unwrap();
    let instance = if run.is_some() { "worker" } else { "main" };
    owner
        .conversation
        .append(ChatMessage {
            id: format!("{id}-input"),
            sequence: 0,
            author: MessageAuthor::User,
            instance_id: None,
            task_id: run.map(|_| "task-feed".into()),
            run_id: run.map(str::to_owned),
            kind: MessageKind::Text,
            text: format!("input of {id}"),
            delivery: MessageDelivery::Queued,
            turn_id: None,
            recipient: Some(instance.into()),
            source_outbox: None,
            target_run: None,
        })
        .unwrap();
    owner
        .conversation
        .begin_turn(&ChatTurn {
            id: id.into(),
            instance_id: instance.into(),
            session_id: format!("session-{id}"),
            attempt_id: "attempt".into(),
            role,
            task_id: run.map(|_| "task-feed".into()),
            run_id: run.map(str::to_owned),
            revision: run.map(|_| 1),
            messages: vec![format!("{id}-input")],
            redelivered: vec![],
            state: TurnState::Writing,
            native_turn_id: None,
            summary_only: false,
            last_activity_at_ms: None,
            context: None,
            continuation_of: None,
            auto_continued_by: None,
        })
        .unwrap();
    owner
        .conversation
        .update_turn(id, TurnState::Running, None)
        .unwrap();
}

fn finish_seeded(project: &LiveProject, id: &str) {
    project
        .state
        .owned
        .lock()
        .unwrap()
        .conversation
        .update_turn(id, TurnState::Completed, None)
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn feed_routes_keep_authentication_origin_and_input_rules() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "feed-project").await;
    let paths = [
        format!("{PROJECT}/feed"),
        format!("{PROJECT}/activities/act%3Aturn%3Aitem"),
        format!("{PROJECT}/activities/act%3Aturn%3Aitem/details/d1"),
    ];
    for path in &paths {
        let (status, body) = call(&project, path, &[]).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(body["error"]["code"], "authentication_required");
        let (status, _) = call(&project, path, &[AUTH, ("origin", "https://evil.example")]).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        let (status, _) = call(&project, path, &[AUTH, ("sec-fetch-site", "cross-site")]).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
    for query in [
        "scope=run",
        "scope=run&task=task-feed",
        "scope=run&run=run-feed",
        "scope=main&task=task-feed",
        "task=task-feed&run=run-feed",
        "scope=other",
        "scope=run&task=a%20b&run=run-feed",
        "since=1&before=2",
        "since=01",
        "since=-1",
        "before=x",
        "limit=0",
        "limit=501",
        "limit=70000",
        "limit=many",
        "after=1",
    ] {
        let (status, body) = call(&project, &format!("{PROJECT}/feed?{query}"), &[AUTH]).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}: {body}");
        assert_eq!(body["error"]["code"], "invalid_request", "{query}");
    }
    for path in [
        "/api/v1/projects/missing-project/feed".to_owned(),
        "/api/v1/projects/missing-project/activities/act%3Ax".to_owned(),
        "/api/v1/projects/missing-project/activities/act%3Ax/details/d1".to_owned(),
        format!("{PROJECT}/activities/act%3Anone%3Aitem"),
        format!("{PROJECT}/activities/act%3Anone%3Aitem/details/d1"),
    ] {
        let (status, body) = call(&project, &path, &[AUTH]).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
        assert_eq!(body["error"]["code"], "not_found");
    }
    let (status, body) = call(&project, &format!("{PROJECT}/activities/a%20b"), &[AUTH]).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(body["error"]["code"], "invalid_request");
    let empty = get(
        &project,
        &format!("{PROJECT}/feed?scope=run&task=task-feed&run=run-feed"),
    )
    .await;
    assert_eq!(empty["turns"], json!([]));
    assert_eq!(empty["runs"], json!([]));
    assert_eq!(empty["history_before"], Value::Null);
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn feed_projects_redacted_activities_and_returns_in_place_updates_by_revision() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "feed-project").await;
    let turn = main_turn(&project);
    push(
        &project,
        vec![
            ChannelEvent::AssistantText {
                turn_key: turn.clone(),
                message_id: "text".into(),
                text: "我先看一下".into(),
                delta: true,
            },
            observed(&turn, "read-env", "Read", false, json!({"type":"tool_use","input":{"file_path":"D:/work/.env"}})),
            observed(&turn, "read-env", "Read", true, json!({"type":"tool_result","content":"ENV_FILE_SECRET_1"})),
            observed(&turn, "cmd", "commandExecution", false, json!({"type":"commandExecution","command":"cargo test","cwd":"D:/work","status":"inProgress"})),
            ChannelEvent::ToolOutput {
                turn_key: turn.clone(),
                item_id: "cmd".into(),
                name: "commandExecution".into(),
                text: "running 3 tests\nDEPLOY_KEY=ASSIGNED_SECRET_2\nAuthorization: Bearer HEADER_SECRET_3\n-----BEGIN RSA PRIVATE KEY-----\nKEY_BODY_SECRET_4\n-----END RSA PRIVATE KEY-----\nfetch https://user:URL_SECRET_5@example.com/repo\ntest ok\n".into(),
                delta: true,
            },
            observed(&turn, "patch", "fileChange", true, json!({"type":"fileChange","status":"completed","changes":[
                {"path":"src/feed.rs","kind":{"type":"update","move_path":null},"diff":"@@ -1 +1,2 @@\n fn feed() {}\n+API_TOKEN=DIFF_SECRET_6\n+let limit = 500;\n"},
                {"path":".env","kind":{"type":"update","move_path":null},"diff":"+PRIVATE=ENV_DIFF_SECRET_7"}
            ]})),
        ],
    );
    let page = get(&project, &format!("{PROJECT}/feed")).await;
    let text = page.to_string();
    for secret in [
        "ENV_FILE_SECRET_1",
        "ASSIGNED_SECRET_2",
        "HEADER_SECRET_3",
        "KEY_BODY_SECRET_4",
        "URL_SECRET_5",
        "DIFF_SECRET_6",
        "ENV_DIFF_SECRET_7",
    ] {
        assert!(!text.contains(secret), "{secret} leaked into the feed");
    }
    assert!(page["rev"].is_string() && page["history_before"].is_null() && page["more"] == false);
    let turns = page["turns"].as_array().unwrap();
    let live = turns.iter().find(|item| item["id"] == turn).unwrap();
    assert_eq!(live["state"], "running");
    assert_eq!(live["role"], "coordinator");
    assert!(live["started_at_ms"].is_u64() && live["ended_at_ms"].is_null());
    assert_eq!(
        (live["usage"].clone(), live["error"].clone()),
        (Value::Null, Value::Null)
    );
    let messages = page["messages"].as_array().unwrap();
    let streamed = messages
        .iter()
        .find(|item| item["id"] == format!("{turn}:text"))
        .unwrap();
    assert_eq!(streamed["text"], "我先看一下");
    assert!(streamed["rev"].is_string() && streamed["observed_at_ms"].is_u64());
    assert!(messages.iter().all(|item| item["kind"] != "tool"));
    let activities = page["activities"].as_array().unwrap();
    let ids = activities
        .iter()
        .map(|item| item["id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    assert_eq!(
        ids,
        [
            format!("act:{turn}:read-env"),
            format!("act:{turn}:cmd"),
            format!("act:{turn}:patch")
        ]
    );
    // Orders interleave text and activities from one sequence.
    let number = |value: &Value| value.as_str().unwrap().parse::<u64>().unwrap();
    assert!(number(&streamed["sequence"]) < number(&activities[0]["order"]));
    let read = &activities[0];
    assert_eq!(read["kind"], "read");
    assert_eq!(read["status"], "completed");
    assert_eq!(read["flags"]["private_file"], true);
    assert_eq!(read["summary"], "D:/work/.env");
    assert_eq!(read["duration"], json!({"ms":42,"source":"native"}));
    assert!(read.get("output").is_none() && read.get("details").is_none());
    let command = &activities[1];
    assert_eq!(
        (command["kind"].clone(), command["status"].clone()),
        (json!("command"), json!("started"))
    );
    assert_eq!(
        command["input"],
        json!([{"label":"命令","value":"cargo test","hidden":false}])
    );
    assert_eq!(command["cwd"], "D:/work");
    assert_eq!(command["duration"], Value::Null);
    let preview = &command["output_preview"];
    assert!(
        preview["text"]
            .as_str()
            .unwrap()
            .starts_with("running 3 tests\n")
    );
    assert!(preview["text"].as_str().unwrap().ends_with("test ok\n"));
    assert_eq!(preview["truncated"], false);
    let patch = &activities[2];
    assert_eq!(patch["summary"], "2 个文件");
    assert_eq!(
        patch["files"],
        json!([
            {"path":"src/feed.rs","hidden":false,"change":"modified","additions":2,"deletions":0,"detail_id":"d1"},
            {"path":".env","hidden":true,"change":"modified","additions":null,"deletions":null,"detail_id":null}
        ])
    );
    assert_eq!(patch["plan"], Value::Null);
    assert_eq!(patch["approval_id"], Value::Null);
    let full = get(
        &project,
        &format!(
            "{PROJECT}/activities/{}",
            path_id(&format!("act:{turn}:cmd"))
        ),
    )
    .await;
    assert!(full.get("output_preview").is_none());
    assert_eq!(full["output"]["tail"], "");
    assert_eq!(full["output"]["omitted_bytes"], 0);
    assert_eq!(full["output"]["truncated"], false);
    assert_eq!(
        full["output"]["total_bytes"],
        full["output"]["head"].as_str().unwrap().len()
    );
    assert_eq!(full["details"], json!([]));
    let patch_id = format!("act:{turn}:patch");
    let full_patch = get(&project, &format!("{PROJECT}/activities/{patch_id}")).await;
    assert_eq!(full_patch["details"][0]["id"], "d1");
    assert_eq!(full_patch["details"][0]["kind"], "diff");
    assert_eq!(full_patch["output"], Value::Null);
    let diff = get(
        &project,
        &format!("{PROJECT}/activities/{}/details/d1", path_id(&patch_id)),
    )
    .await;
    assert_eq!(diff["kind"], "diff");
    assert_eq!(diff["file_path"], "src/feed.rs");
    assert_eq!(diff["truncated"], false);
    assert!(
        diff["text"]
            .as_str()
            .unwrap()
            .starts_with("--- a/src/feed.rs\n+++ b/src/feed.rs\n@@ -1 +1,2 @@\n")
    );
    assert!(diff["text"].as_str().unwrap().contains("+let limit = 500;"));
    let (status, _) = call(
        &project,
        &format!("{PROJECT}/activities/{}/details/d2", path_id(&patch_id)),
        &[AUTH],
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    for body in [&full, &full_patch, &diff] {
        let text = body.to_string();
        for secret in [
            "ASSIGNED_SECRET_2",
            "HEADER_SECRET_3",
            "KEY_BODY_SECRET_4",
            "URL_SECRET_5",
            "DIFF_SECRET_6",
            "ENV_DIFF_SECRET_7",
        ] {
            assert!(!text.contains(secret), "{secret} leaked into a detail");
        }
    }
    // In-place updates come back once, with a newer revision.
    let since = page["rev"].as_str().unwrap().to_owned();
    push(
        &project,
        vec![
            ChannelEvent::AssistantText {
                turn_key: turn.clone(),
                message_id: "text".into(),
                text: "项目结构。".into(),
                delta: true,
            },
            ChannelEvent::ToolOutput {
                turn_key: turn.clone(),
                item_id: "cmd".into(),
                name: "commandExecution".into(),
                text: "test result: ok\n".into(),
                delta: true,
            },
        ],
    );
    let changed = get(&project, &format!("{PROJECT}/feed?since={since}")).await;
    assert!(changed.get("history_before").is_none());
    assert_eq!(changed["more"], false);
    assert_eq!(changed["messages"].as_array().unwrap().len(), 1);
    assert_eq!(changed["messages"][0]["text"], "我先看一下项目结构。");
    assert_eq!(changed["activities"].as_array().unwrap().len(), 1);
    let updated = &changed["activities"][0];
    assert_eq!(updated["order"], command["order"]);
    let newer = |value: &Value| {
        value["rev"].as_str().unwrap().parse::<u64>().unwrap() > since.parse::<u64>().unwrap()
    };
    assert!(newer(updated) && newer(&changed["messages"][0]));
    assert!(
        updated["output_preview"]["text"]
            .as_str()
            .unwrap()
            .ends_with("test result: ok\n")
    );
    let quiet = get(
        &project,
        &format!("{PROJECT}/feed?since={}", changed["rev"].as_str().unwrap()),
    )
    .await;
    assert_eq!(quiet["rev"], changed["rev"]);
    assert_eq!(
        (
            quiet["messages"].clone(),
            quiet["activities"].clone(),
            quiet["turns"].clone()
        ),
        (json!([]), json!([]), json!([]))
    );
    // A limit splits a long backlog; `more` asks for the rest at once.
    let first = get(&project, &format!("{PROJECT}/feed?since=0&limit=2")).await;
    assert_eq!(first["more"], true);
    let count = |page: &Value| {
        ["messages", "activities", "turns"]
            .iter()
            .map(|key| page[*key].as_array().unwrap().len())
            .sum::<usize>()
    };
    assert_eq!(count(&first), 2);
    let rest = get(
        &project,
        &format!(
            "{PROJECT}/feed?since={}&limit=500",
            first["rev"].as_str().unwrap()
        ),
    )
    .await;
    assert_eq!(rest["more"], false);
    assert_eq!(
        count(&first) + count(&rest),
        count(&get(&project, &format!("{PROJECT}/feed?since=0&limit=500")).await)
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn main_scope_shows_run_cards_and_run_scope_shows_executor_detail() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "feed-project").await;
    let turn = main_turn(&project);
    seed_turn(
        &project,
        "turn-exec",
        MessageAuthor::Executor,
        Some("run-feed"),
    );
    push(
        &project,
        vec![
            observed(
                &turn,
                "dispatch",
                "mcpToolCall",
                true,
                json!({"type":"mcpToolCall","server":"prismlab","tool":"lab_dispatch","status":"completed","arguments":{"instance_id":"worker","requirements":{"goal":"复核检索实验"}}}),
            ),
            observed(
                "turn-exec",
                "todo",
                "TodoWrite",
                false,
                json!({"type":"tool_use","input":{"todos":[{"content":"复现失败用例","status":"in_progress"}]}}),
            ),
            observed(
                "turn-exec",
                "pytest",
                "Bash",
                false,
                json!({"type":"tool_use","input":{"command":"pytest -k recall"}}),
            ),
            ChannelEvent::AssistantText {
                turn_key: "turn-exec".into(),
                message_id: "text".into(),
                text: "开始复核。".into(),
                delta: false,
            },
        ],
    );
    let main = get(&project, &format!("{PROJECT}/feed")).await;
    assert!(
        main["turns"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["role"] == "coordinator")
    );
    assert!(
        main["activities"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["role"] == "coordinator")
    );
    assert!(
        main["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["id"] != "turn-exec:text")
    );
    let dispatch = main["activities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "lab_tool")
        .unwrap();
    assert_eq!(dispatch["summary"], "复核检索实验");
    let runs = main["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0]["task_id"], "task-feed");
    assert_eq!(runs[0]["run_id"], "run-feed");
    assert_eq!(runs[0]["instance_id"], "worker");
    assert_eq!(runs[0]["turn_state"], "running");
    assert!(runs[0]["active_since_ms"].is_u64());
    assert_eq!(runs[0]["latest_activity"]["id"], "act:turn-exec:pytest");
    assert!(runs[0]["latest_activity"].get("output_preview").is_some());
    let run = get(
        &project,
        &format!("{PROJECT}/feed?scope=run&task=task-feed&run=run-feed&limit=50"),
    )
    .await;
    assert_eq!(run["runs"], json!([]));
    assert_eq!(run["turns"].as_array().unwrap().len(), 1);
    assert_eq!(run["turns"][0]["role"], "executor");
    assert_eq!(run["turns"][0]["revision"], 1);
    let plan = &run["activities"][0];
    assert_eq!(plan["kind"], "plan");
    assert_eq!(
        plan["plan"],
        json!([{"text":"复现失败用例","status":"in_progress"}])
    );
    assert_eq!(run["activities"][1]["status"], "started");
    assert!(
        run["messages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["id"] == "turn-exec:text")
    );
    finish_seeded(&project, "turn-exec");
    let since = get(
        &project,
        &format!("{PROJECT}/feed?since={}", main["rev"].as_str().unwrap()),
    )
    .await;
    let card = &since["runs"][0];
    assert_eq!(card["turn_state"], "completed");
    assert_eq!(card["latest_activity"]["status"], "unresolved");
    let ended = get(
        &project,
        &format!(
            "{PROJECT}/feed?scope=run&task=task-feed&run=run-feed&since={}",
            main["rev"].as_str().unwrap()
        ),
    )
    .await;
    assert!(ended["turns"][0]["ended_at_ms"].is_u64());
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn before_pages_back_through_twenty_turn_windows() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "feed-project").await;
    let live = main_turn(&project);
    for n in 1..=25 {
        let id = format!("turn-history-{n:02}");
        seed_turn(&project, &id, MessageAuthor::Coordinator, None);
        finish_seeded(&project, &id);
    }
    let latest = get(&project, &format!("{PROJECT}/feed")).await;
    let turns = |page: &Value| {
        page["turns"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let window = turns(&latest);
    assert_eq!(window.len(), 20);
    assert_eq!(window[0], "turn-history-06");
    assert_eq!(window[19], "turn-history-25");
    let cursor = latest["history_before"].as_str().unwrap().to_owned();
    assert_eq!(latest["messages"][0]["sequence"], cursor);
    let older = get(&project, &format!("{PROJECT}/feed?before={cursor}")).await;
    let history = turns(&older);
    assert_eq!(history.len(), 6);
    assert_eq!(history[0], live);
    assert_eq!(history[5], "turn-history-05");
    assert_eq!(older["history_before"], Value::Null);
    assert_eq!(older["more"], false);
    assert_eq!(older["rev"], latest["rev"]);
    let small = get(&project, &format!("{PROJECT}/feed?before={cursor}&limit=3")).await;
    assert_eq!(turns(&small), ["turn-history-04", "turn-history-05"]);
    assert_eq!(small["history_before"], small["turns"][0]["order"]);
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reasoning_plan_and_upstream_usage_fill_existing_feed_fields() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "feed-project").await;
    let turn = main_turn(&project);
    push(
        &project,
        vec![
            ChannelEvent::Reasoning {
                turn_key: turn.clone(),
                item_id: "thought".into(),
                text: "先检查公开的输入。\nACCESS_TOKEN=REASONING_SECRET\n".into(),
                delta: true,
                completed: false,
            },
            ChannelEvent::PlanUpdated {
                turn_key: turn.clone(),
                steps: vec![ChannelPlanStep {
                    text: "核对接口".into(),
                    status: ChannelPlanStepStatus::InProgress,
                }],
            },
            ChannelEvent::UsageUpdated {
                turn_key: turn.clone(),
                usage: json!({"source":"upstream","scope":"last_request","input_includes_cache":true,"input_tokens":1200,"output_tokens":null,"cost_usd":null}),
            },
        ],
    );
    let page = get(&project, &format!("{PROJECT}/feed")).await;
    let live = page["turns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == turn)
        .unwrap();
    assert_eq!(
        live["usage"],
        json!({"source":"upstream","scope":"last_request","input_includes_cache":true,"input_tokens":1200,"output_tokens":null,"cost_usd":null,"session_cost_usd":null,"cost_source":"unknown"})
    );
    assert_eq!(live["state"], "running");
    let activities = page["activities"].as_array().unwrap();
    assert_eq!(activities.len(), 2);
    let reasoning = activities
        .iter()
        .find(|item| item["kind"] == "reasoning")
        .unwrap();
    let plan = activities
        .iter()
        .find(|item| item["kind"] == "plan")
        .unwrap();
    assert_eq!(
        plan["plan"],
        json!([{"text":"核对接口","status":"in_progress"}])
    );
    assert!(reasoning["plan"].is_null() && reasoning["approval_id"].is_null());
    assert!(
        reasoning["output_preview"]["text"]
            .as_str()
            .unwrap()
            .contains("先检查公开的输入。")
    );
    assert_eq!(reasoning["output_preview"]["truncated"], false);
    assert!(!page.to_string().contains("REASONING_SECRET"));
    assert!(page["messages"].as_array().unwrap().iter().all(|message| {
        !message["text"]
            .as_str()
            .unwrap()
            .contains("先检查公开的输入。")
    }));
    let reasoning_id = reasoning["id"].as_str().unwrap();
    let full = get(
        &project,
        &format!("{PROJECT}/activities/{}", path_id(reasoning_id)),
    )
    .await;
    let reference = &full["details"][0];
    assert_eq!(reference["kind"], "reasoning");
    assert_eq!(reference["file_path"], Value::Null);
    let detail_path = format!(
        "{PROJECT}/activities/{}/details/{}",
        path_id(reasoning_id),
        reference["id"].as_str().unwrap()
    );
    let detail = get(&project, &detail_path).await;
    assert_eq!(detail["kind"], "reasoning");
    assert_eq!(detail["text"], reasoning["output_preview"]["text"]);
    assert_eq!(detail["truncated"], false);
    assert!(!detail.to_string().contains("REASONING_SECRET"));

    let since = page["rev"].as_str().unwrap();
    push(
        &project,
        vec![
            ChannelEvent::Reasoning {
                turn_key: turn.clone(),
                item_id: "thought".into(),
                text: "安全的推理内容。\n".repeat(4000),
                delta: false,
                completed: false,
            },
            ChannelEvent::PlanUpdated {
                turn_key: turn.clone(),
                steps: vec![
                    ChannelPlanStep {
                        text: "核对接口".into(),
                        status: ChannelPlanStepStatus::Completed,
                    },
                    ChannelPlanStep {
                        text: "运行合成测试".into(),
                        status: ChannelPlanStepStatus::Pending,
                    },
                ],
            },
            ChannelEvent::UsageUpdated {
                turn_key: turn.clone(),
                usage: json!({"source":"upstream","scope":"last_request","input_includes_cache":true,"input_tokens":1200,"output_tokens":300,"cost_usd":null}),
            },
        ],
    );
    let changed = get(&project, &format!("{PROJECT}/feed?since={since}")).await;
    assert_eq!(changed["activities"].as_array().unwrap().len(), 2);
    let updated_reasoning = changed["activities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "reasoning")
        .unwrap();
    let updated_plan = changed["activities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "plan")
        .unwrap();
    assert_eq!(updated_reasoning["id"], reasoning["id"]);
    assert_eq!(updated_reasoning["order"], reasoning["order"]);
    assert_eq!(updated_reasoning["output_preview"]["truncated"], true);
    assert!(
        updated_reasoning["output_preview"]["text"]
            .as_str()
            .unwrap()
            .len()
            <= 8 * 1024
    );
    assert_eq!(updated_plan["id"], plan["id"]);
    assert_eq!(updated_plan["order"], plan["order"]);
    assert_eq!(updated_plan["plan"][0]["status"], "completed");
    assert_eq!(updated_plan["plan"][1]["status"], "pending");
    assert_eq!(
        changed["turns"][0]["usage"],
        json!({"source":"upstream","scope":"last_request","input_includes_cache":true,"input_tokens":1200,"output_tokens":300,"cost_usd":null,"session_cost_usd":null,"cost_source":"unknown"})
    );
    let bounded = get(&project, &detail_path).await;
    let text = bounded["text"].as_str().unwrap();
    assert!(!text.is_empty() && text.len() <= 32 * 1024);
    assert_eq!(bounded["truncated"], true);
    assert!(text.contains("[中间内容已省略]"));
    assert!(!text.contains("先检查公开的输入。"));

    let since = changed["rev"].as_str().unwrap();
    push(
        &project,
        vec![ChannelEvent::TurnEnded {
            turn_key: turn.clone(),
            outcome: ChannelTurnOutcome::Completed,
            usage: None,
        }],
    );
    let ended = get(&project, &format!("{PROJECT}/feed?since={since}")).await;
    assert_eq!(ended["turns"][0]["state"], "completed");
    assert_eq!(ended["turns"][0]["usage"], changed["turns"][0]["usage"]);
    let plan = ended["activities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "plan")
        .unwrap();
    assert_eq!(plan["plan"][1]["status"], "pending");
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn turn_ended_usage_keeps_unknown_fields_null_and_real_zero_values() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "feed-project").await;
    let turn = main_turn(&project);
    let before = get(&project, &format!("{PROJECT}/feed")).await;
    assert_eq!(before["turns"][0]["usage"], Value::Null);
    push(
        &project,
        vec![ChannelEvent::TurnEnded {
            turn_key: turn,
            outcome: ChannelTurnOutcome::Completed,
            usage: Some(
                json!({"scope":"turn_total","input_includes_cache":false,"tokens":{"input_tokens":5,"output_tokens":0},"cost_usd":null}),
            ),
        }],
    );
    let ended = get(
        &project,
        &format!("{PROJECT}/feed?since={}", before["rev"].as_str().unwrap()),
    )
    .await;
    assert_eq!(ended["turns"][0]["state"], "completed");
    assert_eq!(
        ended["turns"][0]["usage"],
        json!({"source":"upstream","scope":"turn_total","input_includes_cache":false,"input_tokens":5,"output_tokens":0,"cost_usd":null,"session_cost_usd":null,"cost_source":"unknown"})
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn overlong_reasoning_line_marks_truncation_without_counting_hidden_raw_bytes() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "feed-project").await;
    let turn = main_turn(&project);
    push(
        &project,
        vec![
            ChannelEvent::Reasoning {
                turn_key: turn.clone(),
                item_id: "long-line".into(),
                text: "x".repeat(64 * 1024 + 1),
                delta: true,
                completed: false,
            },
            ChannelEvent::TurnEnded {
                turn_key: turn,
                outcome: ChannelTurnOutcome::Completed,
                usage: None,
            },
        ],
    );
    let page = get(&project, &format!("{PROJECT}/feed")).await;
    let reasoning = page["activities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "reasoning")
        .unwrap();
    let preview = &reasoning["output_preview"];
    assert_eq!(preview["truncated"], true);
    assert!(preview["text"].as_str().unwrap().contains("已隐藏"));
    assert!(!preview["text"].as_str().unwrap().contains('x'));
    // The redacted text length retains its established meaning, even when
    // the discarded original line was much larger than the stored marker.
    assert_eq!(
        preview["total_bytes"],
        preview["text"].as_str().unwrap().len()
    );
    let id = reasoning["id"].as_str().unwrap();
    let full = get(&project, &format!("{PROJECT}/activities/{}", path_id(id))).await;
    assert_eq!(full["output"]["truncated"], true);
    assert_eq!(full["output"]["omitted_bytes"], 0);
    assert_eq!(full["details"][0]["truncated"], true);
    let detail = get(
        &project,
        &format!(
            "{PROJECT}/activities/{}/details/{}",
            path_id(id),
            full["details"][0]["id"].as_str().unwrap()
        ),
    )
    .await;
    assert_eq!(detail["truncated"], true);
    assert_eq!(detail["text"], preview["text"]);
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tool_approval_anchor_tracks_existing_decisions_without_reopening_terminal_activity() {
    let fixture = Fixture::new();
    let project = LiveProject::start_fine(&fixture, "feed-project").await;
    let turn = main_turn(&project);
    let activity_id = format!("act:{turn}:approved-command");
    let approval_id = format!("{turn}:permission-1");
    let activity_path = format!("{PROJECT}/activities/{}", path_id(&activity_id));
    push(
        &project,
        vec![ChannelEvent::PermissionRequested {
            turn_key: turn.clone(),
            request_id: "permission-1".into(),
            kind: "Bash".into(),
            tool_item_id: Some("approved-command".into()),
            payload: json!({"command":"cargo test","cwd":"D:/work"}),
        }],
    );
    let waiting = get(&project, &activity_path).await;
    assert_eq!(waiting["approval_id"], approval_id);
    assert_eq!(waiting["status"], "awaiting_approval");
    assert!(
        project
            .state
            .owned
            .lock()
            .unwrap()
            .state()
            .unwrap()
            .approvals
            .contains_key(&approval_id)
    );
    push(
        &project,
        vec![observed(
            &turn,
            "approved-command",
            "Bash",
            false,
            json!({"type":"tool_use","input":{"command":"cargo test"}}),
        )],
    );
    let observed = get(&project, &activity_path).await;
    assert_eq!(observed["approval_id"], approval_id);
    assert_eq!(observed["status"], "awaiting_approval");
    assert_eq!(observed["order"], waiting["order"]);
    project
        .state
        .owned
        .lock()
        .unwrap()
        .approve("feed-allow-once", &approval_id, true)
        .unwrap();
    let allowed = get(&project, &activity_path).await;
    assert_eq!(allowed["approval_id"], approval_id);
    assert_eq!(allowed["status"], "started");
    assert_ne!(allowed["rev"], observed["rev"]);
    push(
        &project,
        vec![
            ChannelEvent::WriteCompleted {
                write_id: 1000,
                turn_key: Some(turn.clone()),
                outcome: WriteOutcome::Written { bytes: 1 },
            },
            ChannelEvent::ToolObserved {
                turn_key: turn.clone(),
                item_id: "approved-command".into(),
                name: "Bash".into(),
                completed: true,
                payload: json!({"type":"tool_result","content":"passed\n","is_error":false}),
                duration_ms: Some(42),
            },
        ],
    );
    let completed = get(&project, &activity_path).await;
    assert_eq!(completed["status"], "completed");
    assert_eq!(completed["approval_id"], approval_id);
    push(
        &project,
        vec![ChannelEvent::ToolOutput {
            turn_key: turn.clone(),
            item_id: "approved-command".into(),
            name: "Bash".into(),
            text: "late output must be ignored\n".into(),
            delta: true,
        }],
    );
    assert_eq!(get(&project, &activity_path).await, completed);

    let denied_id = format!("{turn}:permission-2");
    let denied_path = format!(
        "{PROJECT}/activities/{}",
        path_id(&format!("act:{turn}:denied-command"))
    );
    push(
        &project,
        vec![ChannelEvent::PermissionRequested {
            turn_key: turn.clone(),
            request_id: "permission-2".into(),
            kind: "Bash".into(),
            tool_item_id: Some("denied-command".into()),
            payload: json!({"command":"cargo test","cwd":"D:/work"}),
        }],
    );
    project
        .state
        .owned
        .lock()
        .unwrap()
        .approve("feed-deny-once", &denied_id, false)
        .unwrap();
    push(
        &project,
        vec![ChannelEvent::PermissionResolved {
            turn_key: turn.clone(),
            request_id: "permission-2".into(),
        }],
    );
    let denied = get(&project, &denied_path).await;
    assert_eq!(denied["approval_id"], denied_id);
    assert_eq!(denied["status"], "declined");
    push(
        &project,
        vec![ChannelEvent::ToolObserved {
            turn_key: turn,
            item_id: "denied-command".into(),
            name: "Bash".into(),
            completed: true,
            payload: json!({"type":"tool_result","content":"late result\n"}),
            duration_ms: None,
        }],
    );
    assert_eq!(get(&project, &denied_path).await, denied);
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finished_reasoning_block_is_visible_while_the_turn_and_plan_keep_running() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "feed-project").await;
    let turn = main_turn(&project);
    let page = get(&project, &format!("{PROJECT}/feed")).await;
    let before = page["rev"].as_str().unwrap().to_owned();
    push(
        &project,
        vec![
            ChannelEvent::Reasoning {
                turn_key: turn.clone(),
                item_id: "empty".into(),
                text: String::new(),
                delta: false,
                completed: false,
            },
            ChannelEvent::Reasoning {
                turn_key: turn.clone(),
                item_id: "empty-finished".into(),
                text: String::new(),
                delta: true,
                completed: true,
            },
        ],
    );
    let empty = get(&project, &format!("{PROJECT}/feed?since={before}")).await;
    assert_eq!(empty["activities"], json!([]));
    assert_eq!(empty["rev"], before);

    push(
        &project,
        vec![
            ChannelEvent::Reasoning {
                turn_key: turn.clone(),
                item_id: "thinking".into(),
                text: "本段已完成，无需等待工具运行结束。".into(),
                delta: true,
                completed: false,
            },
            ChannelEvent::Reasoning {
                turn_key: turn.clone(),
                item_id: "thinking".into(),
                text: String::new(),
                delta: true,
                completed: true,
            },
            ChannelEvent::PlanUpdated {
                turn_key: turn.clone(),
                steps: vec![ChannelPlanStep {
                    text: "尚未执行的步骤".into(),
                    status: ChannelPlanStepStatus::Pending,
                }],
            },
        ],
    );
    let page = get(&project, &format!("{PROJECT}/feed?since={before}")).await;
    let reasoning = page["activities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "reasoning")
        .unwrap();
    assert_eq!(reasoning["status"], "completed");
    assert_eq!(
        reasoning["output_preview"]["text"],
        "本段已完成，无需等待工具运行结束。"
    );
    assert_eq!(
        project
            .state
            .owned
            .lock()
            .unwrap()
            .conversation
            .turn(&turn)
            .unwrap()
            .state,
        TurnState::Running
    );
    let id = reasoning["id"].as_str().unwrap();
    let full = get(&project, &format!("{PROJECT}/activities/{}", path_id(id))).await;
    let detail = get(
        &project,
        &format!(
            "{PROJECT}/activities/{}/details/{}",
            path_id(id),
            full["details"][0]["id"].as_str().unwrap()
        ),
    )
    .await;
    assert_eq!(detail["text"], reasoning["output_preview"]["text"]);
    push(
        &project,
        vec![ChannelEvent::Reasoning {
            turn_key: turn.clone(),
            item_id: "thinking".into(),
            text: "late delta must not reopen".into(),
            delta: true,
            completed: false,
        }],
    );
    assert_eq!(
        get(&project, &format!("{PROJECT}/activities/{}", path_id(id))).await,
        full
    );
    let since = page["rev"].as_str().unwrap();
    push(
        &project,
        vec![ChannelEvent::TurnEnded {
            turn_key: turn,
            outcome: ChannelTurnOutcome::Failed,
            usage: None,
        }],
    );
    let ended = get(&project, &format!("{PROJECT}/feed?since={since}")).await;
    assert_eq!(ended["turns"][0]["state"], "failed");
    let plan = ended["activities"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "plan")
        .unwrap();
    assert_eq!(plan["status"], "completed");
    assert_eq!(plan["plan"][0]["status"], "pending");
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn permission_before_native_start_stays_pending_after_allowing() {
    let fixture = Fixture::new();
    let project = LiveProject::start_fine(&fixture, "feed-project").await;
    let turn = main_turn(&project);
    let approval_id = format!("{turn}:first-permission");
    let path = format!(
        "{PROJECT}/activities/{}",
        path_id(&format!("act:{turn}:first-command"))
    );
    push(
        &project,
        vec![ChannelEvent::PermissionRequested {
            turn_key: turn.clone(),
            request_id: "first-permission".into(),
            tool_item_id: Some("first-command".into()),
            kind: "Bash".into(),
            payload: json!({"command":"echo safe"}),
        }],
    );
    let waiting = get(&project, &path).await;
    assert_eq!(waiting["status"], "awaiting_approval");
    project
        .state
        .owned
        .lock()
        .unwrap()
        .approve("allow-before-start", &approval_id, true)
        .unwrap();
    let allowed = get(&project, &path).await;
    assert_eq!(allowed["status"], "pending");
    assert_eq!(allowed["approval_id"], approval_id);
    assert!(allowed["started_at_ms"].is_null() && allowed["output"].is_null());
    push(
        &project,
        vec![observed(
            &turn,
            "first-command",
            "Bash",
            false,
            json!({"type":"tool_use","input":{"command":"echo safe"}}),
        )],
    );
    assert_eq!(get(&project, &path).await["status"], "started");
    project.close().await;
}

/// 2026-10-25 decision: a native request that still arrives in Automatic
/// mode is approved once by the Lab and recorded, never shown for a decision.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automatic_mode_answers_a_native_request_once_and_records_it_in_the_feed() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "feed-project").await;
    let turn = main_turn(&project);
    let path = format!(
        "{PROJECT}/activities/{}",
        path_id(&format!("act:{turn}:auto-command"))
    );
    push(
        &project,
        vec![ChannelEvent::PermissionRequested {
            turn_key: turn.clone(),
            request_id: "auto-permission".into(),
            tool_item_id: Some("auto-command".into()),
            kind: "Bash".into(),
            payload: json!({"command":"echo automatic"}),
        }],
    );
    // Approved before any person saw it: waiting for the native start only.
    let allowed = get(&project, &path).await;
    assert_eq!(allowed["status"], "pending", "{allowed}");
    let snapshot = get(&project, PROJECT).await;
    assert_eq!(snapshot["pending_approvals"], json!([]), "{snapshot}");
    let page = get(&project, &format!("{PROJECT}/feed")).await;
    let records: Vec<_> = page["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|message| {
            message["text"]
                .as_str()
                .is_some_and(|text| text.starts_with("自动模式自动批准"))
        })
        .collect();
    assert_eq!(records.len(), 1, "{page}");
    assert!(
        records[0]["text"]
            .as_str()
            .unwrap()
            .contains("echo automatic")
    );
    // While paused the request waits for the Lab, not for a person: it is
    // not listed for a decision and is approved once the Lab resumes.
    {
        let mut owner = project.state.owned.lock().unwrap();
        let version = owner.state().unwrap().version;
        owner.control("pause-auto", version, "pause").unwrap();
    }
    let paused = format!(
        "{PROJECT}/activities/{}",
        path_id(&format!("act:{turn}:paused-command"))
    );
    push(
        &project,
        vec![ChannelEvent::PermissionRequested {
            turn_key: turn.clone(),
            request_id: "paused-permission".into(),
            tool_item_id: Some("paused-command".into()),
            kind: "Bash".into(),
            payload: json!({"command":"echo later"}),
        }],
    );
    assert_eq!(get(&project, &paused).await["status"], "awaiting_approval");
    let snapshot = get(&project, PROJECT).await;
    assert_eq!(snapshot["pending_approvals"], json!([]), "{snapshot}");
    {
        let mut owner = project.state.owned.lock().unwrap();
        let version = owner.state().unwrap().version;
        owner.control("resume-auto", version, "resume").unwrap();
    }
    project.tick();
    assert_eq!(get(&project, &paused).await["status"], "pending");
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn feed_usage_distinguishes_last_message_cache_semantics_and_native_cost() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "feed-project").await;
    let turn = main_turn(&project);
    push(
        &project,
        vec![ChannelEvent::TurnEnded {
            turn_key: turn,
            outcome: ChannelTurnOutcome::Completed,
            usage: Some(
                json!({"source":"upstream","scope":"last_message","input_includes_cache":false,"input":25,"output":6,"cost_usd":0.002}),
            ),
        }],
    );
    let page = get(&project, &format!("{PROJECT}/feed")).await;
    assert_eq!(
        page["turns"][0]["usage"],
        json!({
            "source":"upstream","scope":"last_message","input_includes_cache":false,"input_tokens":25,"output_tokens":6,"cost_usd":0.002,"session_cost_usd":null,"cost_source":"native",
            "metering":{"token_coverage":null,"cache_read_tokens":null,"cache_write_tokens":null,"cost_usd":"0.002","session_cost_usd":null,"token_counter_regressed":false,"cumulative_regressed":false,"cost_counter_regressed":false,"token_incomplete":false,"cost_incomplete":false},
        })
    );
    project.close().await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_turn_carries_its_redacted_reason_and_a_turn_cost() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "feed-project").await;
    let turn = main_turn(&project);
    let before = get(&project, &format!("{PROJECT}/feed")).await;
    assert_eq!(before["turns"][0]["error"], Value::Null);
    push(
        &project,
        vec![
            ChannelEvent::TurnError {
                turn_key: turn.clone(),
                error: prismlab_host::NativeTurnError {
                    code: "claude_result_error",
                    category: prismlab_host::TurnErrorCategory::ModelUnavailable,
                    source: prismlab_host::TurnErrorSource::Native,
                    message: Some(
                        "API Error: 400 model: x not found\nx-api-key: sk-abcdefghijklmnopq".into(),
                    ),
                    truncated: false,
                },
            },
            ChannelEvent::TurnEnded {
                turn_key: turn,
                outcome: ChannelTurnOutcome::Failed,
                usage: Some(json!({"source":"upstream","scope":"turn_total",
                    "input_includes_cache":false,"tokens":{"input_tokens":1200,"output_tokens":300},
                    "cost_usd":null,"session_cost_usd":0.258})),
            },
        ],
    );
    let ended = get(
        &project,
        &format!("{PROJECT}/feed?since={}", before["rev"].as_str().unwrap()),
    )
    .await;
    let turn = &ended["turns"][0];
    assert_eq!(turn["state"], "failed");
    assert_eq!(
        turn["error"],
        json!({"code":"claude_result_error","category":"model_unavailable","source":"native",
            "message":"API Error: 400 model: x not found\n[环境变量或凭据已隐藏]","truncated":false})
    );
    assert_eq!(
        turn["usage"],
        json!({"source":"upstream","scope":"turn_total","input_includes_cache":false,
            "input_tokens":1200,"output_tokens":300,"cost_usd":0.258,"session_cost_usd":0.258,"cost_source":"native",
            "metering":{"token_coverage":null,"cache_read_tokens":null,"cache_write_tokens":null,"cost_usd":null,"session_cost_usd":"0.258","token_counter_regressed":false,"cumulative_regressed":false,"cost_counter_regressed":false,"token_incomplete":false,"cost_incomplete":false}})
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_names_the_model_its_attempt_reported_at_the_native_handshake() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "feed-project").await;
    seed_turn(&project, "turn-model", MessageAuthor::Coordinator, None);
    let seeded = |page: &Value| {
        page["turns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|turn| turn["id"] == "turn-model")
            .cloned()
            .unwrap()
    };
    // An attempt without an observation (recorded before v7) names none.
    let page = get(&project, &format!("{PROJECT}/feed")).await;
    assert_eq!(seeded(&page)["observed_model"], Value::Null);
    assert_eq!(seeded(&page)["requested_effort"], Value::Null);
    assert_eq!(seeded(&page)["observed_effort"], Value::Null);
    {
        let mut owner = project.state.owned.lock().unwrap();
        owner
            .conversation
            .record_attempt(&prismlab_collaboration::AttemptObservation {
                observed_effort: None,
                attempt_id: "attempt".into(),
                session_id: "session-turn-model".into(),
                instance_id: "main".into(),
                runtime: prismlab_collaboration::AgentRuntime::Catalog("opencode".into()),
                runtime_version: "synthetic".into(),
                task_id: None,
                run_id: None,
                resumed: true,
                launch: prismlab_collaboration::LaunchObservation {
                    requested_effort: Some("high".into()),
                    ..Default::default()
                },
                observed_at_ms: Some(1),
                confirmed: false,
                observed_model: None,
                observed_provider: None,
                confirmed_at_ms: None,
                tool_evidence: None,
                header_capture: None,
            })
            .unwrap();
        // A resumed session reports the model it keeps, not the default.
        owner
            .conversation
            .confirm_attempt_with_effort(
                "attempt",
                Some("vendor/session-model"),
                None,
                Some("low"),
                Some(2),
            )
            .unwrap();
    }
    let page = get(&project, &format!("{PROJECT}/feed")).await;
    assert_eq!(seeded(&page)["observed_model"], "vendor/session-model");
    assert_eq!(seeded(&page)["requested_effort"], "high");
    assert_eq!(seeded(&page)["observed_effort"], "low");
    project.close().await;
}
