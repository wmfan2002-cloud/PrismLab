//! Production stdio bridge -> real Axum/security/project routes -> real SQLite.
//! Only external Agent channels are synthetic; no test mode enters production.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs,
    io::{Read, Write},
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::middleware;
use prismlab_collaboration::{
    AgentInstance, AgentRuntime, Availability, ChannelContext, ChannelFactory, CollaborationError,
    ControlMode, LabControl, MessageAuthor, MessageKind, NativeChannel, ProjectController,
    TurnState,
};
use prismlab_domain::{NativeSessionId, ProjectId, TaskId};
use prismlab_host::{
    ChannelEvent, ChannelPermissionDecision, ChannelShutdown, ChannelTurnOutcome, WorkspaceLease,
};
use prismlab_runtime::process::{ProcessExit, WriteOutcome};
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::oneshot, task::JoinHandle};

use crate::{projects::Projects, security::Security, server::AppState};

static NEXT: AtomicU64 = AtomicU64::new(0);
const UI_TOKEN: &str = "synthetic-browser-token-not-a-bridge-capability";

#[path = "coordinator_plans_http.rs"]
mod coordinator_plans_http;
#[path = "customization_http.rs"]
mod customization_http;
#[path = "direct_restart_http.rs"]
mod direct_restart_http;
#[path = "feed_http.rs"]
mod feed_http;
#[path = "feed_stream_http.rs"]
mod feed_stream_http;
#[path = "lifecycle_http.rs"]
mod lifecycle_http;
#[path = "material_evidence_http.rs"]
mod material_evidence_http;
#[path = "materials_http.rs"]
mod materials_http;
#[path = "message_references_http.rs"]
mod message_references_http;
#[path = "native_question_http.rs"]
mod native_question_http;
#[path = "push_visual_qa.rs"]
mod push_visual_qa;
#[path = "workflow_http.rs"]
mod workflow_http;

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "prismlab-bridge-project-{}-{time}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        for name in ["workspace", "private"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        Self { root }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let (Ok(root), Ok(parent)) = (
            fs::canonicalize(&self.root),
            fs::canonicalize(std::env::temp_dir()),
        ) && root.parent() == Some(parent.as_path())
            && root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("prismlab-bridge-project-")
        {
            let _ = fs::remove_dir_all(root);
        }
    }
}

#[derive(Default)]
struct Peer {
    context: Option<ChannelContext>,
    events: VecDeque<ChannelEvent>,
    turns: Vec<String>,
    inputs: Vec<String>,
    closed: bool,
    questions: Vec<(String, prismlab_host::ChannelQuestionAnswer)>,
}

#[derive(Clone, Default)]
struct SyntheticFactory(Arc<Mutex<BTreeMap<String, Arc<Mutex<Peer>>>>>);

impl SyntheticFactory {
    fn peer(&self, instance: &str) -> Arc<Mutex<Peer>> {
        self.0
            .lock()
            .unwrap()
            .values()
            .find(|peer| {
                let peer = peer.lock().unwrap();
                !peer.closed && peer.context.as_ref().unwrap().instance.instance_id == instance
            })
            .cloned()
            .expect("synthetic channel was actually opened")
    }

    fn context(&self, instance: &str) -> ChannelContext {
        self.peer(instance).lock().unwrap().context.clone().unwrap()
    }

    fn finish(&self, instance: &str) {
        let peer = self.peer(instance);
        let mut peer = peer.lock().unwrap();
        let turn_key = peer.turns.last().unwrap().clone();
        peer.events.push_back(ChannelEvent::TurnEnded {
            turn_key,
            outcome: ChannelTurnOutcome::Completed,
            usage: None,
        });
    }

    fn text(&self, instance: &str, message_id: &str, text: &str) {
        let peer = self.peer(instance);
        let mut peer = peer.lock().unwrap();
        let turn_key = peer.turns.last().unwrap().clone();
        peer.events.push_back(ChannelEvent::AssistantText {
            turn_key,
            message_id: message_id.into(),
            text: text.into(),
            delta: false,
        });
    }

