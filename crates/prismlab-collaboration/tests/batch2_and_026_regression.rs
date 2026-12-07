use prismlab_application::{Command, CommandRequest, Requirements};
use prismlab_collaboration::{
    AgentInstance, AgentRuntime, Availability, ChannelContext, ChannelFactory, CollaborationError,
    ControlMode, ControlScope, CoordinatorWakeupMode, DispatchResources, LibraryEntry,
    LibraryMetadata, MessageDelivery, NativeChannel, ProjectController,
    ResourceExecutorCapabilities, SkillText, TaskDispatchRequest, TurnState,
};
use prismlab_domain::{NativeSessionId, ProjectId, TaskId, TaskStatus};
use prismlab_host::{
    ChannelEvent, ChannelPermissionDecision, ChannelShutdown, ChannelTurnOutcome, WorkspaceLease,
};
use prismlab_runtime::process::{ProcessExit, WriteOutcome};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

static NEXT: AtomicU64 = AtomicU64::new(1);

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-collab-b3-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).unwrap();
        for dir in ["work", "private", "registry"] {
            std::fs::create_dir(root.join(dir)).unwrap();
        }
        Self { root }
    }

    fn owner(&self, harness: Harness) -> ProjectController {
        self.owner_factory(Box::new(TestFactory::new(harness)))
    }

    fn owner_factory(&self, factory: Box<dyn ChannelFactory>) -> ProjectController {
        ProjectController::open(
            WorkspaceLease::acquire(
                &self.root.join("work"),
                &self.root.join("private"),
                ProjectId::new("project").unwrap(),
            )
            .unwrap(),
            "Test".into(),
            "user-token".into(),
            factory,
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[derive(Default)]
struct Peer {
    context: Option<ChannelContext>,
    events: VecDeque<ChannelEvent>,
    turns: Vec<(String, String)>,
    permissions: Vec<(String, ChannelPermissionDecision)>,
    closed: bool,
    shutdown_calls: usize,
}

#[derive(Clone, Default)]
struct Harness(Arc<Mutex<BTreeMap<String, Arc<Mutex<Peer>>>>>);

impl Harness {
    fn peer(&self, instance: &str) -> Arc<Mutex<Peer>> {
        self.0
            .lock()
            .unwrap()
            .values()
            .find(|p| {
                let peer = p.lock().unwrap();
                peer.context.as_ref().unwrap().instance.instance_id == instance && !peer.closed
            })
            .cloned()
            .unwrap()
    }

    fn token(&self, instance: &str) -> String {
        self.peer(instance)
            .lock()
            .unwrap()
            .context
            .as_ref()
            .unwrap()
            .bridge_token
            .clone()
    }

    fn finish(&self, instance: &str, outcome: ChannelTurnOutcome) {
        let peer = self.peer(instance);
        let mut peer = peer.lock().unwrap();
        let turn = peer.turns.last().unwrap().0.clone();
        peer.events.push_back(ChannelEvent::TurnEnded {
            turn_key: turn,
            outcome,
            usage: None,
        });
    }
}

struct TestFactory {
    harness: Harness,
    no_bridge_instances: BTreeSet<String>,
    library_entries: Vec<LibraryEntry>,
    skill_texts: BTreeMap<String, SkillText>,
}

impl TestFactory {
    fn new(harness: Harness) -> Self {
        Self {
            harness,
            no_bridge_instances: BTreeSet::new(),
            library_entries: Vec::new(),
            skill_texts: BTreeMap::new(),
        }
    }
}

impl ChannelFactory for TestFactory {
    fn availability(&self, _: &AgentInstance) -> Availability {
        Availability {
            availability: "available",
            detail: Some("synthetic only".into()),
        }
    }

    fn runtime_version(&self, _: &AgentInstance) -> String {
        "synthetic-1".into()
    }

    fn can_coordinate(&self, instance: &AgentInstance) -> bool {
        !self.no_bridge_instances.contains(&instance.instance_id)
    }

    fn library(&self) -> Vec<LibraryEntry> {
        self.library_entries.clone()
    }

    fn skill_text(&self, id: &str, _file: Option<&str>) -> Result<SkillText, CollaborationError> {
        self.skill_texts
            .get(id)
            .cloned()
            .ok_or(CollaborationError::NotFound)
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
                    native_session: NativeSessionId::new(
                        context
                            .resume_native
                            .clone()
                            .unwrap_or_else(|| format!("native-{}", context.session_id)),
                    )
                    .unwrap(),
                    resumed: context.resume_native.is_some(),
                },
            ]),
            ..Default::default()
        }));
        self.harness
            .0
            .lock()
            .unwrap()
            .insert(context.attempt_id.clone(), peer.clone());
        Ok(Box::new(FakeChannel(peer)))
    }
}

struct FakeChannel(Arc<Mutex<Peer>>);

impl NativeChannel for FakeChannel {
    fn ready(&self) -> bool {
        true
    }

