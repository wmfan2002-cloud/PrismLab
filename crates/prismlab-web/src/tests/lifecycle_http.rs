//! Coordinator auto-start and RestartInstance over the real routes, security
//! layer, owner and stores. Native channels are synthetic; no Agent is started.

use super::*;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use tower::ServiceExt;

const PROJECT: &str = "/api/v1/projects/lifecycle-project";

async fn send(project: &LiveProject, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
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
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", &address)
        .header("authorization", format!("Bearer {UI_TOKEN}"));
    let request = if body.is_null() {
        request.body(Body::empty())
    } else {
        request
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
    }
    .unwrap();
    let response = router.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn ok(project: &LiveProject, method: &str, path: &str, body: Value) -> Value {
    let (status, value) = send(project, method, path, body).await;
    assert_eq!(status, StatusCode::OK, "{method} {path}: {value}");
    value
}

async fn snapshot(project: &LiveProject) -> Value {
    ok(project, "GET", PROJECT, Value::Null).await
}

fn restart_body(snapshot: &Value, command: &str, when: &str) -> Value {
    let pending = &snapshot["instance_restarts"][0]["pending"];
    json!({"command_id":command,"expected_instance_version":pending["instance_version"],
        "target_revision":pending["revision"],"when":when})
}

#[tokio::test]
async fn opening_starts_the_coordinator_and_restart_follows_the_prompt() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "lifecycle-project").await;
    project.factory.finish("main");
    project.tick();
    let first = project.factory.context("main");
    let state = snapshot(&project).await;
    assert_eq!(state["coordinator_process"]["state"], "ready");
    assert_eq!(state["instance_restarts"], json!([]));
    // A project stop closes the idle process; opening starts it again.
    let stopped = ok(
        &project,
        "POST",
        &format!("{PROJECT}/control"),
        json!({"command_id":"stop","expected_version":state["version"],"action":"stop"}),
    )
    .await;
    assert_eq!(stopped["coordinator_process"]["state"], "not_started");
    let opened = ok(
        &project,
        "POST",
        &format!("{PROJECT}/open"),
        json!({"command_id":"open-again"}),
    )
    .await;
    // POST /open returns the immediate snapshot and warms up the coordinator asynchronously.
    assert_eq!(opened["coordinator_process"]["state"], "not_started");
    let warmed = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let current = snapshot(&project).await;
            if current["coordinator_process"]["state"] != "not_started" {
                return current;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("coordinator warmup did not start after POST /open");
    assert_eq!(warmed["coordinator_process"]["state"], "starting");
    let resumed = project.factory.context("main");
    assert_eq!(resumed.session_id, first.session_id);
    assert_eq!(
        resumed.resume_native.as_deref(),
        Some(format!("native-{}", first.session_id).as_str())
    );
    project.tick();
    let ready = snapshot(&project).await;
    assert_eq!(ready["coordinator_process"]["state"], "ready");
    // Stop ends the current work without pausing the conversation.
    assert_eq!(ready["status"], "idle");
    assert_eq!(ready["coordinator_process"]["reason"], Value::Null);
    assert!(
        project
            .factory
            .peer("main")
            .lock()
            .unwrap()
            .turns
            .is_empty()
    );
    let paused = ok(
        &project,
        "POST",
        &format!("{PROJECT}/control"),
        json!({"command_id":"pause","expected_version":ready["version"],"action":"pause"}),
    )
    .await;
    assert!(
        paused["coordinator_process"]["reason"]
            .as_str()
            .unwrap()
            .contains("暂停")
    );
    let resumed_lab = ok(
        &project,
        "POST",
        &format!("{PROJECT}/control"),
        json!({"command_id":"resume","expected_version":paused["version"],"action":"resume"}),
    )
    .await;
    assert_eq!(resumed_lab["coordinator_process"]["reason"], Value::Null);
    // A model edit keeps the session and asks for a restart.
    let edited = ok(
        &project,
        "PUT",
        &format!("{PROJECT}/instances/main"),
        json!({"command_id":"edit-model","expected_version":"1","label":"main","runtime":"codex","model":"synthetic-next"}),
    )
    .await;
    assert_eq!(edited["version"], "2");
    let prompted = snapshot(&project).await;
    let pending = &prompted["instance_restarts"][0];
    assert_eq!(pending["instance_id"], "main");
    assert_eq!(pending["pending"]["restartable"], true);
    assert_eq!(pending["pending"]["categories"], json!(["model"]));
    assert_eq!(pending["pending"]["hot_reload"], "unknown");
    assert!(pending["pending"]["revision"].is_string());
    assert_eq!(pending["pending"]["fresh_process"], false);
    assert_eq!(pending["pending"]["launch_blocked"], Value::Null);
    let path = format!("{PROJECT}/instances/main/restart");
    let mut extra = restart_body(&prompted, "extra", "now");
    extra["native_session_id"] = json!("chosen-by-browser");
    let (status, error) = send(&project, "POST", &path, extra).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
    let mut stale = restart_body(&prompted, "stale", "now");
    stale["target_revision"] = json!("1");
    let (status, error) = send(&project, "POST", &path, stale).await;
    assert_eq!(
        (status, error["error"]["code"].clone()),
        (StatusCode::CONFLICT, json!("version_conflict"))
    );
    ok(
        &project,
        "POST",
        &format!("{PROJECT}/messages"),
        json!({"command_id":"busy","expected_version":snapshot(&project).await["version"],"text":"keep the turn running"}),
    )
    .await;
    project.tick();
    let busy = snapshot(&project).await;
    assert_eq!(busy["coordinator_process"]["state"], "running");
    assert_eq!(busy["instance_restarts"][0]["pending"]["turn_active"], true);
    let (status, error) = send(&project, "POST", &path, restart_body(&busy, "now", "now")).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(error["error"]["code"], "turn_active");
    let scheduled = ok(
        &project,
        "POST",
        &path,
        restart_body(&busy, "after", "after_turn"),
    )
    .await;
    assert_eq!(scheduled["restart"]["state"], "scheduled");
    assert_eq!(scheduled["restart"]["when"], "after_turn");
    // Only whether the native identity is confirmed reaches the browser.
    assert!(scheduled["restart"].get("native_session_id").is_none());
    assert_eq!(scheduled["restart"]["native_confirmed"], false);
    assert_eq!(
        scheduled["instance_restarts"][0]["request"]["state"],
        "scheduled"
    );
    project.factory.finish("main");
    project.tick();
    let after = snapshot(&project).await;
    assert_eq!(after["coordinator_process"]["state"], "ready", "{after}");
    assert_eq!(after["instance_restarts"], json!([]));
    let restarted = project.factory.context("main");
    assert_eq!(restarted.session_id, first.session_id);
    assert_eq!(restarted.instance.model.as_deref(), Some("synthetic-next"));
    assert_eq!(restarted.private_state, first.private_state);
    project.close().await;
}