    /// One synthetic native tool fact for the visual fixture's activity rows.
    fn tool(&self, instance: &str, item: &str, name: &str, done: bool, payload: Value) {
        let peer = self.peer(instance);
        let mut peer = peer.lock().unwrap();
        let turn_key = peer.turns.last().unwrap().clone();
        if let Some(text) = payload["streamed"].as_str() {
            peer.events.push_back(ChannelEvent::ToolOutput {
                turn_key: turn_key.clone(),
                item_id: item.into(),
                name: name.into(),
                text: text.into(),
                delta: true,
            });
        }
        peer.events.push_back(ChannelEvent::ToolObserved {
            turn_key,
            item_id: item.into(),
            name: name.into(),
            completed: done,
            duration_ms: payload["durationMs"].as_u64(),
            payload,
        });
    }
}

impl ChannelFactory for SyntheticFactory {
    fn availability(&self, _: &AgentInstance) -> Availability {
        Availability {
            availability: "available",
            detail: Some("synthetic channel; no Agent executable".into()),
        }
    }

    fn runtime_version(&self, _: &AgentInstance) -> String {
        "synthetic-project-bridge-test".into()
    }

    fn start(
        &mut self,
        context: &ChannelContext,
    ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        let peer = Arc::new(Mutex::new(Peer {
            context: Some(context.clone()),
            events: VecDeque::from([
                ChannelEvent::InputReady,
                ChannelEvent::Ready {
                    native_session: NativeSessionId::new(format!("native-{}", context.session_id))
                        .unwrap(),
                    resumed: false,
                },
            ]),
            ..Default::default()
        }));
        self.0
            .lock()
            .unwrap()
            .insert(context.attempt_id.clone(), peer.clone());
        Ok(Box::new(SyntheticChannel(peer)))
    }
}

struct SyntheticChannel(Arc<Mutex<Peer>>);

impl NativeChannel for SyntheticChannel {
    fn ready(&self) -> bool {
        !self.0.lock().unwrap().closed
    }

    fn send_turn(&mut self, id: &str, text: &str) -> Result<u64, CollaborationError> {
        // Match the real native transport's frame budget; an unconstrained
        // fake otherwise masks oversized batches of attached evidence.
        if json!({"id":id,"method":"turn/start","params":{"input":[{"type":"text","text":text}]}})
            .to_string()
            .len()
            > prismlab_runtime::process::ProcessLimits::default().max_frame_bytes
        {
            return Err(CollaborationError::InvalidInput);
        }
        let mut peer = self.0.lock().unwrap();
        peer.turns.push(id.into());
        peer.inputs.push(text.into());
        let write_id = peer.turns.len() as u64;
        peer.events.extend([
            ChannelEvent::WriteCompleted {
                write_id,
                turn_key: Some(id.into()),
                outcome: WriteOutcome::Written { bytes: text.len() },
            },
            ChannelEvent::InputAccepted {
                turn_key: id.into(),
                native_turn: Some(format!("native-{id}")),
            },
            ChannelEvent::TurnStarted {
                turn_key: id.into(),
                native_turn: Some(format!("native-{id}")),
            },
        ]);
        Ok(write_id)
    }

    fn interrupt(&mut self, id: &str) -> Result<u64, CollaborationError> {
        let mut peer = self.0.lock().unwrap();
        peer.events.push_back(ChannelEvent::TurnEnded {
            turn_key: id.into(),
            outcome: ChannelTurnOutcome::Interrupted,
            usage: None,
        });
        Ok(peer.turns.len() as u64 + 1)
    }

    fn permission(
        &mut self,
        _: &str,
        _: ChannelPermissionDecision,
    ) -> Result<u64, CollaborationError> {
        Ok(1000)
    }

    fn question(
        &mut self,
        id: &str,
        answer: prismlab_host::ChannelQuestionAnswer,
    ) -> Result<u64, CollaborationError> {
        let mut peer = self.0.lock().unwrap();
        peer.questions.push((id.into(), answer));
        Ok(2000 + peer.questions.len() as u64)
    }

    fn poll(&mut self, limit: usize) -> Result<Vec<ChannelEvent>, CollaborationError> {
        let mut peer = self.0.lock().unwrap();
        let count = limit.min(peer.events.len());
        Ok(peer.events.drain(..count).collect())
    }