    fn send_turn(&mut self, id: &str, text: &str) -> Result<u64, CollaborationError> {
        let mut peer = self.0.lock().unwrap();
        peer.turns.push((id.into(), text.into()));
        let count = peer.turns.len() as u64;
        peer.events.extend([
            ChannelEvent::WriteCompleted {
                write_id: count,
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
        Ok(count)
    }

    fn interrupt(&mut self, id: &str) -> Result<u64, CollaborationError> {
        let mut peer = self.0.lock().unwrap();
        peer.events.extend([
            ChannelEvent::WriteCompleted {
                write_id: 1000,
                turn_key: Some(id.into()),
                outcome: WriteOutcome::Written { bytes: 1 },
            },
            ChannelEvent::TurnEnded {
                turn_key: id.into(),
                outcome: ChannelTurnOutcome::Interrupted,
                usage: None,
            },
        ]);
        Ok(1000)
    }

    fn permission(
        &mut self,
        id: &str,
        decision: ChannelPermissionDecision,
    ) -> Result<u64, CollaborationError> {
        let mut peer = self.0.lock().unwrap();
        peer.permissions.push((id.into(), decision));
        Ok(1000 + peer.permissions.len() as u64)
    }

    fn poll(&mut self, limit: usize) -> Result<Vec<ChannelEvent>, CollaborationError> {
        let mut peer = self.0.lock().unwrap();
        let count = limit.min(peer.events.len());
        Ok(peer.events.drain(..count).collect())
    }

    fn shutdown(&mut self) -> Result<ChannelShutdown, CollaborationError> {
        let mut peer = self.0.lock().unwrap();
        peer.shutdown_calls += 1;
        let events = if peer.closed {
            vec![]
        } else {
            peer.closed = true;
            vec![ChannelEvent::ProcessExited(ProcessExit {
                success: true,
                code: Some(0),
            })]
        };
        Ok(ChannelShutdown {
            events,
            leader_exit: Some(ProcessExit {
                success: true,
                code: Some(0),
            }),
            termination_error: None,
            wait_error: None,
            complete: true,
            timed_out: false,
            batch_limit_reached: false,
        })
    }
}

fn configure_team(
    owner: &mut ProjectController,
    main: AgentRuntime,
    worker: AgentRuntime,
    mode: ControlMode,
) {
    for (id, runtime) in [("main", main), ("worker", worker)] {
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
            vec!["worker".into()],
            mode,
        )
        .unwrap();
    owner
        .authorize("authorize", owner.state().unwrap().version, true, true, 30)
        .unwrap();
}

fn start_running(
    main: AgentRuntime,
    worker: AgentRuntime,
) -> (Fixture, Harness, ProjectController) {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configure_team(&mut owner, main, worker, ControlMode::Automatic);
    owner
        .send(
            "first-user",
            owner.state().unwrap().version,
            "start collaborative work",
        )
        .unwrap();
    tick(&mut owner, 3);
    (fixture, harness, owner)
}

fn start_running_fine(
    main: AgentRuntime,
    worker: AgentRuntime,
) -> (Fixture, Harness, ProjectController) {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configure_team(&mut owner, main, worker, ControlMode::Fine);
    owner
        .send(
            "first-user",
            owner.state().unwrap().version,
            "start collaborative fine work",
        )
        .unwrap();
    tick(&mut owner, 3);
    (fixture, harness, owner)
}

fn tick(owner: &mut ProjectController, count: usize) {
    for _ in 0..count {
        owner.tick().unwrap();
    }
}

fn tool_ok(
    owner: &mut ProjectController,
    harness: &Harness,
    instance: &str,
    id: i64,
    name: &str,
    args: Value,
) -> Value {
    let response = owner
        .bridge(
            &harness.token(instance),
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {
                    "name": name,
                    "arguments": args
                }
            }),
        )
        .unwrap()
        .unwrap();
    assert_eq!(response["result"]["isError"], false, "{response}");
    serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn tool_err(
    owner: &mut ProjectController,
    harness: &Harness,
    instance: &str,
    id: i64,
    name: &str,
    args: Value,
) -> String {
    let response = owner
        .bridge(
            &harness.token(instance),
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {
                    "name": name,
                    "arguments": args
                }
            }),
        )
        .unwrap()
        .unwrap();
    assert_eq!(response["result"]["isError"], true, "{response}");
    response["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn basic_requirements() -> Value {
    json!({
        "goal": "test work",
        "work_scope": "shared directory",
        "deliverables": ["result.txt"],
        "acceptance_criteria": ["result.txt verified"]
    })
}

fn submit_worker_result(owner: &mut ProjectController, harness: &Harness, id: i64) -> Value {
    let submitted = tool_ok(
        owner,
        harness,
        "worker",
        id,
        "lab_submit",
        json!({
            "adopted_revision": 1,
            "summary": "finished",
            "artifacts": ["result.txt"],
            "checks": ["synthetic check"],
            "remaining_work": []
        }),
    );
    assert_eq!(submitted["applied"], true, "{submitted}");
    submitted
}

#[test]
fn no_bridge_executor_skips_auto_mcp_and_refuses_manual_mcp() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let short_skill_body = "Run the baseline spectral analysis checks on the dataset.";

    let mut factory = TestFactory::new(harness.clone());
    factory.no_bridge_instances.insert("worker".into());
    factory.library_entries = vec![
        LibraryEntry {
            id: "skill-spectral".into(),
            kind: "skill".into(),
            name: "Spectral Analysis Skill".into(),
            description: "Guide for spectral analysis checks".into(),
            category: Some("analysis".into()),
            source: "saved".into(),
            version: Some("1.0.0".into()),
            metadata: LibraryMetadata {
                triggers: vec!["spectral analysis".into()],
                ..LibraryMetadata::default()
            },
        },
        LibraryEntry {
            id: "mcp-spectral".into(),
            kind: "mcp".into(),
            name: "Spectral Analysis MCP".into(),
            description: "MCP server for spectral analysis queries".into(),
            category: Some("analysis".into()),
            source: "saved".into(),
            version: Some("1.0.0".into()),
            metadata: LibraryMetadata {
                triggers: vec!["spectral analysis".into()],
                ..LibraryMetadata::default()
            },
        },
    ];
    factory.skill_texts.insert(
        "skill-spectral".into(),
        SkillText {
            name: "Spectral Analysis Skill".into(),
            version: Some("1.0.0".into()),
            file: "SKILL.md".into(),
            text: short_skill_body.into(),
            files: vec!["SKILL.md".into()],
            directory: None,
            attribution: None,
        },
    );

    let mut owner = fixture.owner_factory(Box::new(factory));
    configure_team(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Catalog("no-bridge-acp".into()),
        ControlMode::Automatic,
    );
    owner
        .send(
            "init-user",
            owner.state().unwrap().version,
            "dispatch spectral analysis task",
        )
        .unwrap();
    tick(&mut owner, 3);

