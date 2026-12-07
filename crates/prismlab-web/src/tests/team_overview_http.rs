//! The user overview reads real private stores and never launches a channel.
use super::*;
use prismlab_collaboration::{
    AgentInstance, AgentRuntime, Approval, Availability, ChannelContext, ChannelFactory,
    ChatMessage, CollaborationError, ControlMode, MessageAuthor, MessageDelivery, MessageKind,
    NativeChannel, ProjectController, Question,
};
use std::sync::atomic::AtomicUsize;

const PROJECT: &str = "/api/v1/projects/test-project";
const OVERVIEW: &str = "/api/v1/projects/test-project/team-overview";

struct ReadOnlyFactory(Arc<AtomicUsize>);
impl ChannelFactory for ReadOnlyFactory {
    fn availability(&self, _: &AgentInstance) -> Availability {
        Availability {
            availability: "available",
            detail: None,
        }
    }
    fn start(&mut self, _: &ChannelContext) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Err(CollaborationError::InvalidTransition)
    }
}

async fn server(fixture: &Fixture) -> (LocalServer, Arc<AtomicUsize>) {
    let starts = Arc::new(AtomicUsize::new(0));
    let server = LocalServer::bind_with_channels(
        fixture.config(),
        Box::new(ReadOnlyFactory(starts.clone())),
    )
    .await
    .unwrap();
    (server, starts)
}