    fn shutdown(&mut self) -> Result<ChannelShutdown, CollaborationError> {
        let mut peer = self.0.lock().unwrap();
        let exit = ProcessExit {
            success: true,
            code: Some(0),
        };
        let events = if peer.closed {
            vec![]
        } else {
            peer.closed = true;
            vec![ChannelEvent::ProcessExited(exit)]
        };
        Ok(ChannelShutdown {
            events,
            leader_exit: Some(exit),
            termination_error: None,
            wait_error: None,
            complete: true,
            timed_out: false,
            batch_limit_reached: false,
        })
    }
}

struct LiveProject {
    endpoint: String,
    state: AppState,
    projects: Arc<Projects>,
    factory: SyntheticFactory,
    stop: Option<oneshot::Sender<()>>,
    server: Option<JoinHandle<()>>,
}

impl LiveProject {
    async fn start(fixture: &Fixture, project_id: &str) -> Self {
        Self::start_in(fixture, project_id, ControlMode::Automatic).await
    }

    /// A person decides native approvals only in Fine mode; Automatic mode
    /// approves each native request once by itself (2026-10-25 decision).
    async fn start_fine(fixture: &Fixture, project_id: &str) -> Self {
        Self::start_in(fixture, project_id, ControlMode::Fine).await
    }

    async fn start_in(fixture: &Fixture, project_id: &str, mode: ControlMode) -> Self {
        Self::start_in_with_directory(
            fixture,
            project_id,
            mode,
            crate::agents::AgentDirectory::load(None, |_| None),
        )
        .await
    }

    async fn start_in_with_directory(
        fixture: &Fixture,
        project_id: &str,
        mode: ControlMode,
        directory: crate::agents::AgentDirectory,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let endpoint = format!("http://{address}/api/bridge/v1");
        let token = Arc::new(UI_TOKEN.to_owned());
        let factory = SyntheticFactory::default();
        let lease = WorkspaceLease::acquire(
            &fixture.root.join("workspace"),
            &fixture.root.join("private"),
            ProjectId::new(project_id).unwrap(),
        )
        .unwrap();
        let mut owner = ProjectController::open(
            lease,
            project_id.into(),
            token.to_string(),
            Box::new(factory.clone()),
            endpoint.clone(),
        )
        .unwrap();
        for (id, runtime) in [
            ("main", AgentRuntime::Codex),
            ("worker", AgentRuntime::Claude),
            ("other-worker", AgentRuntime::Codex),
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
                        label: id.into(),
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
                vec!["worker".into(), "other-worker".into()],
                mode,
            )
            .unwrap();
        owner
            .authorize("authorize", owner.state().unwrap().version, true, true, 20)
            .unwrap();
        let state = AppState::new(owner, token.clone());
        let projects = Projects::new(
            state.clone(),
            token.clone(),
            endpoint.clone(),
            Arc::new(directory),
        )
        .unwrap();
        {
            let mut owner = state.owned.lock().unwrap();
            let version = owner.state().unwrap().version;
            owner
                .send(
                    "user-message",
                    version,
                    "Use the structured collaboration tools.",
                )
                .unwrap();
            for _ in 0..3 {
                owner.tick().unwrap();
            }
        }
        crate::feed_stream::publish(&projects);
        let router =
            crate::projects::routes(projects.clone()).layer(middleware::from_fn_with_state(
                Security {
                    host: address.to_string(),
                    origin: format!("http://{address}"),
                    token,
                },
                crate::security::protect,
            ));
        let (stop, stopped) = oneshot::channel();
        let server = tokio::spawn(async move {
            axum::serve(listener, router)
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await
                .unwrap();
        });
        Self {
            endpoint,
            state,
            projects,
            factory,
            stop: Some(stop),
            server: Some(server),
        }
    }

    fn tick(&self) {
        let mut owner = self.state.owned.lock().unwrap();
        for _ in 0..3 {
            owner.tick().unwrap();
        }
    }

    async fn bridge(&self, instance: &str, requests: Vec<Value>) -> Vec<Value> {
        let context = self.factory.context(instance);
        run_bridge(&self.endpoint, &context.bridge_token, requests).await
    }