    let spectral_reqs = json!({
        "goal": "Perform spectral analysis on sample data",
        "work_scope": "workspace data files",
        "deliverables": ["spectral_report.md"],
        "acceptance_criteria": ["spectral_report.md summarizes findings"]
    });

    // Automatic dispatch skips the MCP while still injecting the short Skill.
    let auto_dispatched = tool_ok(
        &mut owner,
        &harness,
        "main",
        10,
        "lab_dispatch",
        json!({
            "instance_id": "worker",
            "requirements": spectral_reqs
        }),
    );
    let task_id = auto_dispatched["task_id"].as_str().unwrap();
    let run_id = auto_dispatched["run_id"].as_str().unwrap();

    let routing = owner
        .run_resource_routing(task_id, run_id)
        .unwrap()
        .expect("automatic routing snapshot should exist");
    assert_eq!(routing.mode, "automatic");
    assert_eq!(
        routing.executor_capabilities,
        Some(ResourceExecutorCapabilities {
            lab_mcp: false,
            lab_skill: false,
        })
    );

    let skill_view = routing
        .resources
        .iter()
        .find(|item| item.id == "skill-spectral")
        .expect("short skill should be routed");
    assert_eq!(skill_view.status, "injected");
    assert_eq!(skill_view.selection_feasible, Some(true));
    assert_eq!(skill_view.on_demand_available, Some(false));
    assert_eq!(
        skill_view.content_bytes,
        Some(short_skill_body.len() as u64)
    );

    let mcp_view = routing
        .resources
        .iter()
        .find(|item| item.id == "mcp-spectral")
        .expect("matching MCP should be recorded as skipped");
    assert_eq!(mcp_view.status, "skipped");
    assert_eq!(mcp_view.selection_feasible, Some(false));
    assert_eq!(mcp_view.on_demand_available, Some(false));

    // Manual dispatch selecting the MCP via coordinator bridge fails with
    // `resource_bridge_unavailable` and descriptive error detail.
    let manual_err = tool_err(
        &mut owner,
        &harness,
        "main",
        11,
        "lab_dispatch",
        json!({
            "instance_id": "worker",
            "resources": ["mcp-spectral"],
            "requirements": {
                "goal": "Run manual MCP spectral analysis",
                "work_scope": "workspace data files",
                "deliverables": ["mcp_report.md"],
                "acceptance_criteria": ["mcp_report.md produced"]
            }
        }),
    );
    assert!(
        manual_err.contains(CollaborationError::ResourceBridgeUnavailable.code()),
        "{manual_err}"
    );
    assert!(manual_err.contains("mcp-spectral"), "{manual_err}");
    assert!(manual_err.contains("worker"), "{manual_err}");

    // Direct Rust manual dispatch selecting the MCP returns `ResourceBridgeUnavailable`.
    let manual_task_id = TaskId::new("manual-mcp-task").unwrap();
    let parsed_reqs: Requirements = serde_json::from_value(spectral_reqs).unwrap();
    owner
        .application
        .execute(
            "user-token",
            CommandRequest {
                id: "create-manual-mcp-task".into(),
                task_id: manual_task_id.clone(),
                expected_version: Some(0),
                command: Command::Create {
                    coordinator: None,
                    requirements: parsed_reqs,
                },
            },
        )
        .unwrap();
    let view = owner.application.task(&manual_task_id).unwrap();
    let err = owner
        .dispatch_task_configured_with_resources(
            "manual-mcp-dispatch",
            TaskDispatchRequest {
                task_id: manual_task_id.as_str().into(),
                expected_version: view.version,
                revision: 1,
                instance_id: "worker".into(),
                reason: "Explicitly require MCP without bridge".into(),
            },
            None,
            DispatchResources {
                resource_selection: Some("manual".into()),
                resources: vec!["mcp-spectral".into()],
                resource_reasons: BTreeMap::new(),
            },
        )
        .unwrap_err();
    assert_eq!(err, CollaborationError::ResourceBridgeUnavailable);

    owner.shutdown().unwrap();
}