/// Synthetic channel whose turns end by themselves, for browser QA only.
struct QaFactory {
    inner: SyntheticFactory,
    turn: Duration,
}
struct QaChannel {
    inner: Box<dyn NativeChannel>,
    peer: Arc<Mutex<Peer>>,
    running: Option<(String, Instant)>,
    turn: Duration,
}
impl ChannelFactory for QaFactory {
    fn availability(&self, instance: &AgentInstance) -> Availability {
        self.inner.availability(instance)
    }
    fn runtime_version(&self, instance: &AgentInstance) -> String {
        self.inner.runtime_version(instance)
    }
    fn start(
        &mut self,
        context: &ChannelContext,
    ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        let inner = self.inner.start(context)?;
        let peer = self.inner.0.lock().unwrap()[&context.attempt_id].clone();
        Ok(Box::new(QaChannel {
            inner,
            peer,
            running: None,
            turn: self.turn,
        }))
    }
}
impl NativeChannel for QaChannel {
    fn ready(&self) -> bool {
        self.inner.ready()
    }
    fn send_turn(&mut self, id: &str, text: &str) -> Result<u64, CollaborationError> {
        self.running = Some((id.into(), Instant::now()));
        self.inner.send_turn(id, text)
    }
    fn interrupt(&mut self, id: &str) -> Result<u64, CollaborationError> {
        self.running = None;
        self.inner.interrupt(id)
    }
    fn permission(
        &mut self,
        id: &str,
        decision: ChannelPermissionDecision,
    ) -> Result<u64, CollaborationError> {
        self.inner.permission(id, decision)
    }
    fn poll(&mut self, limit: usize) -> Result<Vec<ChannelEvent>, CollaborationError> {
        if let Some((turn, since)) = &self.running
            && since.elapsed() >= self.turn
        {
            self.peer.lock().unwrap().events.extend([
                ChannelEvent::AssistantText {
                    turn_key: turn.clone(),
                    message_id: format!("{turn}-reply"),
                    text: "【合成 QA】本轮已结束。此回复来自内存合成通道，未调用模型。".into(),
                    delta: false,
                },
                ChannelEvent::TurnEnded {
                    turn_key: turn.clone(),
                    outcome: ChannelTurnOutcome::Completed,
                    usage: None,
                },
            ]);
            self.running = None;
        }
        self.inner.poll(limit)
    }
    fn shutdown(&mut self) -> Result<ChannelShutdown, CollaborationError> {
        self.inner.shutdown()
    }
}