    async fn close(mut self) {
        self.projects.shutdown().unwrap();
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(server) = self.server.take() {
            tokio::time::timeout(Duration::from_secs(5), server)
                .await
                .unwrap()
                .unwrap();
        }
    }
}

impl Drop for LiveProject {
    fn drop(&mut self) {
        let _ = self.projects.shutdown();
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(server) = self.server.take() {
            server.abort();
        }
    }
}

struct OwnedBridge(Child);
impl Drop for OwnedBridge {
    fn drop(&mut self) {
        // This handle belongs only to the bridge subprocess created below.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn bridge_binary() -> PathBuf {
    let executable = std::env::current_exe().unwrap();
    let binary = executable
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(if cfg!(windows) {
            "prismlab-bridge.exe"
        } else {
            "prismlab-bridge"
        });
    assert!(
        binary.is_file(),
        "build prismlab-web --bin prismlab-bridge in the same CARGO_TARGET_DIR before library integration tests"
    );
    binary
}

fn run_bridge_process(endpoint: &str, token: &str, requests: Vec<Value>) -> Output {
    let mut command = Command::new(bridge_binary());
    command
        .env("PRISMLAB_BRIDGE_URL", endpoint)
        .env("PRISMLAB_BRIDGE_TOKEN", token)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = OwnedBridge(command.spawn().unwrap());
    let stdout = child.0.stdout.take().unwrap();
    let stderr = child.0.stderr.take().unwrap();
    let output = thread::spawn(move || {
        let mut bytes = vec![];
        stdout.take(1024 * 1024).read_to_end(&mut bytes).unwrap();
        bytes
    });
    let errors = thread::spawn(move || {
        let mut bytes = vec![];
        stderr.take(1024 * 1024).read_to_end(&mut bytes).unwrap();
        bytes
    });
    let mut input = child.0.stdin.take().unwrap();
    for request in requests {
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "owned production bridge did not finish its bounded test requests"
        );
        thread::sleep(Duration::from_millis(10));
    };
    Output {
        status,
        stdout: output.join().unwrap(),
        stderr: errors.join().unwrap(),
    }
}