#[test]
fn lab_review_accepts_integer_and_string_expected_version_and_lab_dispatch_rejects_empty_deliverables()
 {
    let (_fixture, harness, mut owner) = start_running(AgentRuntime::Claude, AgentRuntime::Codex);

    // `lab_dispatch` with empty `deliverables: []` returns a field-level refusal
    // mentioning `deliverables`, not a generic `invalid_transition`.
    let nested_err = tool_err(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_dispatch",
        json!({
            "instance_id": "worker",
            "requirements": {
                "goal": "clean temporary artifacts",
                "work_scope": "workspace root",
                "deliverables": [],
                "acceptance_criteria": ["target file removed"]
            }
        }),
    );
    assert!(nested_err.contains("invalid_request"), "{nested_err}");
    assert!(nested_err.contains("deliverables"), "{nested_err}");
    assert!(!nested_err.contains("invalid_transition"), "{nested_err}");

    let flat_err = tool_err(
        &mut owner,
        &harness,
        "main",
        2,
        "lab_dispatch",
        json!({
            "instance_id": "worker",
            "goal": "clean temporary artifacts",
            "work_scope": "workspace root",
            "deliverables": [],
            "acceptance_criteria": ["target file removed"]
        }),
    );
    assert!(flat_err.contains("invalid_request"), "{flat_err}");
    assert!(flat_err.contains("deliverables"), "{flat_err}");
    assert!(!flat_err.contains("invalid_transition"), "{flat_err}");

    // Task 1: review with JSON integer `expected_version`.
    let dispatch_one = tool_ok(
        &mut owner,
        &harness,
        "main",
        3,
        "lab_dispatch",
        json!({
            "instance_id": "worker",
            "requirements": basic_requirements()
        }),
    );
    let task_one = dispatch_one["task_id"].as_str().unwrap().to_owned();
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);

    let submitted_one = submit_worker_result(&mut owner, &harness, 1);
    let sub_one_id = submitted_one["submission_id"].as_str().unwrap().to_owned();
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);

    let version_one = owner
        .application
        .task(&TaskId::new(&task_one).unwrap())
        .unwrap()
        .version;
    let review_int = tool_ok(
        &mut owner,
        &harness,
        "main",
        4,
        "lab_review",
        json!({
            "task_id": task_one,
            "expected_version": version_one,
            "revision": 1,
            "submission_id": sub_one_id,
            "outcome": "accepted",
            "rationale": "Verified with integer expected_version.",
            "assessments": [{
                "criterion_index": 0,
                "verdict": "Satisfied",
                "evidence": [["ExecutorReport", "worker submitted result.txt"]]
            }]
        }),
    );
    assert_eq!(review_int["reviewed"], true, "{review_int}");
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(&task_one).unwrap())
            .unwrap()
            .task
            .status(),
        TaskStatus::Completed
    );

    // Finish coordinator's review turn and close Task 1's worker channel before Task 2.
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);

    // Task 2: review with decimal string `expected_version`.
    owner
        .send(
            "second-user",
            owner.state().unwrap().version,
            "dispatch second task",
        )
        .unwrap();
    tick(&mut owner, 3);

    let dispatch_two = tool_ok(
        &mut owner,
        &harness,
        "main",
        5,
        "lab_dispatch",
        json!({
            "instance_id": "worker",
            "requirements": basic_requirements()
        }),
    );
    let task_two = dispatch_two["task_id"].as_str().unwrap().to_owned();
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);

    let submitted_two = submit_worker_result(&mut owner, &harness, 2);
    let sub_two_id = submitted_two["submission_id"].as_str().unwrap().to_owned();
    tick(&mut owner, 3);

    let version_two = owner
        .application
        .task(&TaskId::new(&task_two).unwrap())
        .unwrap()
        .version;
    let review_str = tool_ok(
        &mut owner,
        &harness,
        "main",
        6,
        "lab_review",
        json!({
            "task_id": task_two,
            "expected_version": version_two.to_string(),
            "revision": 1,
            "submission_id": sub_two_id,
            "outcome": "accepted",
            "rationale": "Verified with decimal string expected_version.",
            "assessments": [{
                "criterion_index": 0,
                "verdict": "Satisfied",
                "evidence": [["ExecutorReport", "worker submitted result.txt"]]
            }]
        }),
    );
    assert_eq!(review_str["reviewed"], true, "{review_str}");
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(&task_two).unwrap())
            .unwrap()
            .task
            .status(),
        TaskStatus::Completed
    );

    owner.shutdown().unwrap();
}

#[test]
fn worker_supplement_defers_coordinator_wake_until_worker_submits() {
    let (_fixture, harness, mut owner) = start_running(AgentRuntime::Claude, AgentRuntime::Codex);
    let dispatched = tool_ok(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_dispatch",
        json!({
            "instance_id": "worker",
            "requirements": basic_requirements()
        }),
    );
    let task_id = dispatched["task_id"].as_str().unwrap().to_owned();
    let run_id = dispatched["run_id"].as_str().unwrap().to_owned();
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);

    assert_eq!(harness.peer("main").lock().unwrap().turns.len(), 1);
    assert_eq!(harness.peer("worker").lock().unwrap().turns.len(), 1);

    // User sends a direct supplement message while the worker is running.
    let supplement_text = "SUPPLEMENT-DETAIL-FOR-RUNNING-WORKER";
    owner
        .send_worker("supp-1", &task_id, &run_id, supplement_text)
        .unwrap();
    tick(&mut owner, 3);

    // Coordinator must NOT wake spuriously for the supplement mirror alone.
    assert_eq!(harness.peer("main").lock().unwrap().turns.len(), 1);
    let mirror = owner
        .conversation
        .messages(None, Some(&task_id), 256)
        .unwrap()
        .items
        .into_iter()
        .find(|msg| {
            (msg.id.starts_with("worker-mirror-") || msg.id.ends_with("-coordinator"))
                && msg.text.contains(supplement_text)
        })
        .expect("coordinator mirror message should be persisted");
    assert_eq!(mirror.delivery, MessageDelivery::Queued);

    // Worker submits formally: coordinator wakes ONCE and receives both
    // the submission return card and the deferred user supplement note.
    submit_worker_result(&mut owner, &harness, 1);
    tick(&mut owner, 3);

    let main_turns = harness.peer("main").lock().unwrap().turns.clone();
    assert_eq!(main_turns.len(), 2);
    let wake_prompt = &main_turns[1].1;
    assert!(wake_prompt.contains("Lab return card:"), "{wake_prompt}");
    assert!(wake_prompt.contains("kind=submitted"), "{wake_prompt}");
    assert!(wake_prompt.contains("Progress records"), "{wake_prompt}");
    assert!(wake_prompt.contains(supplement_text), "{wake_prompt}");
    assert!(
        wake_prompt.contains("用户在执行期间向执行者补充了信息"),
        "{wake_prompt}"
    );

    owner.shutdown().unwrap();
}