/// Serves the built Web client (`web/dist`) against a synthetic Project whose
/// coordinator was registered and then closed, so opening it shows the
/// auto-start; editing the model shows the restart prompt. Turns end after
/// `PRISMLAB_QA_TURN_SECONDS` (default 25). No Agent starts, no model is called.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "serves a synthetic Project for manual browser QA until PRISMLAB_QA_SECONDS elapse"]
async fn serve_lifecycle_visual_fixture() {
    let seconds = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(default)
    };
    let fixture = Fixture::new();
    let open = |turn: Duration| {
        ProjectController::open(
            WorkspaceLease::acquire(
                &fixture.root.join("workspace"),
                &fixture.root.join("private"),
                ProjectId::new("lifecycle-qa").unwrap(),
            )
            .unwrap(),
            "生命周期 · 合成 QA".into(),
            UI_TOKEN.into(),
            Box::new(QaFactory {
                inner: SyntheticFactory::default(),
                turn,
            }),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap()
    };
    let mut owner = open(Duration::ZERO);
    for (id, runtime, label) in [
        ("main", AgentRuntime::Codex, "Codex 主控 · 合成 QA"),
        (
            "worker",
            AgentRuntime::Claude,
            "Claude Code 执行者 · 合成 QA",
        ),
    ] {
        owner
            .put_instance(
                &format!("instance-{id}"),
                0,
                AgentInstance {
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    instance_id: id.into(),
                    version: 0,
                    label: label.into(),
                    runtime,
                    model: None,
                    role_description: None,
                    profile: None,
                },
            )
            .unwrap();
    }
    owner
        .select_coordinator(
            "select",
            owner.state().unwrap().version,
            "main",
            vec!["worker".into()],
            ControlMode::Automatic,
        )
        .unwrap();
    owner
        .authorize(
            "synthetic-only",
            owner.state().unwrap().version,
            true,
            true,
            30,
        )
        .unwrap();
    owner
        .send(
            "qa-first",
            owner.state().unwrap().version,
            "【合成 QA】登记主控会话。",
        )
        .unwrap();
    for _ in 0..6 {
        owner.tick().unwrap();
    }
    owner.shutdown().unwrap();
    drop(owner);
    let owner = open(Duration::from_secs(seconds("PRISMLAB_QA_TURN_SECONDS", 25)));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let token = Arc::new(UI_TOKEN.to_owned());
    let service = crate::service::Service::new(&owner, "qa-service".into()).unwrap();
    let state = AppState::new(owner, token.clone());
    let projects = Projects::new(
        state.clone(),
        token.clone(),
        format!("http://{address}/api/bridge/v1"),
        Arc::new(crate::agents::AgentDirectory::load(None, |_| None)),
    )
    .unwrap();
    let lifecycle = crate::service::Context {
        service,
        projects: projects.clone(),
    };
    let web_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../web/dist");
    let router = crate::api::routes(state)
        .merge(crate::projects::routes(projects.clone()))
        .merge(crate::service::routes(lifecycle.clone()))
        .fallback_service(tower_http::services::ServeDir::new(web_dir))
        .layer(middleware::from_fn_with_state(
            lifecycle,
            crate::service::admission,
        ))
        .layer(middleware::from_fn_with_state(
            Security {
                host: address.to_string(),
                origin: format!("http://{address}"),
                token,
            },
            crate::security::protect,
        ));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let scheduler = {
        let (stop, projects) = (stop.clone(), projects.clone());
        thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                projects.tick();
                thread::sleep(Duration::from_millis(50));
            }
        })
    };
    println!("Synthetic lifecycle QA: http://{address}/#token={UI_TOKEN}");
    let duration = Duration::from_secs(seconds("PRISMLAB_QA_SECONDS", 900));
    axum::serve(listener, router)
        .with_graceful_shutdown(tokio::time::sleep(duration))
        .await
        .unwrap();
    stop.store(true, Ordering::Release);
    scheduler.join().unwrap();
    projects.shutdown().unwrap();
}

#[tokio::test]
async fn instance_edits_keep_the_confirmed_source_of_the_same_runtime() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "lifecycle-project").await;
    let profile = format!("{PROJECT}/instances/worker/profile");
    ok(
        &project,
        "PUT",
        &profile,
        json!({"command_id":"source","expected_version":"1","selection":{"runtime":"claude","source":{"kind":"environment_only"}},"consent":{"copy_configuration":false,"copy_file_credentials":false}}),
    )
    .await;
    assert_eq!(
        ok(&project, "GET", &profile, Value::Null).await["configured"],
        true
    );
    ok(
        &project,
        "PUT",
        &format!("{PROJECT}/instances/worker"),
        json!({"command_id":"model","expected_version":"2","label":"worker","runtime":"claude","model":"synthetic-model"}),
    )
    .await;
    assert_eq!(
        ok(&project, "GET", &profile, Value::Null).await["configured"],
        true
    );
    ok(
        &project,
        "PUT",
        &format!("{PROJECT}/instances/worker"),
        json!({"command_id":"runtime","expected_version":"3","label":"worker","runtime":"codex","model":null}),
    )
    .await;
    assert_eq!(
        ok(&project, "GET", &profile, Value::Null).await["configured"],
        false
    );
    // A runtime change of the coordinator with a session stays locked.
    let (status, error) = send(
        &project,
        "PUT",
        &format!("{PROJECT}/instances/main"),
        json!({"command_id":"main-runtime","expected_version":"1","label":"main","runtime":"claude","model":null}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{error}");
    project.close().await;
}