async fn run_bridge(endpoint: &str, token: &str, requests: Vec<Value>) -> Vec<Value> {
    let endpoint = endpoint.to_owned();
    let secret = token.to_owned();
    let token = token.to_owned();
    let output =
        tokio::task::spawn_blocking(move || run_bridge_process(&endpoint, &token, requests))
            .await
            .unwrap();
    assert!(
        output.status.success(),
        "production bridge exited {:?}: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr).replace(&secret, "[redacted]")
    );
    assert!(output.stderr.is_empty());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(!stdout.contains(&secret));
    stdout
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn tool(id: Value, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":arguments}})
}
fn requirement(goal: &str) -> Value {
    json!({"goal":goal,"work_scope":"shared workspace","deliverables":["result.txt"],"acceptance_criteria":["reported evidence"]})
}
fn result(response: &Value) -> Value {
    assert_eq!(response["result"]["isError"], false, "{response}");
    serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}
fn names(response: &Value) -> BTreeSet<String> {
    response["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

fn expected_tool_names(role: MessageAuthor) -> BTreeSet<String> {
    prismlab_collaboration::tool_descriptions(role)
        .into_iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_bridge_reaches_role_scoped_project_tools_and_idempotent_task_run_effects() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "bridge-project").await;
    let dispatch = tool(
        json!(1),
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement("first task")}),
    );
    let responses = project.bridge("main", vec![
        json!({"jsonrpc":"2.0","id":"initialize","method":"initialize","params":{"protocolVersion":"2024-11-05"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":"main-tools","method":"tools/list"}),
        dispatch.clone(), dispatch,
        tool(json!(1), "lab_dispatch", json!({"instance_id":"worker","requirements":requirement("changed contents with same request ID")})),
        tool(json!(2), "lab_dispatch", json!({"instance_id":"other-worker","requirements":requirement("second task")})),
        tool(json!(3), "lab_submit", json!({"adopted_revision":1,"summary":"coordinator cannot submit","artifacts":[],"checks":[],"remaining_work":[]})),
    ]).await;
    assert_eq!(responses.len(), 7);
    assert_eq!(responses[0]["result"]["serverInfo"]["name"], "prismlab");
    let coordinator_tools = names(&responses[1]);
    assert_eq!(
        coordinator_tools,
        expected_tool_names(MessageAuthor::Coordinator)
    );
    for required in ["lab_dispatch", "lab_save_plan", "lab_review"] {
        assert!(coordinator_tools.contains(required), "missing {required}");
    }
    assert!(!coordinator_tools.contains("lab_submit"));
    let first = result(&responses[2]);
    assert_eq!(result(&responses[3]), first);
    assert_eq!(responses[4]["result"]["isError"], true);
    let second = result(&responses[5]);
    assert_eq!(responses[6]["result"]["isError"], true);
    assert_ne!(first["task_id"], second["task_id"]);
    project.factory.finish("main");
    project.tick();
    let task_id = first["task_id"].as_str().unwrap();
    let run_id = first["run_id"].as_str().unwrap();
    let other_task_id = second["task_id"].as_str().unwrap();
    let submission = json!({"adopted_revision":1,"summary":"worker evidence","artifacts":["result.txt"],"checks":["synthetic check"],"remaining_work":[]});
    let mut forged = submission.clone();
    forged["project_id"] = json!("another-project");
    forged["task_id"] = second["task_id"].clone();
    forged["run_id"] = second["run_id"].clone();
    forged["instance_id"] = json!("other-worker");
    let responses = project.bridge("worker", vec![
        json!({"jsonrpc":"2.0","id":"worker-tools","method":"tools/list","params":{"role":"coordinator","project_id":"another-project"}}),
        tool(json!(90), "lab_dispatch", json!({"instance_id":"other-worker","requirements":requirement("forbidden worker dispatch")})),
        tool(json!(91), "lab_submit", forged),
        tool(json!(1), "lab_submit", submission.clone()),
        tool(json!(1), "lab_submit", submission),
        tool(json!(1), "lab_submit", json!({"adopted_revision":1,"summary":"conflicting report","artifacts":[],"checks":[],"remaining_work":[]})),
        tool(json!(2), "lab_question", json!({"question":"Please review the reported evidence."})),
    ]).await;
    let executor_tools = names(&responses[0]);
    assert_eq!(executor_tools, expected_tool_names(MessageAuthor::Executor));
    for required in [
        "lab_adopt_revision",
        "lab_task_status",
        "lab_submit",
        "lab_question",
    ] {
        assert!(executor_tools.contains(required), "missing {required}");
    }
    assert!(!executor_tools.contains("lab_dispatch"));
    assert_eq!(responses[1]["result"]["isError"], true);
    assert_eq!(responses[2]["result"]["isError"], true);
    let submitted = result(&responses[3]);
    assert_eq!(submitted["applied"], true);
    assert_eq!(result(&responses[4]), submitted);
    assert_eq!(responses[5]["result"]["isError"], true);
    let question = result(&responses[6]);
    {
        let owner = project.state.owned.lock().unwrap();
        assert_eq!(
            owner.application.task_page(None, 256).unwrap().items.len(),
            2
        );
        let task = owner
            .application
            .task(&TaskId::new(task_id).unwrap())
            .unwrap()
            .task;
        assert_eq!(task.project_id().as_str(), "bridge-project");
        assert_eq!(task.runs().len(), 1);
        assert_eq!(task.runs()[0].id.as_str(), run_id);
        assert_eq!(task.runs()[0].instance_id.as_str(), "worker");
        assert!(task.runs()[0].started);
        assert_eq!(task.submissions().len(), 1);
        assert!(task.current_review_candidate().is_some());
        assert!(
            owner
                .application
                .task(&TaskId::new(other_task_id).unwrap())
                .unwrap()
                .task
                .submissions()
                .is_empty()
        );
        let messages = owner
            .conversation
            .messages(None, Some(task_id), 256)
            .unwrap()
            .items;
        let submissions = messages
            .iter()
            .filter(|message| message.kind == MessageKind::Submission)
            .collect::<Vec<_>>();
        assert_eq!(submissions.len(), 1);
        assert_eq!(submissions[0].author, MessageAuthor::Executor);
        assert_eq!(submissions[0].instance_id.as_deref(), Some("worker"));
        assert_eq!(submissions[0].task_id.as_deref(), Some(task_id));
        assert_eq!(submissions[0].run_id.as_deref(), Some(run_id));
        let state = owner.state().unwrap();
        let question = state
            .questions
            .get(question["question_id"].as_str().unwrap())
            .unwrap();
        assert_eq!(question.task_id.as_deref(), Some(task_id));
        assert_eq!(question.run_id.as_deref(), Some(run_id));
        assert_eq!(question.instance_id, "worker");
    }
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_bridge_rejects_other_project_browser_and_revoked_capabilities() {
    let first_fixture = Fixture::new();
    let second_fixture = Fixture::new();
    let first = LiveProject::start(&first_fixture, "first-project").await;
    let second = LiveProject::start(&second_fixture, "second-project").await;
    let request = json!({"jsonrpc":"2.0","id":"scoped-list","method":"tools/list"});
    let first_context = first.factory.context("main");
    let second_context = second.factory.context("main");
    assert_ne!(first_context.bridge_token, second_context.bridge_token);
    assert!(
        names(
            &run_bridge(
                &second.endpoint,
                &second_context.bridge_token,
                vec![request.clone()]
            )
            .await[0]
        )
        .contains("lab_dispatch")
    );
    for token in [first_context.bridge_token.as_str(), UI_TOKEN] {
        let response = run_bridge(&second.endpoint, token, vec![request.clone()]).await;
        assert_eq!(response[0]["id"], "scoped-list");
        assert_eq!(response[0]["error"]["code"], -32000);
        assert!(response[0].get("result").is_none());
    }
    {
        let owner = second.state.owned.lock().unwrap();
        assert!(
            owner
                .application
                .task_page(None, 256)
                .unwrap()
                .items
                .is_empty()
        );
        assert!(owner.state().unwrap().questions.is_empty());
    }
    second.projects.shutdown().unwrap();
    let revoked = run_bridge(
        &second.endpoint,
        &second_context.bridge_token,
        vec![request],
    )
    .await;
    assert_eq!(revoked[0]["error"]["code"], -32000);
    first.close().await;
    second.close().await;
}

/// Explicit visual-QA input, not a production mock mode. Default tests never
/// retain state. Run with `--ignored --nocapture write_chat_visual_fixture`.
#[test]
#[ignore = "writes a retained synthetic Project under target/chat-visual-fixture for browser QA"]
fn write_chat_visual_fixture() {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target/chat-visual-fixture");
    fs::create_dir_all(&parent).unwrap();
    let root = fs::canonicalize(parent)
        .unwrap()
        .join(format!("synthetic-{}-{time}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for name in ["workspace", "private"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    let project_id = "chat-visual-synthetic";
    let open = |factory: SyntheticFactory| {
        ProjectController::open(
            WorkspaceLease::acquire(
                &root.join("workspace"),
                &root.join("private"),
                ProjectId::new(project_id).unwrap(),
            )
            .unwrap(),
            "协作工作台 · 合成 QA".into(),
            UI_TOKEN.into(),
            Box::new(factory),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap()
    };
    let tick = |owner: &mut ProjectController| {
        for _ in 0..3 {
            owner.tick().unwrap();
        }
    };
    let factory = SyntheticFactory::default();
    let mut owner = open(factory.clone());
    for (id, runtime, label) in [
        ("main", AgentRuntime::Codex, "Codex 主控 · 合成 QA"),
        ("worker", AgentRuntime::Claude, "Claude Code · 合成 QA"),
        (
            "other-worker",
            AgentRuntime::Codex,
            "Codex 执行者 · 合成 QA",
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
            "select-main",
            owner.state().unwrap().version,
            "main",
            vec!["worker".into(), "other-worker".into()],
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
            "qa-user-message",
            owner.state().unwrap().version,
            "【合成 QA】请把协作工作台的验证分成两项：核对任务结果回流，以及检查主控中断后的恢复提示。这里只检查界面，不运行真实 Agent。",
        )
        .unwrap();
    tick(&mut owner);
    let main_context = factory.context("main");
    let mut tasks = Vec::new();
    for (index, instance, goal) in [
        (1, "worker", "【合成 QA】核对任务提交与结果回流"),
        (2, "other-worker", "【合成 QA】检查会话恢复与未知副作用提示"),
    ] {
        let response = owner
            .bridge(
                &main_context.bridge_token,
                tool(
                    json!(index),
                    "lab_dispatch",
                    json!({"instance_id":instance,"requirements":{
                        "goal":goal,
                        "work_scope":"仅合成 QA 工作区，不读写个人配置、不调用真实模型",
                        "deliverables":["synthetic-qa-notes.md"],
                        "acceptance_criteria":["界面清楚区分提交、完成、待答与待核对状态"]
                    }}),
                ),
            )
            .unwrap()
            .unwrap();
        tasks.push(result(&response));
    }
    // Codex-shaped coordinator items: a finished search command with native
    // duration and a file change with a diff, for the console's activity rows.
    let search = json!({"type":"commandExecution","command":"rg -n \"lab_submit\" docs/architecture","cwd":"workspace","status":"inProgress"});
    factory.tool("main", "qa-search", "commandExecution", false, search);
    factory.tool(
        "main",
        "qa-search",
        "commandExecution",
        true,
        json!({"type":"commandExecution","command":"rg -n \"lab_submit\" docs/architecture","cwd":"workspace","status":"completed","exitCode":0,"durationMs":412,
            "streamed":"docs/architecture/COLLABORATION_PROMPTS.md:41: lab_submit 回报采用的修订号\n",
            "aggregatedOutput":"docs/architecture/COLLABORATION_PROMPTS.md:41: lab_submit 回报采用的修订号\ndocs/architecture/HOST_CONTRACTS.md:88: 提交不等于完成\n"}),
    );
    factory.tool(
        "main",
        "qa-plan-file",
        "fileChange",
        true,
        json!({"type":"fileChange","status":"completed","changes":[{"path":"synthetic-qa-plan.md","kind":{"type":"add"},"diff":"# 合成 QA 计划\n\n- 结果回流：Claude Code\n- 恢复提示：Codex 执行者\n"}]}),
    );
    factory.text(
        "main",
        "qa-plan",
        "【合成 QA】我已分别派发两项验证。Claude Code 负责结果回流，另一位 Codex 执行者负责恢复提示。你可以在右侧展开每个任务，查看独立消息和实际 Run 归属。",
    );
    tick(&mut owner);
    // Claude-shaped executor items: they belong to the Run view, not main.
    factory.tool(
        "worker",
        "qa-worker-test",
        "Bash",
        false,
        json!({"type":"tool_use","input":{"command":"cargo test -p prismlab-collaboration feed"}}),
    );
    factory.tool(
        "worker",
        "qa-worker-test",
        "Bash",
        true,
        json!({"type":"tool_result","content":"test result: ok. 16 passed; 0 failed","is_error":false}),
    );
    factory.tool(
        "worker",
        "qa-worker-edit",
        "Edit",
        false,
        json!({"type":"tool_use","input":{"file_path":"synthetic-qa-notes.md","old_string":"待核对\n","new_string":"已核对：提交、验收与恢复\n","replace_all":false}}),
    );
    factory.tool(
        "worker",
        "qa-worker-edit",
        "Edit",
        true,
        json!({"type":"tool_result","content":"The file synthetic-qa-notes.md has been updated.","is_error":false}),
    );
    factory.text(
        "worker",
        "qa-worker-result",
        "【合成 QA】已整理提交、验收与恢复三种状态的区别。下面通过结构化提交入口回报，不把普通聊天文字当成任务完成。",
    );
    let worker_context = factory.context("worker");
    let response = owner
        .bridge(
            &worker_context.bridge_token,
            tool(
                json!(1),
                "lab_submit",
                json!({
                    "adopted_revision":1,
                    "summary":"【合成 QA】结果回流样例已提交，等待主控验收。",
                    "artifacts":["synthetic-qa-notes.md"],
                    "checks":["合成输入经公开协作 API 写入真实 SQLite；并非真实 Agent 测试"],
                    "remaining_work":["真实 Agent 协作需另行授权与测试"]
                }),
            ),
        )
        .unwrap()
        .unwrap();
    assert_eq!(result(&response)["applied"], true);
    let other_context = factory.context("other-worker");
    let response = owner
        .bridge(
            &other_context.bridge_token,
            tool(
                json!(1),
                "lab_question",
                json!({"question":"【合成 QA】恢复前需要核对旧进程及已有文件。这个提示是否足够清楚？主控或用户可以回答。"}),
            ),
        )
        .unwrap()
        .unwrap();
    let question = result(&response);
    factory.finish("worker");
    factory.finish("main");
    tick(&mut owner);
    factory.text(
        "main",
        "qa-summary",
        "【合成 QA】第一项结果已回到主对话，第二项提出了一个待答问题。此快照会保留本轮处理结果未知的状态，用来检查“核对并恢复原会话”的界面；不代表真实模型已经运行。",
    );
    tick(&mut owner);
    fs::write(
        root.join("workspace/synthetic-qa-notes.md"),
        "# 合成 QA 资料\n\n此文件由 ignored fixture writer 创建。所有 Agent 文本和原生会话事实均来自内存 SyntheticFactory；未启动外部 Agent，未读取个人配置或凭据，未调用模型。Task、Run、消息、提问和提交均经公开 ProjectController/bridge API 写入真实 SQLite。\n",
    )
    .unwrap();
    owner
        .authorize(
            "disable-execution",
            owner.state().unwrap().version,
            false,
            false,
            30,
        )
        .unwrap();
    owner
        .control("pause-qa", owner.state().unwrap().version, "pause")
        .unwrap();
    let session = owner.application.session(&main_context.session_id).unwrap();
    assert!(session.native_session_id.is_some());
    let native_session = session.native_session_id.clone().unwrap();
    assert!(
        owner
            .conversation
            .active_turns()
            .unwrap()
            .iter()
            .any(|turn| {
                turn.session_id == main_context.session_id && turn.state == TurnState::Running
            })
    );
    // Synthetic channels own memory only, not subprocesses. Drop them without a
    // terminal fact to reproduce a lost owner with unknown native completion.
    drop(owner);
    drop(factory);
    let verifier = SyntheticFactory::default();
    let mut owner = open(verifier.clone());
    tick(&mut owner);
    let state = owner.state().unwrap();
    assert!(!state.authorization.native_config);
    assert!(!state.authorization.model_calls);
    assert_eq!(state.control, LabControl::Paused);
    assert!(verifier.0.lock().unwrap().is_empty());
    let recovery = owner.recovery().unwrap().unwrap();
    assert!(recovery.available);
    assert_eq!(recovery.session_id, main_context.session_id);
    let turns = owner.conversation.active_turns().unwrap();
    assert!(turns.iter().all(|turn| turn.state == TurnState::Reconcile));
    let stored_tasks = owner.application.task_page(None, 256).unwrap().items;
    assert_eq!(stored_tasks.len(), 2);
    assert!(stored_tasks.iter().all(|view| view.task.runs().len() == 1));
    assert_eq!(state.questions.len(), 1);
    let manifest = json!({
        "purpose":"synthetic browser visual QA; never evidence of real Agent/model execution",
        "project_id":project_id,
        "workspace":root.join("workspace"),
        "private_state":root.join("private"),
        "source":"#[ignore] write_chat_visual_fixture; real ProjectController and SQLite; in-memory SyntheticFactory",
        "external_agent_processes":0,
        "model_calls":0,
        "personal_config_or_credentials_read":false,
        "authorization":state.authorization,
        "control":state.control,
        "coordinator_session":main_context.session_id,
        "synthetic_native_session":native_session,
        "recovery":recovery,
        "tasks":tasks,
        "question":question,
        "active_turns":turns,
        "message_count":owner.conversation.messages(None, None, 256).unwrap().items.len()
    });
    owner.shutdown().unwrap();
    drop(owner);
    drop(verifier);
    let manifest_path = root.join("QA-FIXTURE.json");
    fs::write(
        &manifest_path,
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    println!("Synthetic visual QA snapshot: {}", manifest_path.display());
}