#[test]
fn submitted_worker_stays_resident_until_review_closes_run() {
    let (_fixture, harness, mut owner) = start_running(AgentRuntime::Claude, AgentRuntime::Codex);
    let dispatched = tool_ok(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_dispatch",
        json!({
            "instance_id": "worker",
            "requirements": basic_requirements()
        }),
    );
    let task_id = dispatched["task_id"].as_str().unwrap().to_owned();
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);

    let worker_peer = harness.peer("worker");
    let worker_token = harness.token("worker");

    // Worker submits and finishes its native turn -> task is AwaitingReview.
    let submitted = submit_worker_result(&mut owner, &harness, 1);
    let submission_id = submitted["submission_id"].as_str().unwrap().to_owned();
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);

    let view = owner
        .application
        .task(&TaskId::new(&task_id).unwrap())
        .unwrap();
    assert_eq!(view.task.status(), TaskStatus::AwaitingReview);
    assert!(!view.task.runs()[0].review_closed);
    assert!(
        !worker_peer.lock().unwrap().closed,
        "submitted worker must stay resident while AwaitingReview"
    );
    assert_eq!(worker_peer.lock().unwrap().shutdown_calls, 0);
    assert!(owner.owns_bridge_token(&worker_token));

    // Coordinator accepts the submission -> review closes the Run and tick closes the worker.
    let reviewed = tool_ok(
        &mut owner,
        &harness,
        "main",
        2,
        "lab_review",
        json!({
            "task_id": task_id,
            "expected_version": view.version,
            "revision": 1,
            "submission_id": submission_id,
            "outcome": "accepted",
            "rationale": "Submission meets acceptance criteria.",
            "assessments": [{
                "criterion_index": 0,
                "verdict": "Satisfied",
                "evidence": [["ExecutorReport", "verified result.txt"]]
            }]
        }),
    );
    assert_eq!(reviewed["reviewed"], true, "{reviewed}");
    tick(&mut owner, 3);

    let closed_view = owner
        .application
        .task(&TaskId::new(&task_id).unwrap())
        .unwrap();
    assert_eq!(closed_view.task.status(), TaskStatus::Completed);
    assert!(closed_view.task.current_acceptance().is_some());
    assert!(!closed_view.task.runs()[0].review_closed);
    assert!(
        worker_peer.lock().unwrap().closed,
        "worker channel must be closed after accepted review completes the Task"
    );
    assert!(worker_peer.lock().unwrap().shutdown_calls >= 1);
    assert!(!owner.owns_bridge_token(&worker_token));

    owner.shutdown().unwrap();
}

#[test]
fn late_usage_report_on_terminal_turn_updates_usage_without_changing_turn_state() {
    let (fixture, harness, mut owner) = start_running(AgentRuntime::Claude, AgentRuntime::Codex);
    let main_peer = harness.peer("main");
    let turn_id = main_peer.lock().unwrap().turns[0].0.clone();

    // Complete the turn with an initial usage report.
    main_peer
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::TurnEnded {
            turn_key: turn_id.clone(),
            outcome: ChannelTurnOutcome::Completed,
            usage: Some(json!({
                "scope": "turn_total",
                "input_includes_cache": false,
                "tokens": {
                    "input_tokens": 400,
                    "output_tokens": 120
                },
                "cost_usd": 0.01
            })),
        });
    tick(&mut owner, 2);

    assert_eq!(
        owner.conversation.turn(&turn_id).unwrap().state,
        TurnState::Completed
    );
    let initial_usage = owner.conversation.turn_usage(&turn_id).unwrap().unwrap();
    assert_eq!(initial_usage.input_tokens, Some(400));
    assert_eq!(initial_usage.output_tokens, Some(120));
    assert_eq!(initial_usage.cost_usd, Some(0.01));

    // Emit a late `UsageUpdated` event for the completed turn's attempt/session.
    main_peer
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::UsageUpdated {
            turn_key: turn_id.clone(),
            usage: json!({
                "scope": "turn_total",
                "input_includes_cache": false,
                "input_tokens": 1250,
                "output_tokens": 380,
                "cost_usd": 0.032
            }),
        });
    tick(&mut owner, 1);

    assert_eq!(
        owner.conversation.turn(&turn_id).unwrap().state,
        TurnState::Completed
    );
    let updated_usage = owner.conversation.turn_usage(&turn_id).unwrap().unwrap();
    assert_eq!(updated_usage.input_tokens, Some(1250));
    assert_eq!(updated_usage.output_tokens, Some(380));
    assert_eq!(updated_usage.cost_usd, Some(0.032));

    // Verify both terminal turn state and updated usage survive reopen.
    owner.shutdown().unwrap();
    drop(owner);
    let reopened = fixture.owner(harness);
    assert_eq!(
        reopened.conversation.turn(&turn_id).unwrap().state,
        TurnState::Completed
    );
    let persisted_usage = reopened.conversation.turn_usage(&turn_id).unwrap().unwrap();
    assert_eq!(persisted_usage.input_tokens, Some(1250));
    assert_eq!(persisted_usage.output_tokens, Some(380));
    assert_eq!(persisted_usage.cost_usd, Some(0.032));
}