async fn team(server: &LocalServer, name: &str, open: bool) -> String {
    let (status, value) = request(
        server,
        "POST",
        &format!("{PROJECT}/conversations"),
        json!({"command_id":name,"name":name}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    let id = value["conversation_id"].as_str().unwrap().to_owned();
    if open {
        let (status, value) = request(
            server,
            "POST",
            &format!("{PROJECT}/conversations/{id}/open"),
            json!({"command_id":"open"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{value}");
    }
    id
}

fn configure(state: &AppState, name: &str, model: Option<&str>) {
    let mut owner = state.owned.lock().unwrap();
    for (id, runtime) in [
        ("main", AgentRuntime::Codex),
        ("worker", AgentRuntime::Claude),
        ("spare", AgentRuntime::Codex),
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
                    label: format!("{name} {id}"),
                    runtime,
                    model: model.map(str::to_owned),
                    role_description: None,
                    profile: Some(json!({"synthetic_private_profile":"PRIVATE-PROFILE"})),
                },
            )
            .unwrap();
    }
    let version = owner.state().unwrap().version;
    owner
        .select_coordinator(
            "select",
            version,
            "main",
            vec!["worker".into()],
            ControlMode::Automatic,
        )
        .unwrap();
}

fn app(state: &AppState) -> Application<SeedPolicy> {
    let owner = state.owned.lock().unwrap();
    Application::new(
        Database::open(
            &owner.private_state().join("lab.sqlite"),
            ProjectId::new("test-project").unwrap(),
        )
        .unwrap(),
        SeedPolicy,
    )
}

fn create(seed: &mut Application<SeedPolicy>, id: &str, title: &str) {
    seed_command(
        seed,
        id,
        Command::Create {
            coordinator: Some("main".into()),
            requirements: serde_json::from_value(requirements(title)).unwrap(),
        },
    );
}

async fn read(server: &LocalServer) -> Value {
    let (status, value) = request(server, "GET", OVERVIEW, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{value}");
    value
}

fn detail<'a>(page: &'a Value, conversation: &str) -> &'a Value {
    &page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["conversation_id"] == conversation)
        .unwrap()["detail"]
}

#[tokio::test]
async fn team_overview_scopes_same_ids_and_shows_current_models_but_frozen_assignments() {
    let fixture = Fixture::new();
    let (server, starts) = server(&fixture).await;
    let other = team(&server, "other", true).await;
    let a = server.default_project();
    let b = server
        .projects
        .conversation("test-project", &other)
        .unwrap();
    configure(&a, "First", Some("model-a"));
    configure(&b, "Second", Some("model-b"));
    let mut seed = app(&a);
    create(&mut seed, "same-task", "First team's work");
    let task = TaskId::new("same-task").unwrap();
    seed.set_task_execution_policy(
        "user",
        "policy",
        &task,
        1,
        0,
        TaskExecutionPolicyInput {
            tools: None,
            rule_ref: None,
            authorized_retry_limit: 0,
            per_run_max_turns: Some(2),
        },
    )
    .unwrap();
    let selection: DispatchSelection = serde_json::from_value(json!({
        "policy_version":"1","rule_ref":null,
        "instance":{"instance_id":"worker","version":"1","label":"First worker","runtime":"claude"},
        "mode":"automatic","model":{"kind":"explicit","id":"model-a","source":"instance"},
        "tools":{"strategy":"native","builtin_tools":null,"external_mcp":"inherited","skills":"inherited","selection_supported":false},
        "per_run_max_turns":2,"project_max_turns_at_dispatch":20,"native_configuration_source":"owned_instance_profile","skipped_candidates":[],
    })).unwrap();
    seed.execute_governed(
        "user",
        CommandRequest {
            id: "authorize".into(),
            task_id: task,
            expected_version: Some(2),
            command: Command::Authorize {
                authorization: "frozen-grant".into(),
                revision: 1,
                instance: "worker".into(),
                target: Target::NewRun,
            },
        },
        None,
        None,
        DispatchApproval {
            selection,
            retry: None,
        },
    )
    .unwrap();
    seed_command(
        &mut seed,
        "same-task",
        Command::Dispatch {
            run: "first-run".into(),
            authorization: "frozen-grant".into(),
            retry: None,
        },
    );
    drop(seed);
    {
        let mut owner = a.owned.lock().unwrap();
        let mut worker = owner.state().unwrap().instances["worker"].clone();
        worker.label = "First worker now".into();
        worker.model = None;
        owner
            .put_instance("edit-worker", worker.version, worker)
            .unwrap();
    }
    let mut seed = app(&b);
    seed_run(&mut seed, "same-task");
    create(&mut seed, "unassigned", "Second unassigned work");
    drop(seed);
    let before = a.owned.lock().unwrap().state().unwrap().version;
    let page = read(&server).await;
    assert_eq!(page["project_id"], "test-project");
    let first = detail(&page, "default");
    let second = detail(&page, &other);
    assert_eq!(first["coordinator"]["instance_id"], "main");
    assert_eq!(first["coordinator"]["model"], "model-a");
    assert_eq!(second["coordinator"]["model"], "model-b");
    assert_eq!(first["collaborators"].as_array().unwrap().len(), 1);
    assert_eq!(first["collaborators"][0]["instance_id"], "worker");
    assert_eq!(first["collaborators"][0]["version"], "2");
    assert_eq!(first["collaborators"][0]["model"], Value::Null);
    assert_eq!(first["work"][0]["task_id"], "same-task");
    assert_eq!(first["work"][0]["title"], "First team's work");
    assert_eq!(first["work"][0]["assignment"]["label"], "First worker");
    assert_eq!(first["work"][0]["assignment"]["runtime"], "claude");
    assert_eq!(
        first["work"][0]["assignment"]["runtime_label"],
        server.projects.agents.display_name(&AgentRuntime::Claude)
    );
    let old_run = second["work"]
        .as_array()
        .unwrap()
        .iter()
        .find(|work| work["task_id"] == "same-task")
        .unwrap();
    assert_eq!(old_run["assignment"]["label"], "Second worker");
    let unassigned = second["work"]
        .as_array()
        .unwrap()
        .iter()
        .find(|work| work["task_id"] == "unassigned")
        .unwrap();
    assert_eq!(unassigned["assignment"], Value::Null);
    assert!(!page.to_string().contains("PRIVATE-PROFILE"));
    assert!(!page.to_string().contains("\"authorization\":"));
    assert_eq!(before, a.owned.lock().unwrap().state().unwrap().version);
    assert_eq!(starts.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn team_overview_counts_all_task_pages_and_limits_sorted_unfinished_work() {
    let fixture = Fixture::new();
    let (server, starts) = server(&fixture).await;
    let state = server.default_project();
    configure(&state, "Team", None);
    let mut seed = app(&state);
    for index in 0..260 {
        create(&mut seed, &format!("todo-{index:03}"), "Unassigned work");
    }
    for id in ["review-b", "review-a"] {
        seed_completed(&mut seed, id);
        seed_command(
            &mut seed,
            id,
            Command::Reopen {
                destination: ReopenTo::Review,
                reason: "New evidence".into(),
            },
        );
    }
    seed_run(&mut seed, "attention");
    seed_fact(&mut seed, "attention", FactKind::Exited(Exit::Failed));
    seed_run(&mut seed, "running");
    seed_fact(&mut seed, "running", FactKind::Started);
    seed_run(&mut seed, "pending");
    create(&mut seed, "paused", "Paused task");
    seed_command(
        &mut seed,
        "paused",
        Command::Pause {
            reason: "Wait".into(),
        },
    );
    create(&mut seed, "cancelled", "Cancelled task");
    seed_command(
        &mut seed,
        "cancelled",
        Command::Cancel {
            reason: "Stopped".into(),
        },
    );
    seed_completed(&mut seed, "completed");
    drop(seed);
    let page = read(&server).await;
    let view = detail(&page, "default");
    assert_eq!(view["total_tasks"], 268);
    assert_eq!(view["work_total"], 266);
    assert_eq!(view["execution_active"], false);
    assert_eq!(
        view["task_counts"],
        json!({
            "awaiting_authorization":260,"pending_execution":1,"running":1,"awaiting_review":2,
            "needs_attention":1,"paused":1,"completed":1,"cancelled":1,
        })
    );
    let work = view["work"].as_array().unwrap();
    assert_eq!(work.len(), 6);
    assert_eq!(
        work.iter()
            .map(|item| item["task_id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec![
            "review-a",
            "review-b",
            "attention",
            "running",
            "todo-000",
            "todo-001"
        ]
    );
    assert_eq!(starts.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn team_overview_execution_activity_tracks_live_turns_not_running_task_records() {
    let fixture = Fixture::new();
    let factory = super::execution_policy_http::SyntheticFactory::default();
    let server = LocalServer::bind_with_channels(fixture.config(), Box::new(factory.clone()))
        .await
        .unwrap();
    let state = server.default_project();
    configure(&state, "Team", None);
    {
        let mut owner = state.owned.lock().unwrap();
        let version = owner.state().unwrap().version;
        owner
            .configure_without_coordinator(
                "manual-work",
                version,
                vec!["worker".into()],
                ControlMode::Automatic,
            )
            .unwrap();
        let version = owner.state().unwrap().version;
        owner
            .authorize("synthetic-only", version, true, true, 20)
            .unwrap();
    }
    create_task(
        &server,
        "active-task",
        "Continue until an explicit submission",
    )
    .await;
    let (status, result) = request(
        &server,
        "POST",
        &format!("{PROJECT}/task-records/active-task/dispatch"),
        json!({
            "command_id":"dispatch-active","expected_version":"1","revision":1,
            "instance_id":"worker","reason":"Observe real synthetic turn state",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{result}");
    {
        let mut owner = state.owned.lock().unwrap();
        for _ in 0..5 {
            owner.tick().unwrap();
        }
    }
    let active = read(&server).await;
    assert_eq!(active["items"][0]["status"], "running");
    assert_eq!(detail(&active, "default")["execution_active"], true);
    assert_eq!(detail(&active, "default")["task_counts"]["running"], 1);
    {
        let mut owner = state.owned.lock().unwrap();
        let version = owner.state().unwrap().version;
        owner.control("pause-live-turn", version, "pause").unwrap();
    }
    let paused = read(&server).await;
    assert_eq!(paused["items"][0]["status"], "paused");
    assert_eq!(detail(&paused, "default")["execution_active"], true);
    {
        let mut owner = state.owned.lock().unwrap();
        let version = owner.state().unwrap().version;
        owner
            .control("resume-live-turn", version, "resume")
            .unwrap();
    }
    factory.finish("worker", prismlab_host::ChannelTurnOutcome::Completed);
    {
        let mut owner = state.owned.lock().unwrap();
        for _ in 0..5 {
            owner.tick().unwrap();
        }
        assert!(
            owner.can_stop(),
            "the unsubmitted worker's idle channel stays open"
        );
    }
    let idle = read(&server).await;
    assert_eq!(idle["items"][0]["status"], "idle");
    assert_eq!(detail(&idle, "default")["execution_active"], false);
    assert_eq!(detail(&idle, "default")["task_counts"]["running"], 1);
    let task = request(
        &server,
        "GET",
        &format!("{PROJECT}/task-records/active-task"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(task["status"], "running");
    assert_eq!(task["runs"][0]["exit"], Value::Null);
    assert_eq!(task["submissions"], json!([]));
    server.projects.shutdown().unwrap();
}

#[tokio::test]
async fn team_overview_counts_only_pending_attention_without_exposing_its_content() {
    let fixture = Fixture::new();
    let (server, starts) = server(&fixture).await;
    let state = server.default_project();
    configure(&state, "Team", Some("configured-model"));
    let mut seed = app(&state);
    create(&mut seed, "cancelled", "Cancelled task");
    seed_command(
        &mut seed,
        "cancelled",
        Command::Cancel {
            reason: "Stop".into(),
        },
    );
    let root = state.owned.lock().unwrap().private_state().to_owned();
    seed_session_command(
        &mut seed,
        "private-session",
        SessionCommand::Prepare(SessionIntent {
            project: "test-project".into(),
            instance: "main".into(),
            runtime: "codex".into(),
            runtime_version: "synthetic".into(),
            private_state_dir: root.join("native/private-session"),
            creation_attempt: "private-attempt".into(),
            run_binding: None,
        }),
        true,
    );
    seed_session_command(
        &mut seed,
        "private-session",
        SessionCommand::BeginCreation,
        true,
    );
    seed_session_command(
        &mut seed,
        "private-session",
        SessionCommand::CloseAttempt {
            attempt: "private-attempt".into(),
            evidence: "Fixture channel ended before confirming identity".into(),
        },
        false,
    );
    drop(seed);
    {
        let mut owner = state.owned.lock().unwrap();
        owner
            .conversation
            .decide("pending-fixture", None, &"seed", |state| {
                state.coordinator.as_mut().unwrap().session_id = Some("private-session".into());
                for (id, answer, closed, task) in [
                    ("pending", None, None, None),
                    ("answered", Some("PRIVATE-ANSWER"), None, None),
                    ("closed", None, Some("Closed question"), None),
                    ("cancelled-task", None, None, Some("cancelled")),
                ] {
                    state.questions.insert(
                        id.into(),
                        Question {
                            id: id.into(),
                            instance_id: "worker".into(),
                            question: "PRIVATE-QUESTION".into(),
                            answer: answer.map(str::to_owned),
                            closed_reason: closed.map(str::to_owned),
                            task_id: task.map(str::to_owned),
                            ..Default::default()
                        },
                    );
                }
                for (id, decision, payload) in [
                    ("pending", None, json!({})),
                    ("allowed", Some(true), json!({})),
                    ("resolved", None, json!({"resolved":true})),
                    ("invalidated", None, json!({"invalidated":true})),
                    ("automatic", None, json!({"automatic":true})),
                    ("fine-auto", None, json!({"fine_auto_pending":true})),
                    (
                        "retry-response",
                        Some(true),
                        json!({"response_delivery":"not_queued"}),
                    ),
                    (
                        "uncertain-response",
                        Some(false),
                        json!({"response_delivery":"reconcile"}),
                    ),
                    (
                        "automatic-uncertain",
                        None,
                        json!({"automatic":true,"response_delivery":"reconcile"}),
                    ),
                ] {
                    state.approvals.insert(
                        id.into(),
                        Approval {
                            id: id.into(),
                            task_id: None,
                            instance_id: "worker".into(),
                            kind: "native_permission".into(),
                            summary: "PRIVATE-APPROVAL".into(),
                            payload,
                            decision,
                        },
                    );
                }
                Ok(())
            })
            .unwrap();
        // An unconfirmed session requires manual recovery once at least one
        // turn was attempted on it (a zero-turn warmup is cleanly replaced).
        owner
            .conversation
            .append(ChatMessage {
                id: "attempted-message".into(),
                sequence: 0,
                author: MessageAuthor::User,
                instance_id: None,
                task_id: None,
                run_id: None,
                kind: MessageKind::Text,
                text: "PRIVATE-CHAT-BODY".into(),
                delivery: MessageDelivery::Queued,
                turn_id: None,
                recipient: Some("main".into()),
                source_outbox: None,
                target_run: None,
            })
            .unwrap();
        owner
            .conversation
            .begin_turn(&prismlab_collaboration::ChatTurn {
                id: "private-turn".into(),
                instance_id: "main".into(),
                session_id: "private-session".into(),
                attempt_id: "private-attempt".into(),
                role: MessageAuthor::Coordinator,
                task_id: None,
                run_id: None,
                revision: None,
                messages: vec!["attempted-message".into()],
                redelivered: vec![],
                state: prismlab_collaboration::TurnState::Writing,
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
            .update_turn(
                "private-turn",
                prismlab_collaboration::TurnState::Failed,
                None,
            )
            .unwrap();
        owner
            .conversation
            .append(ChatMessage {
                id: "private-message".into(),
                sequence: 0,
                author: MessageAuthor::User,
                instance_id: None,
                task_id: None,
                run_id: None,
                kind: MessageKind::Text,
                text: "PRIVATE-CHAT-BODY".into(),
                delivery: MessageDelivery::Queued,
                turn_id: None,
                recipient: Some("main".into()),
                source_outbox: None,
                target_run: None,
            })
            .unwrap();
    }
    // The recovery condition needs only queued metadata. A non-string body
    // would fail a ChatMessage decode, so success proves it is not decoded here.
    let db = rusqlite::Connection::open(root.join("collaboration.sqlite")).unwrap();
    db.execute("UPDATE messages SET record=json_set(record,'$.text',json('{}')) WHERE id='private-message'", []).unwrap();
    drop(db);
    let page = read(&server).await;
    assert_eq!(
        detail(&page, "default")["attention"],
        json!({
            "questions":1,
            "approvals":4,
            "recoveries":1,
            "question_ids":["pending"],
            "approval_ids":["automatic-uncertain","pending","retry-response","uncertain-response"]
        })
    );
    for secret in [
        "PRIVATE-QUESTION",
        "PRIVATE-ANSWER",
        "PRIVATE-APPROVAL",
        "PRIVATE-CHAT-BODY",
        "PRIVATE-PROFILE",
        "private-session",
        "private-attempt",
        server.token.as_str(),
    ] {
        assert!(
            !page.to_string().contains(secret),
            "unexpected private content in team overview"
        );
    }
    assert_eq!(starts.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn team_overview_closed_teams_remain_unopened_and_only_the_user_can_read_it() {
    let fixture = Fixture::new();
    let (server, starts) = server(&fixture).await;
    let closed = team(&server, "closed", false).await;
    let unopened = fixture.root.join("private/conversations").join(&closed);
    assert!(!unopened.exists());
    let page = read(&server).await;
    let summary = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["conversation_id"] == closed)
        .unwrap();
    assert_eq!(summary["open"], false);
    assert_eq!(summary["status"], "closed");
    assert_eq!(summary["detail"], Value::Null);
    assert!(!unopened.exists());
    assert_eq!(server.projects.opened().unwrap().len(), 1);
    assert_eq!(starts.load(Ordering::SeqCst), 0);
    for token in [None, Some("synthetic-agent-bridge-token")] {
        let mut builder = Request::builder()
            .uri(OVERVIEW)
            .header("host", server.address.to_string());
        if let Some(token) = token {
            builder = builder.header("authorization", format!("Bearer {token}"));
        }
        let response = server
            .router
            .clone()
            .oneshot(builder.body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        request(
            &server,
            "GET",
            "/api/v1/projects/missing/team-overview",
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
            &format!("{PROJECT}/conversations/default/team-overview"),
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        request(&server, "POST", OVERVIEW, json!({})).await.0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn team_overview_and_conversation_list_wait_for_slots_but_preserve_owner_failures() {
    let fixture = Fixture::new();
    let (server, _) = server(&fixture).await;
    let other = team(&server, "other", true).await;
    let state = server
        .projects
        .conversation("test-project", &other)
        .unwrap();
    for path in [OVERVIEW.to_owned(), format!("{PROJECT}/conversations")] {
        let held = state
            .work_slots
            .clone()
            .acquire_many_owned(crate::server::WORK_SLOTS as u32)
            .await
            .unwrap();
        let reading = request(&server, "GET", &path, Value::Null);
        tokio::pin!(reading);
        assert!(
            tokio::time::timeout(Duration::from_millis(40), &mut reading)
                .await
                .is_err()
        );
        drop(held);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), reading)
                .await
                .unwrap()
                .0,
            StatusCode::OK
        );
    }
    let owned = state.owned.clone();
    assert!(
        std::thread::spawn(move || {
            let _guard = owned.lock().unwrap();
            panic!("synthetic poisoned owner");
        })
        .join()
        .is_err()
    );
    let (status, body) = request(&server, "GET", OVERVIEW, Value::Null).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body["error"]["code"], "storage_error");
    assert!(body.get("items").is_none());
}

#[tokio::test]
async fn team_overview_reports_missing_roster_records_instead_of_omitting_members() {
    let fixture = Fixture::new();
    let (server, _) = server(&fixture).await;
    let state = server.default_project();
    configure(&state, "Team", None);
    state
        .owned
        .lock()
        .unwrap()
        .conversation
        .decide("missing-member", None, &"seed", |state| {
            state.instances.remove("worker");
            Ok(())
        })
        .unwrap();
    let (status, body) = request(&server, "GET", OVERVIEW, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["items"][0]["detail"]["collaborators"], json!([]));
}

#[tokio::test(flavor = "current_thread")]
async fn team_overview_registry_contention_does_not_block_async_workers() {
    let fixture = Fixture::new();
    let (server, _) = server(&fixture).await;
    let registry = server.projects.registry.clone();
    let (locked, acquired) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel();
    let holder = tokio::task::spawn_blocking(move || {
        let _registry = registry.lock().unwrap();
        locked.send(()).unwrap();
        // Bound the wait so a regression reports a failed assertion instead
        // of hanging the test runtime indefinitely.
        let _ = wait.recv_timeout(Duration::from_secs(3));
    });
    acquired.await.unwrap();
    let reading = request(&server, "GET", OVERVIEW, Value::Null);
    tokio::pin!(reading);
    let started = std::time::Instant::now();
    let yielded = tokio::time::timeout(Duration::from_millis(40), &mut reading).await;
    let elapsed = started.elapsed();
    let _ = release.send(());
    holder.await.unwrap();
    assert!(
        yielded.is_err(),
        "registry contention blocked the async timer"
    );
    assert!(
        elapsed < Duration::from_secs(1),
        "async timer was blocked for {elapsed:?}"
    );
    assert_eq!(reading.await.0, StatusCode::OK);
}

struct DetachedReadFactory {
    owner: Arc<Mutex<Option<std::sync::Weak<Mutex<ProjectController>>>>>,
    reads: Arc<AtomicUsize>,
}

impl ChannelFactory for DetachedReadFactory {
    fn availability(&self, _: &AgentInstance) -> Availability {
        Availability {
            availability: "available",
            detail: Some("synthetic".into()),
        }
    }

    fn detached_availability(
        &self,
    ) -> Option<Arc<dyn Fn(&AgentInstance) -> Availability + Send + Sync>> {
        let owner = self.owner.clone();
        let reads = self.reads.clone();
        Some(Arc::new(move |_| {
            let owner = owner.lock().unwrap().as_ref().unwrap().upgrade().unwrap();
            assert!(
                owner.try_lock().is_ok(),
                "availability read held the owner lock"
            );
            reads.fetch_add(1, Ordering::SeqCst);
            Availability {
                availability: "available",
                detail: Some("synthetic".into()),
            }
        }))
    }

    fn start(&mut self, _: &ChannelContext) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        panic!("read-only routes must not launch an agent")
    }
}

#[tokio::test]
async fn instance_and_overview_availability_reads_release_owner_and_keep_factory_semantics() {
    let fixture = Fixture::new();
    let owner = Arc::new(Mutex::new(None));
    let reads = Arc::new(AtomicUsize::new(0));
    let server = LocalServer::bind_with_channels(
        fixture.config(),
        Box::new(DetachedReadFactory {
            owner: owner.clone(),
            reads: reads.clone(),
        }),
    )
    .await
    .unwrap();
    let state = server.default_project();
    *owner.lock().unwrap() = Some(Arc::downgrade(&state.owned));
    configure(&state, "Detached", Some("chosen-model"));
    let expected = {
        let owner = state.owned.lock().unwrap();
        let state = owner.state().unwrap();
        state
            .instances
            .values()
            .map(|instance| {
                crate::projects::instance_value(&owner, &server.projects.agents, instance).unwrap()
            })
            .collect::<Vec<_>>()
    };
    let (status, instances) =
        request(&server, "GET", &format!("{PROJECT}/instances"), Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(instances["items"], json!(expected));
    assert_eq!(reads.load(Ordering::SeqCst), 3);
    state
        .owned
        .lock()
        .unwrap()
        .conversation
        .decide("automatic-roster", None, &"seed", |state| {
            state.executor_ids.clear();
            Ok(())
        })
        .unwrap();
    let overview = read(&server).await;
    assert_eq!(
        detail(&overview, "default")["collaborators"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    assert_eq!(reads.load(Ordering::SeqCst), 6);
    let expected = {
        let owner = state.owned.lock().unwrap();
        serde_json::to_value(owner.team().unwrap()).unwrap()
    };
    let (status, team) = request(&server, "GET", &format!("{PROJECT}/team"), Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(team, expected);
    assert_eq!(reads.load(Ordering::SeqCst), 9);
}

#[tokio::test]
async fn coordinator_wakeup_http_switches_modes_and_conversation_route_forwards() {
    let fixture = Fixture::new();
    let (server, _starts) = server(&fixture).await;
    let state = server.default_project();
    configure(&state, "Wakeup", None);

    let (status, initial) = request(&server, "GET", PROJECT, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(initial["coordinator_wakeup_mode"], "auto");
    assert!(initial["pending_coordinator_wakeup"].is_null());

    let (status, updated) = request(
        &server,
        "POST",
        &format!("{PROJECT}/coordinator-wakeup"),
        json!({ "action": "set_mode", "command_id": "cmd-wakeup-confirm", "mode": "confirm" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["coordinator_wakeup_mode"], "confirm");

    // Conversation-scoped forward route must also accept coordinator-wakeup.
    let (status, restored) = request(
        &server,
        "POST",
        &format!("{PROJECT}/conversations/default/coordinator-wakeup"),
        json!({ "action": "set_mode", "command_id": "cmd-wakeup-auto", "mode": "auto" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{restored}");
    assert_eq!(restored["coordinator_wakeup_mode"], "auto");
}