#[test]
fn fine_mode_allows_codex_command_execution_and_claude_write_with_windows_syntax() {
    let (_fixture, harness, mut owner) =
        start_running_fine(AgentRuntime::Codex, AgentRuntime::Claude);
    let main_peer = harness.peer("main");
    let turn_id = main_peer.lock().unwrap().turns[0].0.clone();

    let codex_command = "\"C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe\" -Command 'Write-Output (Get-Location).Path; Write-Output \"dirExists=$(Test-Path -LiteralPath 'prismlab-test' -PathType Container)\"; $items = @(Get-ChildItem); $items | ? { $_.Name -like \"*.md\" }'\r\n";
    let write_content = "# Claude Check\r\n\r\nstatus = ok\r\nowner = @tester\r\nready? yes\r\n";

    main_peer.lock().unwrap().events.extend([
        ChannelEvent::PermissionRequested {
            turn_key: turn_id.clone(),
            request_id: "codex-cmd".into(),
            tool_item_id: Some("item-1".into()),
            kind: "CommandExecution".into(),
            payload: json!({
                "threadId": "thread-1",
                "turnId": "turn-1",
                "itemId": "item-1",
                "approvalId": "appr-1",
                "environmentId": "env-local-1",
                "command": codex_command,
                "cwd": "D:\\api-test\\test",
                "reason": "Inspect workspace directory",
                "availableDecisions": [
                    "accept",
                    "acceptForSession",
                    {"acceptWithExecpolicyAmendment": {"execpolicy_amendment": ["powershell.exe"]}},
                    "decline",
                    "cancel"
                ],
                "commandActions": [
                    {"type": "unknown", "command": codex_command}
                ],
                "additionalPermissions": {
                    "network": {"enabled": false},
                    "fileSystem": {
                        "entries": [
                            {"access": "read", "path": {"type": "glob_pattern", "pattern": "prismlab-test/*.m?"}}
                        ]
                    }
                },
                "proposedExecpolicyAmendment": ["powershell.exe", "-Command", "Write-Output \"a=1\""],
                "proposedNetworkPolicyAmendments": null,
                "networkApprovalContext": null
            }),
        },
        ChannelEvent::PermissionRequested {
            turn_key: turn_id.clone(),
            request_id: "claude-write".into(),
            tool_item_id: None,
            kind: "Write".into(),
            payload: json!({
                "file_path": "D:\\api-test\\test\\prismlab-test\\claude-check.md",
                "content": write_content
            }),
        },
    ]);
    tick(&mut owner, 1);

    let codex_id = format!("{turn_id}:codex-cmd");
    let write_id = format!("{turn_id}:claude-write");
    let state = owner.state().unwrap();

    let codex_approval = &state.approvals[&codex_id];
    assert_eq!(
        codex_approval.payload["allow_available"], true,
        "{}",
        codex_approval.summary
    );
    assert_eq!(codex_approval.decision, None);
    assert!(codex_approval.summary.contains("CommandExecution"));
    assert!(codex_approval.summary.contains(codex_command));
    assert!(
        codex_approval
            .summary
            .contains("工作目录：D:\\api-test\\test")
    );
    assert!(
        codex_approval
            .summary
            .contains("原因：Inspect workspace directory")
    );
    assert!(codex_approval.summary.contains("原生环境：env-local-1"));

    let write_approval = &state.approvals[&write_id];
    assert_eq!(
        write_approval.payload["allow_available"], true,
        "{}",
        write_approval.summary
    );
    assert_eq!(write_approval.decision, None);
    assert_eq!(
        write_approval.summary,
        format!(
            "Write\n文件：D:\\api-test\\test\\prismlab-test\\claude-check.md\n内容：\n{write_content}"
        )
    );

    owner.approve("allow-codex-cmd", &codex_id, true).unwrap();
    owner
        .approve("allow-claude-write", &write_id, true)
        .unwrap();
    assert_eq!(
        main_peer.lock().unwrap().permissions,
        vec![
            ("codex-cmd".into(), ChannelPermissionDecision::AllowOnce),
            ("claude-write".into(), ChannelPermissionDecision::AllowOnce),
        ]
    );
    owner.shutdown().unwrap();
}

#[test]
fn fine_mode_redacts_high_risk_requests_allows_user_decision_and_blocks_missing_accept() {
    let (_fixture, harness, mut owner) =
        start_running_fine(AgentRuntime::Codex, AgentRuntime::Claude);
    let main_peer = harness.peer("main");
    let turn_id = main_peer.lock().unwrap().turns[0].0.clone();

    let cases = [
        (
            "cmd-bearer",
            "CommandExecution",
            json!({
                "command": "curl -H 'Authorization: Bearer never-show-bearer' https://example.invalid",
                "cwd": "D:\\api-test\\test"
            }),
            "凭据",
            false,
        ),
        (
            "cmd-api-key",
            "CommandExecution",
            json!({
                "command": "curl -d api_key=sk-never-show-1234567890 https://example.invalid",
                "cwd": "D:\\api-test\\test"
            }),
            "凭据",
            false,
        ),
        (
            "cmd-userinfo",
            "CommandExecution",
            json!({
                "command": "git clone https://user:never-show-pass@example.invalid/repo.git",
                "cwd": "D:\\api-test\\test"
            }),
            "凭据",
            false,
        ),
        (
            "write-secret",
            "Write",
            json!({
                "file_path": "D:\\api-test\\test\\config.env",
                "content": "api_key=sk-never-show-write-123456"
            }),
            "凭据",
            false,
        ),
        (
            "webfetch-userinfo",
            "WebFetch",
            json!({
                "url": "https://user:never-show-web@example.invalid/doc",
                "prompt": "Summarize"
            }),
            "凭据",
            false,
        ),
        (
            "webfetch-query-secret",
            "WebFetch",
            json!({
                "url": "https://example.invalid/doc?api_key=never-show-query",
                "prompt": "Summarize"
            }),
            "凭据",
            false,
        ),
        (
            "write-oversized",
            "Write",
            json!({
                "file_path": "D:\\api-test\\test\\huge.txt",
                "content": "a".repeat(16 * 1024 + 10)
            }),
            "16 KiB",
            false,
        ),
        (
            "cmd-oversized",
            "CommandExecution",
            json!({
                "command": format!("echo {}", "a".repeat(16 * 1024 + 10)),
                "cwd": "D:\\api-test\\test"
            }),
            "16 KiB",
            false,
        ),
        (
            "cmd-control",
            "CommandExecution",
            json!({
                "command": "echo hi\u{0}there",
                "cwd": "D:\\api-test\\test"
            }),
            "控制字符",
            false,
        ),
        (
            "write-control",
            "Write",
            json!({
                "file_path": "D:\\api-test\\test\\ctrl.txt",
                "content": "line1\u{0}line2"
            }),
            "控制字符",
            false,
        ),
        (
            "write-unknown-field",
            "Write",
            json!({
                "file_path": "D:\\api-test\\test\\extra.txt",
                "content": "hello",
                "unexpected_flag": true
            }),
            "unexpected_flag",
            true,
        ),
        (
            "unsupported-tool",
            "CustomNativeTool",
            json!({"foo": "bar"}),
            "未配置专用摘要格式",
            true,
        ),
    ];

    let mut expected_decisions = Vec::new();
    for (req_id, kind, payload, expected_reason, user_allows) in cases {
        main_peer
            .lock()
            .unwrap()
            .events
            .push_back(ChannelEvent::PermissionRequested {
                turn_key: turn_id.clone(),
                request_id: req_id.into(),
                tool_item_id: None,
                kind: kind.into(),
                payload,
            });
        tick(&mut owner, 1);
        let id = format!("{turn_id}:{req_id}");
        let approval = owner.state().unwrap().approvals[&id].clone();
        assert_eq!(
            approval.payload["allow_available"], true,
            "{req_id}: {}",
            approval.summary
        );
        assert_eq!(
            approval.payload["high_risk"], true,
            "{req_id}: {}",
            approval.summary
        );
        let warnings = approval.payload["risk_warnings"]
            .as_array()
            .expect("risk_warnings should be an array");
        assert!(
            !warnings.is_empty(),
            "{req_id}: expected non-empty risk_warnings"
        );
        assert!(
            warnings.iter().any(|w| {
                w.as_str()
                    .is_some_and(|text| text.contains(expected_reason) && text.contains("可能危害"))
            }),
            "{req_id}: expected {expected_reason} and 可能危害 in {warnings:?}"
        );
        assert!(
            approval.summary.contains("高危 / 需核对")
                && approval.summary.contains("参数预览（已脱敏）"),
            "{req_id}: {}",
            approval.summary
        );
        assert!(
            approval.summary.contains(expected_reason),
            "{req_id}: expected {expected_reason} in {}",
            approval.summary
        );
        assert!(
            approval.summary.len() <= 16 * 1024,
            "{req_id}: summary exceeded 16 KiB ({})",
            approval.summary.len()
        );
        owner
            .approve(&format!("decide-{req_id}"), &id, user_allows)
            .unwrap();
        expected_decisions.push((
            req_id.to_owned(),
            if user_allows {
                ChannelPermissionDecision::AllowOnce
            } else {
                ChannelPermissionDecision::Deny
            },
        ));
    }

    // Valid structured commands with destructive ops or expanded network scope
    // are flagged high_risk with clear warnings while remaining approvable.
    for (req_id, payload, expected_warning) in [
        (
            "cmd-destructive",
            json!({
                "command": "rm -rf /tmp/demo",
                "cwd": "D:\\api-test\\test"
            }),
            "递归或强制删除",
        ),
        (
            "cmd-network-grant",
            json!({
                "command": "curl https://example.invalid",
                "cwd": "D:\\api-test\\test",
                "additionalPermissions": {
                    "network": {"enabled": true}
                }
            }),
            "网络或跨目录权限",
        ),
    ] {
        main_peer
            .lock()
            .unwrap()
            .events
            .push_back(ChannelEvent::PermissionRequested {
                turn_key: turn_id.clone(),
                request_id: req_id.into(),
                tool_item_id: None,
                kind: "CommandExecution".into(),
                payload,
            });
        tick(&mut owner, 1);
        let id = format!("{turn_id}:{req_id}");
        let approval = owner.state().unwrap().approvals[&id].clone();
        assert_eq!(approval.payload["allow_available"], true, "{req_id}");
        assert_eq!(approval.payload["high_risk"], true, "{req_id}");
        assert!(
            approval.payload["risk_warnings"]
                .as_array()
                .is_some_and(|warnings| warnings
                    .iter()
                    .any(|w| w.as_str().is_some_and(|t| t.contains(expected_warning)))),
            "{req_id}: {:?}",
            approval.payload["risk_warnings"]
        );
        owner
            .approve(&format!("allow-{req_id}"), &id, true)
            .unwrap();
        expected_decisions.push((req_id.to_owned(), ChannelPermissionDecision::AllowOnce));
    }

    // Protocol impossibility (`availableDecisions` missing `"accept"`) remains
    // deny-only (`allow_available == false`).
    main_peer
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::PermissionRequested {
            turn_key: turn_id.clone(),
            request_id: "missing-accept".into(),
            tool_item_id: None,
            kind: "CommandExecution".into(),
            payload: json!({
                "command": "echo blocked-by-protocol",
                "cwd": "D:\\api-test\\test",
                "availableDecisions": ["decline", "cancel"]
            }),
        });
    tick(&mut owner, 1);
    let missing_id = format!("{turn_id}:missing-accept");
    let missing = owner.state().unwrap().approvals[&missing_id].clone();
    assert_eq!(missing.payload["allow_available"], false);
    assert!(missing.summary.contains("availableDecisions 缺少 accept"));
    assert_eq!(
        owner.approve("allow-missing-accept", &missing_id, true),
        Err(CollaborationError::Forbidden)
    );
    owner
        .approve("deny-missing-accept", &missing_id, false)
        .unwrap();
    expected_decisions.push(("missing-accept".into(), ChannelPermissionDecision::Deny));

    assert_eq!(main_peer.lock().unwrap().permissions, expected_decisions);
    assert!(
        !serde_json::to_string(&owner.state().unwrap())
            .unwrap()
            .contains("never-show")
    );
    owner.shutdown().unwrap();
}

#[test]
fn confirm_wakeup_mode_holds_executor_returns_until_approved_or_dismissed_and_silent_stop_stays_quiet()
 {
    let (_fixture, harness, mut owner) = start_running(AgentRuntime::Claude, AgentRuntime::Codex);
    let main_turns_before = harness.peer("main").lock().unwrap().turns.len();
    assert_eq!(main_turns_before, 1);

    // Enable Confirm wakeup mode before dispatching.
    owner
        .set_coordinator_wakeup_mode("wakeup-confirm", CoordinatorWakeupMode::Confirm)
        .unwrap();
    assert_eq!(
        owner.state().unwrap().coordinator_wakeup_mode,
        CoordinatorWakeupMode::Confirm
    );

    let dispatch_one = tool_ok(
        &mut owner,
        &harness,
        "main",
        101,
        "lab_dispatch",
        json!({
            "instance_id": "worker",
            "requirements": {
                "goal": "Produce artifact one",
                "work_scope": "Write one.md",
                "deliverables": ["one.md"],
                "acceptance_criteria": ["artifact written"]
            }
        }),
    );
    let _task_one = dispatch_one["task_id"].as_str().unwrap().to_owned();
    let _run_one = dispatch_one["run_id"].as_str().unwrap().to_owned();
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);

    // Worker submits result; coordinator must NOT auto-wake while Confirm mode is active.
    let worker_one_session = harness
        .peer("worker")
        .lock()
        .unwrap()
        .context
        .as_ref()
        .unwrap()
        .session_id
        .clone();
    tool_ok(
        &mut owner,
        &harness,
        "worker",
        102,
        "lab_submit",
        json!({
            "adopted_revision": 1,
            "summary": "First task finished cleanly",
            "artifacts": ["one.md"],
            "checks": ["synthetic check"],
            "remaining_work": []
        }),
    );
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 4);

    assert_eq!(
        harness.peer("main").lock().unwrap().turns.len(),
        main_turns_before,
        "Confirm mode must hold automatic executor return without starting a coordinator turn"
    );
    let pending = owner
        .pending_coordinator_wakeup()
        .unwrap()
        .expect("pending wakeup should be reported");
    assert_eq!(pending.count, 1);
    assert_eq!(pending.items[0].kind, "submitted");
    assert!(pending.items[0].summary.contains("First task finished"));

    // Dismissing defers the return without waking coordinator.
    owner
        .dismiss_coordinator_wakeup("dismiss-1", pending.max_sequence)
        .unwrap();
    tick(&mut owner, 3);
    assert!(owner.pending_coordinator_wakeup().unwrap().is_none());
    assert_eq!(
        harness.peer("main").lock().unwrap().turns.len(),
        main_turns_before,
        "Dismissing must not wake the coordinator"
    );

    // Direct user message ALWAYS sends immediately even in Confirm mode.
    owner
        .send("u-2", owner.state().unwrap().version, "next step")
        .unwrap();
    tick(&mut owner, 3);
    let turns_after_user = harness.peer("main").lock().unwrap().turns.len();
    assert_eq!(turns_after_user, main_turns_before + 1);

    // Dispatch task two, submit, verify held, then approve wakeup.
    let dispatch_two = tool_ok(
        &mut owner,
        &harness,
        "main",
        103,
        "lab_dispatch",
        json!({
            "instance_id": "worker",
            "requirements": {
                "goal": "Produce artifact two",
                "work_scope": "Write two.md",
                "deliverables": ["two.md"],
                "acceptance_criteria": ["artifact two"]
            }
        }),
    );
    let _task_two = dispatch_two["task_id"].as_str().unwrap().to_owned();
    let _run_two = dispatch_two["run_id"].as_str().unwrap().to_owned();
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);

    let worker_two_peer = harness
        .0
        .lock()
        .unwrap()
        .values()
        .find(|p| {
            let peer = p.lock().unwrap();
            peer.context.as_ref().is_some_and(|ctx| {
                ctx.instance.instance_id == "worker" && ctx.session_id != worker_one_session
            })
        })
        .cloned()
        .expect("worker peer for task two");
    let worker_two_token = worker_two_peer
        .lock()
        .unwrap()
        .context
        .as_ref()
        .unwrap()
        .bridge_token
        .clone();
    let sub_two = owner
        .bridge(
            &worker_two_token,
            json!({
                "jsonrpc": "2.0",
                "id": 104,
                "method": "tools/call",
                "params": {
                    "name": "lab_submit",
                    "arguments": {
                        "adopted_revision": 1,
                        "summary": "Second task ready for review",
                        "artifacts": ["two.md"],
                        "checks": ["synthetic check"],
                        "remaining_work": []
                    }
                }
            }),
        )
        .unwrap()
        .unwrap();
    assert_eq!(sub_two["result"]["isError"], false, "{sub_two}");
    {
        let mut peer = worker_two_peer.lock().unwrap();
        let turn = peer.turns.last().unwrap().0.clone();
        peer.events.push_back(ChannelEvent::TurnEnded {
            turn_key: turn,
            outcome: ChannelTurnOutcome::Completed,
            usage: None,
        });
    }
    tick(&mut owner, 4);

    assert_eq!(
        harness.peer("main").lock().unwrap().turns.len(),
        turns_after_user
    );
    let pending = owner.pending_coordinator_wakeup().unwrap().unwrap();
    owner
        .approve_coordinator_wakeup("approve-wakeup-2", pending.max_sequence)
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(
        harness.peer("main").lock().unwrap().turns.len(),
        turns_after_user + 1,
        "Explicit wakeup approval must wake the coordinator immediately"
    );
    assert!(owner.pending_coordinator_wakeup().unwrap().is_none());

    // Switch back to Auto mode; verify user silent stop of a worker does NOT wake coordinator.
    owner
        .set_coordinator_wakeup_mode("wakeup-auto", CoordinatorWakeupMode::Auto)
        .unwrap();
    let dispatch_three = tool_ok(
        &mut owner,
        &harness,
        "main",
        105,
        "lab_dispatch",
        json!({
            "instance_id": "worker",
            "requirements": {
                "goal": "Will be stopped silently by user",
                "work_scope": "Write three.md",
                "deliverables": ["three.md"],
                "acceptance_criteria": ["done"]
            }
        }),
    );
    let task_three = dispatch_three["task_id"].as_str().unwrap().to_owned();
    let run_three = dispatch_three["run_id"].as_str().unwrap().to_owned();
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    let turns_before_silent_stop = harness.peer("main").lock().unwrap().turns.len();

    owner
        .control_scoped_with_options(
            "user-silent-stop",
            owner.state().unwrap().version,
            "stop",
            ControlScope::Run {
                task_id: task_three,
                run_id: run_three,
            },
            Some(false),
        )
        .unwrap();
    tick(&mut owner, 5);
    assert_eq!(
        harness.peer("main").lock().unwrap().turns.len(),
        turns_before_silent_stop,
        "User-initiated silent worker stop must not wake the coordinator even in Auto mode"
    );
    owner.shutdown().unwrap();
}
