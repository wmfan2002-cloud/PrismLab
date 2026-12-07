use prismlab_application::DeliveryState;
use prismlab_collaboration::*;
use prismlab_domain::{NativeSessionId, ProjectId, TaskId, TaskStatus};
use prismlab_host::{
    ChannelEvent, ChannelPermissionDecision, ChannelShutdown, ChannelTurnOutcome, WorkspaceLease,
};
use prismlab_runtime::process::{ProcessExit, WriteOutcome};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

static NEXT: AtomicU64 = AtomicU64::new(1);
#[path = "support/activity_clock_flows.rs"]
mod activity_clock_flows;
#[path = "support/answer_recovery_flows.rs"]
mod answer_recovery_flows;
#[path = "support/budget_flows.rs"]
mod budget_flows;
#[path = "support/catalog_flows.rs"]
mod catalog_flows;
#[path = "support/closure_flows.rs"]
mod closure_flows;
#[path = "support/console_flows.rs"]
mod console_flows;
#[path = "support/conversation_flows.rs"]
mod conversation_flows;
#[path = "support/customization_flows.rs"]
mod customization_flows;
#[path = "support/diagnostics_flows.rs"]
mod diagnostics_flows;
#[path = "support/execution_policy_flows.rs"]
mod execution_policy_flows;
#[path = "support/exit_reconciliation_flows.rs"]
mod exit_reconciliation_flows;
#[path = "support/failure_flows.rs"]
mod failure_flows;
#[path = "support/fine_rule_flows.rs"]
mod fine_rule_flows;
#[path = "support/handoff_flows.rs"]
mod handoff_flows;
#[path = "support/lifecycle_flows.rs"]
mod lifecycle_flows;
#[path = "support/material_evidence_flows.rs"]
mod material_evidence_flows;
#[path = "support/material_flows.rs"]
mod material_flows;
#[path = "support/material_integrity_flows.rs"]
mod material_integrity_flows;
#[path = "support/material_revision_flows.rs"]
mod material_revision_flows;
#[path = "support/native_question_flows.rs"]
mod native_question_flows;
#[path = "support/observation_flows.rs"]
mod observation_flows;
#[path = "support/pending_flows.rs"]
mod pending_flows;
#[path = "support/pinned_flows.rs"]
mod pinned_flows;
#[path = "support/summary_flows.rs"]
mod summary_flows;
#[path = "support/task_mutation_flows.rs"]
mod task_mutation_flows;
#[path = "support/wake_flows.rs"]
mod wake_flows;
struct Fixture {
    root: PathBuf,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-collab-{}-{}",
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
        self.owner_factory(Box::new(FakeFactory(harness)))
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
    turn_send_failures: usize,
    closed: bool,
    shutdown_reports: VecDeque<ChannelShutdown>,
    permissions: Vec<(String, ChannelPermissionDecision)>,
    permission_failures: usize,
    questions: Vec<(String, prismlab_host::ChannelQuestionAnswer)>,
    question_failures: usize,
    interrupt_failures: usize,
    interrupt_cancel_failure: bool,
    confirm_identity_on_input: bool,
    /// Every `shutdown` call, including queued and never-complete reports.
    shutdown_calls: usize,
    /// A process tree that never finishes exiting: every report is incomplete.
    never_closes: bool,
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
struct FakeFactory(Harness);
struct SummaryFactory(Harness);
struct DelayedSummaryIdentityFactory(Harness);
impl ChannelFactory for DelayedSummaryIdentityFactory {
    fn availability(&self, instance: &AgentInstance) -> Availability {
        FakeFactory(self.0.clone()).availability(instance)
    }
    fn start(
        &mut self,
        context: &ChannelContext,
    ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        let channel = FakeFactory(self.0.clone()).start(context)?;
        if context.resume_native.is_none() {
            let peer = self.0.peer(&context.instance.instance_id);
            let mut peer = peer.lock().unwrap();
            peer.events
                .retain(|event| !matches!(event, ChannelEvent::Ready { .. }));
            peer.confirm_identity_on_input = true;
        }
        Ok(channel)
    }
    fn supports_summary_only(&self, _: &AgentInstance) -> bool {
        true
    }
}
impl ChannelFactory for SummaryFactory {
    fn availability(&self, instance: &AgentInstance) -> Availability {
        FakeFactory(self.0.clone()).availability(instance)
    }
    fn start(
        &mut self,
        context: &ChannelContext,
    ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        FakeFactory(self.0.clone()).start(context)
    }
    fn runtime_version(&self, instance: &AgentInstance) -> String {
        FakeFactory(self.0.clone()).runtime_version(instance)
    }
    fn supports_summary_only(&self, _: &AgentInstance) -> bool {
        true
    }
}
impl ChannelFactory for FakeFactory {
    fn availability(&self, _: &AgentInstance) -> Availability {
        Availability {
            availability: "available",
            detail: Some("synthetic only".into()),
        }
    }
    fn runtime_version(&self, _: &AgentInstance) -> String {
        "synthetic-1".into()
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
        self.0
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
        if peer.turn_send_failures > 0 {
            peer.turn_send_failures -= 1;
            return Err(CollaborationError::InvalidTransition);
        }
        let count = peer.turns.len() as u64;
        if peer.confirm_identity_on_input {
            peer.confirm_identity_on_input = false;
            let session = peer.context.as_ref().unwrap().session_id.clone();
            peer.events.push_back(ChannelEvent::Ready {
                native_session: NativeSessionId::new(format!("native-{session}")).unwrap(),
                resumed: false,
            });
        }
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
        if peer.interrupt_failures > 0 {
            peer.interrupt_failures -= 1;
            return Err(CollaborationError::Busy);
        }
        if peer.interrupt_cancel_failure {
            peer.interrupt_cancel_failure = false;
            peer.events.extend([
                ChannelEvent::WriteCompleted {
                    write_id: 1000,
                    turn_key: None,
                    outcome: WriteOutcome::Written { bytes: 1 },
                },
                ChannelEvent::QuestionStopFailed {
                    turn_key: id.into(),
                },
            ]);
            return Err(CollaborationError::Busy);
        }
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
        if peer.permission_failures > 0 {
            peer.permission_failures -= 1;
            return Err(CollaborationError::Busy);
        }
        peer.permissions.push((id.into(), decision));
        Ok(1000 + peer.permissions.len() as u64)
    }
    fn question(
        &mut self,
        id: &str,
        answer: prismlab_host::ChannelQuestionAnswer,
    ) -> Result<u64, CollaborationError> {
        let mut peer = self.0.lock().unwrap();
        if peer.question_failures > 0 {
            peer.question_failures -= 1;
            return Err(CollaborationError::Busy);
        }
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
        peer.shutdown_calls += 1;
        if let Some(report) = peer.shutdown_reports.pop_front() {
            return Ok(report);
        }
        if peer.never_closes {
            return Ok(incomplete_shutdown());
        }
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

fn configured(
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
/// A bounded host step that timed out before the process tree finished
/// exiting: not complete, no termination or wait error.
fn incomplete_shutdown() -> ChannelShutdown {
    ChannelShutdown {
        events: vec![],
        leader_exit: None,
        termination_error: None,
        wait_error: None,
        complete: false,
        timed_out: true,
        batch_limit_reached: false,
    }
}
/// The next `count` shutdown calls report incomplete; the one after completes.
fn slow_exit(peer: &Arc<Mutex<Peer>>, count: usize) {
    peer.lock()
        .unwrap()
        .shutdown_reports
        .extend((0..count).map(|_| incomplete_shutdown()));
}
fn shutdown_calls(peer: &Arc<Mutex<Peer>>) -> usize {
    peer.lock().unwrap().shutdown_calls
}
fn tick(owner: &mut ProjectController, count: usize) {
    for _ in 0..count {
        owner.tick().unwrap();
    }
}

/// A conversation store in a genuine older format (v1 tables, plus the
/// migration journal from v2), holding a Lab state with these executors.
fn legacy_conversation(
    path: &std::path::Path,
    version: u32,
    executors: &[&str],
) -> rusqlite::Connection {
    let db = rusqlite::Connection::open(path).unwrap();
    db.execute_batch("CREATE TABLE lab_state(singleton INTEGER PRIMARY KEY CHECK(singleton=1),project TEXT NOT NULL,state TEXT NOT NULL); CREATE TABLE lab_commands(id TEXT PRIMARY KEY,request TEXT NOT NULL); CREATE TABLE messages(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT UNIQUE NOT NULL,task TEXT,recipient TEXT,delivery TEXT NOT NULL,record TEXT NOT NULL); CREATE INDEX message_task ON messages(task,seq); CREATE INDEX message_delivery ON messages(recipient,delivery,seq); CREATE TABLE turns(id TEXT PRIMARY KEY,session TEXT NOT NULL,active INTEGER NOT NULL,record TEXT NOT NULL); CREATE INDEX active_turns ON turns(session,active); CREATE TABLE tool_calls(id TEXT PRIMARY KEY,request TEXT NOT NULL,result TEXT);").unwrap();
    if version >= 2 {
        db.execute_batch("CREATE TABLE conversation_migrations(version INTEGER PRIMARY KEY,backup_path TEXT); INSERT INTO conversation_migrations VALUES(2,NULL);").unwrap();
    }
    let mut state = LabState::new("project".into());
    state.executor_ids = executors.iter().map(|id| (*id).to_owned()).collect();
    db.execute(
        "INSERT INTO lab_state VALUES(1,'project',?1)",
        [serde_json::to_string(&state).unwrap()],
    )
    .unwrap();
    db.pragma_update(None, "user_version", version).unwrap();
    db
}
fn tool(
    owner: &mut ProjectController,
    harness: &Harness,
    instance: &str,
    id: i64,
    name: &str,
    args: Value,
) -> Value {
    let response=owner.bridge(&harness.token(instance),json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})).unwrap().unwrap();
    assert_eq!(response["result"]["isError"], false, "{response}");
    serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}
/// Executor material that needs the coordinator. Receipt and start records
/// alone no longer start a coordinator turn (F2); a peer message does.
fn worker_reports(owner: &mut ProjectController, harness: &Harness, id: i64) {
    tool(
        owner,
        harness,
        "worker",
        id,
        "lab_send_message",
        json!({"recipient":"main","text":"worker material for the coordinator"}),
    );
}
fn requirement() -> Value {
    json!({"goal":"test work","work_scope":"shared directory","deliverables":["result"],"acceptance_criteria":["verified"]})
}

#[test]
fn fine_feedback_uses_same_native_session_tool_free_and_user_input_switches_back() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner_factory(Box::new(SummaryFactory(harness.clone())));
    configured(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Codex,
        ControlMode::Fine,
    );
    owner
        .send(
            "initial-user",
            owner.state().unwrap().version,
            "Initial authorized user work",
        )
        .unwrap();
    tick(&mut owner, 3);
    let original = harness.peer("main");
    let initial = original.lock().unwrap().context.clone().unwrap();
    assert!(!initial.summary_only);
    let dispatch = tool(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    owner
        .approve(
            "approve-dispatch",
            dispatch["approval_id"].as_str().unwrap(),
            true,
        )
        .unwrap();
    tick(&mut owner, 3);
    worker_reports(&mut owner, &harness, 30);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    let live = harness.peer("main");
    let live_context = live.lock().unwrap().context.clone().unwrap();
    assert!(!original.lock().unwrap().closed);
    assert!(Arc::ptr_eq(&live, &original));
    assert!(!live_context.summary_only);
    assert_eq!(live_context.session_id, initial.session_id);
    assert_eq!(live_context.attempt_id, initial.attempt_id);
    assert_eq!(live.lock().unwrap().turns.len(), 2);
    let feedback_turn = live.lock().unwrap().turns[1].0.clone();
    let prompt = live.lock().unwrap().turns[1].1.clone();
    assert!(
        !owner
            .conversation
            .turn(&feedback_turn)
            .unwrap()
            .summary_only
    );
    assert!(prompt.starts_with(
        "Executor or Lab feedback has arrived in this PrismLab coordination session."
    ));
    assert!(!prompt.contains("Initial authorized user work"));
    let list = owner
        .bridge(
            &harness.token("main"),
            json!({"jsonrpc":"2.0","id":8,"method":"tools/list"}),
        )
        .unwrap()
        .unwrap();
    assert!(!list["result"]["tools"].as_array().unwrap().is_empty());
    live.lock().unwrap().events.extend([
        ChannelEvent::Reasoning {
            turn_key: feedback_turn.clone(),
            item_id: "live-reasoning".into(),
            text: "coordinator live reasoning\n".into(),
            delta: true,
            completed: false,
        },
        ChannelEvent::PlanUpdated {
            turn_key: feedback_turn.clone(),
            steps: vec![],
        },
    ]);
    live.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::PermissionRequested {
            turn_key: feedback_turn.clone(),
            request_id: "unexpected-tool".into(),
            tool_item_id: Some("live-tool".into()),
            kind: "Bash".into(),
            payload: json!({"command":"echo needs-fine-approval"}),
        });
    tick(&mut owner, 1);
    // Fine mode keeps native tool permissions gated on explicit user decision.
    assert!(live.lock().unwrap().permissions.is_empty());
    let approval = format!("{feedback_turn}:unexpected-tool");
    assert_eq!(owner.state().unwrap().approvals[&approval].decision, None);
    owner.approve("deny-fine-bash", &approval, false).unwrap();
    assert_eq!(
        live.lock().unwrap().permissions,
        vec![("unexpected-tool".into(), ChannelPermissionDecision::Deny)]
    );
    let task_id = TaskId::new(dispatch["task_id"].as_str().unwrap()).unwrap();
    let run_id = owner.application.task(&task_id).unwrap().task.runs()[0]
        .id
        .as_str()
        .to_owned();
    owner
        .send_worker(
            "material-copy",
            task_id.as_str(),
            &run_id,
            "AUTO-COPY-MATERIAL",
        )
        .unwrap();
    owner
        .send(
            "later-direct",
            owner.state().unwrap().version,
            "DIRECT-USER-INSTRUCTION",
        )
        .unwrap();
    tick(&mut owner, 1);
    assert_eq!(
        harness
            .peer("main")
            .lock()
            .unwrap()
            .context
            .as_ref()
            .unwrap()
            .attempt_id,
        live_context.attempt_id
    );
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    let direct = harness.peer("main");
    assert!(Arc::ptr_eq(&direct, &original));
    let direct_context = direct.lock().unwrap().context.clone().unwrap();
    assert!(!direct_context.summary_only);
    assert_eq!(direct_context.session_id, initial.session_id);
    assert_eq!(direct.lock().unwrap().turns.len(), 3);
    assert!(
        direct.lock().unwrap().turns[2]
            .1
            .contains("DIRECT-USER-INSTRUCTION")
    );
    assert!(
        direct.lock().unwrap().turns[2]
            .1
            .contains("AUTO-COPY-MATERIAL")
    );
    assert_eq!(
        owner
            .conversation
            .message("user-worker-material-copy-coordinator")
            .unwrap()
            .delivery,
        MessageDelivery::Accepted
    );
    assert_eq!(
        owner.application.task_page(None, 256).unwrap().items.len(),
        1
    );
    owner.shutdown().unwrap();
}

#[test]
fn unsupported_fine_summary_keeps_feedback_queued_but_does_not_block_direct_user_input() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone()); // default capability is false
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Fine,
    );
    owner
        .send(
            "initial-user",
            owner.state().unwrap().version,
            "Initial authorized work",
        )
        .unwrap();
    tick(&mut owner, 3);
    let first = harness.peer("main");
    let dispatch = tool(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    owner
        .approve(
            "approve-dispatch",
            dispatch["approval_id"].as_str().unwrap(),
            true,
        )
        .unwrap();
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 4);
    worker_reports(&mut owner, &harness, 30);
    let used = owner.state().unwrap().authorization.used_turns;
    assert_eq!(first.lock().unwrap().turns.len(), 1);
    let queued = owner.conversation.pending_for("main", None, 256).unwrap();
    assert!(!queued.is_empty());
    // Even without SummaryOnly capability, Fine mode wakes the live coordinator directly.
    tick(&mut owner, 3);
    assert_eq!(owner.state().unwrap().authorization.used_turns, used + 1);
    assert_eq!(first.lock().unwrap().turns.len(), 2);
    assert!(
        owner
            .conversation
            .messages(None, None, 256)
            .unwrap()
            .items
            .iter()
            .all(|m| !m.id.starts_with("summary-unavailable-"))
    );
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    for index in 0..260 {
        owner
            .conversation
            .append(ChatMessage {
                id: format!("material-backlog-{index}"),
                sequence: 0,
                author: MessageAuthor::Lab,
                instance_id: None,
                task_id: None,
                run_id: None,
                kind: MessageKind::Status,
                text: "Returned material, not user intent".into(),
                delivery: MessageDelivery::Queued,
                turn_id: None,
                recipient: Some("main".into()),
                source_outbox: None,
                target_run: None,
            })
            .unwrap();
    }
    owner
        .send(
            "explicit-user",
            owner.state().unwrap().version,
            "ONLY-DIRECT-INPUT",
        )
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(first.lock().unwrap().turns.len(), 3);
    assert!(
        first.lock().unwrap().turns[2]
            .1
            .contains("ONLY-DIRECT-INPUT")
    );
    owner.shutdown().unwrap();
}

#[test]
fn summary_switch_waits_for_project_resume_and_available_turn_budget() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner_factory(Box::new(SummaryFactory(harness.clone())));
    configured(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Codex,
        ControlMode::Fine,
    );
    owner
        .send("initial-user", owner.state().unwrap().version, "Work")
        .unwrap();
    tick(&mut owner, 3);
    let dispatch = tool(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    owner
        .approve(
            "approve-dispatch",
            dispatch["approval_id"].as_str().unwrap(),
            true,
        )
        .unwrap();
    tick(&mut owner, 3);
    worker_reports(&mut owner, &harness, 30);
    let original = harness.peer("main");
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    assert!(!original.lock().unwrap().closed);
    let used = owner.state().unwrap().authorization.used_turns;
    owner
        .authorize(
            "exact-budget",
            owner.state().unwrap().version,
            true,
            true,
            used,
        )
        .unwrap();
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 2);
    assert!(!original.lock().unwrap().closed);
    owner
        .authorize(
            "additional-summary-turn",
            owner.state().unwrap().version,
            true,
            true,
            used + 1,
        )
        .unwrap();
    tick(&mut owner, 3);
    assert!(!original.lock().unwrap().closed);
    assert!(
        !harness
            .peer("main")
            .lock()
            .unwrap()
            .context
            .as_ref()
            .unwrap()
            .summary_only
    );
    assert_eq!(original.lock().unwrap().turns.len(), 2);
    assert_eq!(owner.state().unwrap().authorization.used_turns, used + 1);
    owner.shutdown().unwrap();
}

#[test]
fn control_scope_rejects_unknown_or_misspelled_fields() {
    assert!(
        serde_json::from_value::<ControlScope>(
            json!({"kind":"project","run_id":"accidental-target"})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<ControlScope>(
            json!({"kind":"coordinator","task_id":"accidental-target"})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<ControlScope>(
            json!({"kind":"run","task_id":"task","run_id":"run","runid":"typo"})
        )
        .is_err()
    );
    assert_eq!(
        serde_json::from_value::<ControlScope>(
            json!({"kind":"run","task_id":"task","run_id":"run"})
        )
        .unwrap(),
        ControlScope::Run {
            task_id: "task".into(),
            run_id: "run".into()
        }
    );
}

#[test]
fn summary_switch_tail_pause_prevents_resuming_coordinator_and_sending_worker_input() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner_factory(Box::new(SummaryFactory(harness.clone())));
    configured(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Codex,
        ControlMode::Fine,
    );
    owner
        .send("initial", owner.state().unwrap().version, "work")
        .unwrap();
    tick(&mut owner, 3);
    let dispatch = tool(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    owner
        .approve(
            "dispatch-approved",
            dispatch["approval_id"].as_str().unwrap(),
            true,
        )
        .unwrap();
    tick(&mut owner, 3);
    let main = harness.peer("main");
    let turn = main.lock().unwrap().turns[0].0.clone();
    main.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::PermissionRequested {
            turn_key: turn.clone(),
            request_id: "late-permission".into(),
            tool_item_id: None,
            kind: "Bash".into(),
            payload: json!({"command":"echo approved"}),
        });
    tick(&mut owner, 1);
    owner
        .approve(
            "permission-approved",
            &format!("{turn}:late-permission"),
            true,
        )
        .unwrap();
    main.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::WriteCompleted {
            write_id: 1001,
            turn_key: None,
            outcome: WriteOutcome::NotWritten,
        });
    let task_id = TaskId::new(dispatch["task_id"].as_str().unwrap()).unwrap();
    let run = owner.application.task(&task_id).unwrap().task.runs()[0]
        .id
        .as_str()
        .to_owned();
    owner
        .send_worker(
            "worker-later",
            task_id.as_str(),
            &run,
            "must wait after the tail failure",
        )
        .unwrap();
    let worker = harness.peer("worker");
    harness.finish("worker", ChannelTurnOutcome::Completed);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    assert_eq!(
        harness.0.lock().unwrap().len(),
        2,
        "no summary attempt may be launched after pause"
    );
    assert_eq!(
        worker.lock().unwrap().turns.len(),
        1,
        "the same tick must not send a later worker turn"
    );
    assert_eq!(
        owner
            .conversation
            .message("user-worker-worker-later")
            .unwrap()
            .delivery,
        MessageDelivery::Queued
    );
    owner.shutdown().unwrap();
}

#[test]
fn unconfirmed_summary_start_keeps_its_initial_batch_before_switching_to_direct_input() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner_factory(Box::new(DelayedSummaryIdentityFactory(harness.clone())));
    configured(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Codex,
        ControlMode::Fine,
    );
    owner
        .send(
            "original",
            owner.state().unwrap().version,
            "original unknown work",
        )
        .unwrap();
    tick(&mut owner, 3);
    let original = harness.peer("main");
    let old_session = original
        .lock()
        .unwrap()
        .context
        .as_ref()
        .unwrap()
        .session_id
        .clone();
    original
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }));
    tick(&mut owner, 2);
    owner
        .recover_session(
            "new-confirmed-session",
            owner.state().unwrap().version,
            SessionRecoveryRequest {
                session_id: old_session,
                action: RecoveryAction::NewCoordinatorSession,
                process_stopped: true,
                effects_checked: true,
                reason: "Original identity cannot resume".into(),
            },
        )
        .unwrap();
    assert_eq!(owner.state().unwrap().control, LabControl::Active);
    owner.autostart_coordinator().unwrap();
    let first = harness.peer("main");
    let session = first
        .lock()
        .unwrap()
        .context
        .as_ref()
        .unwrap()
        .session_id
        .clone();
    assert!(
        owner
            .application
            .session(&session)
            .unwrap()
            .native_session_id
            .is_none()
    );
    owner
        .send(
            "arrived-during-startup",
            owner.state().unwrap().version,
            "DIRECT-AFTER-STARTUP",
        )
        .unwrap();
    tick(&mut owner, 1); // InputReady requires the first input to obtain identity
    assert!(!first.lock().unwrap().closed);
    assert_eq!(first.lock().unwrap().turns.len(), 1);
    assert!(
        first.lock().unwrap().turns[0]
            .1
            .contains("DIRECT-AFTER-STARTUP")
    );
    assert!(
        first.lock().unwrap().turns[0]
            .1
            .contains("恢复后的 Lab 工作上下文")
    );
    assert!(
        !first.lock().unwrap().turns[0]
            .1
            .contains("original unknown work")
    );
    assert_eq!(harness.0.lock().unwrap().len(), 2);
    tick(&mut owner, 1);
    assert!(
        owner
            .application
            .session(&session)
            .unwrap()
            .native_session_id
            .is_some()
    );
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    let current = harness.peer("main");
    assert_eq!(
        current.lock().unwrap().context.as_ref().unwrap().session_id,
        session
    );
    assert!(
        !current
            .lock()
            .unwrap()
            .context
            .as_ref()
            .unwrap()
            .summary_only
    );
    assert_eq!(
        owner.conversation.message("original").unwrap().delivery,
        MessageDelivery::Reconcile
    );
    owner.shutdown().unwrap();
}

fn manual_repair_task() -> (Fixture, Harness, ProjectController) {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .configure_without_coordinator(
            "manual",
            owner.state().unwrap().version,
            vec![],
            ControlMode::Automatic,
        )
        .unwrap();
    user_task_command(
        &mut owner,
        "create-repair",
        "repair-task",
        prismlab_application::Command::Create {
            coordinator: None,
            requirements: serde_json::from_value(requirement()).unwrap(),
        },
    );
    (fixture, harness, owner)
}

#[test]
fn prelaunch_revision_starts_the_same_run_with_only_current_authorized_requirements() {
    let (_fixture, harness, mut owner) = manual_repair_task();
    let dispatched = owner
        .dispatch_task(
            "prelaunch",
            TaskDispatchRequest {
                task_id: "repair-task".into(),
                expected_version: 1,
                revision: 1,
                instance_id: "worker".into(),
                reason: "initial authorization".into(),
            },
        )
        .unwrap();
    let mut requirements: prismlab_application::Requirements =
        serde_json::from_value(requirement()).unwrap();
    requirements.goal = "new goal before native startup".into();
    user_task_command(
        &mut owner,
        "revise-before-start",
        "repair-task",
        prismlab_application::Command::Revise {
            revision: 1,
            requirements,
            reason: "User changes requirements before execution".into(),
        },
    );
    let version = owner
        .application
        .task(&TaskId::new("repair-task").unwrap())
        .unwrap()
        .version;
    owner
        .deliver_revision(
            "deliver-before-start",
            TaskRevisionRequest {
                task_id: "repair-task".into(),
                expected_version: version,
                revision: 2,
                run_id: dispatched.run_id.clone(),
                reason: "Explicitly authorize r2 to this unstarted Run".into(),
            },
        )
        .unwrap();
    tick(&mut owner, 3);
    let peer = harness.peer("worker");
    assert!(
        peer.lock().unwrap().turns[0]
            .1
            .contains("new goal before native startup")
    );
    assert!(!peer.lock().unwrap().turns[0].1.contains("test work"));
    let adopted = tool(
        &mut owner,
        &harness,
        "worker",
        1,
        "lab_adopt_revision",
        json!({"revision":2}),
    );
    assert_eq!(adopted["adopted"], true);
    let task = owner
        .application
        .task(&TaskId::new("repair-task").unwrap())
        .unwrap()
        .task;
    assert_eq!(task.runs().len(), 1);
    assert_eq!(task.runs()[0].id.as_str(), dispatched.run_id);
    assert_eq!(task.runs()[0].dispatched_revision.get(), 1);
    assert_eq!(
        task.runs()[0]
            .adopted_revisions
            .iter()
            .map(|r| r.get())
            .collect::<Vec<_>>(),
        vec![2]
    );
    owner.shutdown().unwrap();
}

#[test]
fn partial_authorization_can_finish_original_dispatch_after_pause_resume_and_reopen() {
    let (fixture, harness, mut owner) = manual_repair_task();
    let db = rusqlite::Connection::open(owner.lease.database_path()).unwrap();
    db.execute_batch("CREATE TRIGGER fail_dispatch BEFORE INSERT ON commands WHEN NEW.id = 'user-dispatch-storage-failure-dispatch' BEGIN SELECT RAISE(ABORT,'induced dispatch write failure'); END;").unwrap();
    let request = TaskDispatchRequest {
        task_id: "repair-task".into(),
        expected_version: 1,
        revision: 1,
        instance_id: "worker".into(),
        reason: "User explicitly authorizes execution".into(),
    };
    assert_eq!(
        owner.dispatch_task("storage-failure", request.clone()),
        Err(CollaborationError::Storage)
    );
    let task = owner
        .application
        .task(&TaskId::new("repair-task").unwrap())
        .unwrap()
        .task;
    assert_eq!(task.authorizations().len(), 1);
    assert!(task.runs().is_empty());
    db.execute_batch("DROP TRIGGER fail_dispatch;").unwrap();
    drop(db);
    user_task_command(
        &mut owner,
        "pause-repair",
        "repair-task",
        prismlab_application::Command::Pause {
            reason: "Stop while fixing storage".into(),
        },
    );
    user_task_command(
        &mut owner,
        "resume-repair",
        "repair-task",
        prismlab_application::Command::Resume,
    );
    drop(owner);
    let mut owner = fixture.owner(harness.clone());
    assert_eq!(owner.state().unwrap().control, LabControl::Active);
    owner
        .control(
            "resume-reopened-project",
            owner.state().unwrap().version,
            "resume",
        )
        .unwrap();
    let receipt = owner
        .dispatch_task("storage-failure", request.clone())
        .unwrap();
    assert_eq!(
        receipt,
        owner
            .dispatch_task("storage-failure", request.clone())
            .unwrap()
    );
    user_task_command(
        &mut owner,
        "pause-after-success",
        "repair-task",
        prismlab_application::Command::Pause {
            reason: "Pause after accepted dispatch".into(),
        },
    );
    assert_eq!(
        receipt,
        owner.dispatch_task("storage-failure", request).unwrap()
    );
    let task = owner
        .application
        .task(&TaskId::new("repair-task").unwrap())
        .unwrap()
        .task;
    assert_eq!(task.authorizations().len(), 1);
    assert_eq!(task.runs().len(), 1);
    assert_eq!(task.control(), prismlab_domain::TaskControl::Paused);
    owner.shutdown().unwrap();
}

fn user_task_command(
    owner: &mut ProjectController,
    id: &str,
    task: &str,
    command: prismlab_application::Command,
) {
    let task_id = TaskId::new(task).unwrap();
    let version = owner
        .application
        .task(&task_id)
        .map(|t| t.version)
        .unwrap_or(0);
    owner
        .application
        .execute(
            "user-token",
            prismlab_application::CommandRequest {
                id: id.into(),
                task_id,
                expected_version: Some(version),
                command,
            },
        )
        .unwrap();
}

#[test]
fn manual_task_revisions_rework_and_reopening_keep_one_task_and_independent_runs() {
    use prismlab_application::{Assessment, Command, ReopenTo, ReviewResult, Source, Verdict};
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .configure_without_coordinator(
            "manual",
            owner.state().unwrap().version,
            vec![],
            ControlMode::Automatic,
        )
        .unwrap();
    user_task_command(
        &mut owner,
        "create-manual",
        "manual-task",
        Command::Create {
            coordinator: None,
            requirements: serde_json::from_value(requirement()).unwrap(),
        },
    );
    let mut previous_runs = vec![];
    for revision in 1..=3 {
        let view = owner
            .application
            .task(&TaskId::new("manual-task").unwrap())
            .unwrap();
        let request = TaskDispatchRequest {
            task_id: "manual-task".into(),
            expected_version: view.version,
            revision,
            instance_id: "worker".into(),
            reason: "Explicit user authorization for this revision".into(),
        };
        let command = format!("execute-{revision}");
        let receipt = owner.dispatch_task(&command, request.clone()).unwrap();
        assert_eq!(receipt, owner.dispatch_task(&command, request).unwrap());
        previous_runs.push(receipt.run_id.clone());
        tick(&mut owner, 3);
        let duplicate_live = TaskDispatchRequest {
            task_id: "manual-task".into(),
            expected_version: owner
                .application
                .task(&TaskId::new("manual-task").unwrap())
                .unwrap()
                .version,
            revision,
            instance_id: "worker".into(),
            reason: "must not overlap".into(),
        };
        assert!(
            owner
                .dispatch_task(&format!("overlap-{revision}"), duplicate_live)
                .is_err()
        );
        owner
            .send_worker(
                &format!("supplement-{revision}"),
                "manual-task",
                &receipt.run_id,
                "Supplemental evidence, same requirements",
            )
            .unwrap();
        let submitted = tool(
            &mut owner,
            &harness,
            "worker",
            1,
            "lab_submit",
            json!({"adopted_revision":revision,"summary":"result","artifacts":["result.txt"],"checks":["synthetic"],"remaining_work":[]}),
        );
        harness.finish("worker", ChannelTurnOutcome::Completed);
        tick(&mut owner, 2);
        // Submitted worker stays resident while AwaitingReview and handles the queued supplement turn.
        assert_eq!(harness.peer("worker").lock().unwrap().turns.len(), 2);
        harness.finish("worker", ChannelTurnOutcome::Completed);
        tick(&mut owner, 2);
        let view = owner
            .application
            .task(&TaskId::new("manual-task").unwrap())
            .unwrap();
        assert_eq!(view.task.runs().len(), revision as usize);
        assert_eq!(view.task.submissions().len(), revision as usize);
        let review = TaskReviewRequest {
            task_id: "manual-task".into(),
            expected_version: view.version,
            revision,
            submission_id: submitted["submission_id"].as_str().unwrap().into(),
            outcome: if revision == 1 {
                ReviewResult::Rework
            } else {
                ReviewResult::Accepted
            },
            rationale: "User checked the evidence".into(),
            assessments: vec![Assessment {
                criterion_index: 0,
                verdict: if revision == 1 {
                    Verdict::NotSatisfied
                } else {
                    Verdict::Satisfied
                },
                evidence: vec![(Source::UserConfirmation, "checked".into())],
            }],
        };
        let version = owner
            .review_task(&format!("review-{revision}"), &review)
            .unwrap();
        assert_eq!(
            version,
            owner
                .review_task(&format!("review-{revision}"), &review)
                .unwrap()
        );
        tick(&mut owner, 2);
        if revision == 2 {
            user_task_command(
                &mut owner,
                "reopen",
                "manual-task",
                Command::Reopen {
                    destination: ReopenTo::Rework,
                    reason: "User extends the work".into(),
                },
            );
        }
        if revision < 3 {
            let mut requirements: prismlab_application::Requirements =
                serde_json::from_value(requirement()).unwrap();
            requirements.goal = format!("revision {}", revision + 1);
            user_task_command(
                &mut owner,
                &format!("revise-{revision}"),
                "manual-task",
                Command::Revise {
                    revision,
                    requirements,
                    reason: "User explicitly changes the goal".into(),
                },
            );
        }
    }
    let task = owner
        .application
        .task(&TaskId::new("manual-task").unwrap())
        .unwrap()
        .task;
    assert_eq!(task.status(), TaskStatus::Completed);
    assert_eq!(
        task.runs()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        previous_runs.iter().map(String::as_str).collect::<Vec<_>>()
    );
    assert_eq!(
        owner.application.task_page(None, 256).unwrap().items.len(),
        1
    );
    owner.shutdown().unwrap();
}

#[test]
fn scoped_stop_preserves_other_runs_and_replay_never_stops_a_later_turn() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .send("start", owner.state().unwrap().version, "work")
        .unwrap();
    tick(&mut owner, 3);
    let dispatched = tool(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    tick(&mut owner, 3);
    let version = owner.state().unwrap().version;
    owner
        .control_scoped("stop-main", version, "stop", ControlScope::Coordinator)
        .unwrap();
    tick(&mut owner, 1);
    assert_eq!(owner.state().unwrap().control, LabControl::Active);
    assert!(
        owner
            .conversation
            .active_turns()
            .unwrap()
            .iter()
            .any(|t| t.instance_id == "worker")
    );
    owner
        .send("next", owner.state().unwrap().version, "next turn")
        .unwrap();
    tick(&mut owner, 2);
    owner
        .control_scoped("stop-main", version, "stop", ControlScope::Coordinator)
        .unwrap();
    tick(&mut owner, 1);
    assert!(
        owner
            .conversation
            .active_turns()
            .unwrap()
            .iter()
            .any(|t| t.instance_id == "main")
    );
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    assert!(owner.can_stop());
    let scope = ControlScope::Run {
        task_id: dispatched["task_id"].as_str().unwrap().into(),
        run_id: dispatched["run_id"].as_str().unwrap().into(),
    };
    assert!(owner.stoppable_scopes().contains(&scope));
    owner
        .control_scoped(
            "stop-idle-worker",
            owner.state().unwrap().version,
            "stop",
            scope,
        )
        .unwrap();
    assert!(
        owner
            .conversation
            .active_turns()
            .unwrap()
            .iter()
            .any(|t| t.instance_id == "main")
    );
    assert!(
        !owner
            .stoppable_scopes()
            .iter()
            .any(|s| matches!(s, ControlScope::Run { .. }))
    );
    owner.shutdown().unwrap();
}

#[test]
fn worker_recovery_resumes_same_owned_run_without_replaying_then_can_confirm_end() {
    use prismlab_application::Command;
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .configure_without_coordinator(
            "manual",
            owner.state().unwrap().version,
            vec![],
            ControlMode::Automatic,
        )
        .unwrap();
    user_task_command(
        &mut owner,
        "create",
        "recover-task",
        Command::Create {
            coordinator: None,
            requirements: serde_json::from_value(requirement()).unwrap(),
        },
    );
    let request = TaskDispatchRequest {
        task_id: "recover-task".into(),
        expected_version: 1,
        revision: 1,
        instance_id: "worker".into(),
        reason: "first execution".into(),
    };
    let dispatched = owner.dispatch_task("dispatch", request).unwrap();
    tick(&mut owner, 3);
    let old = harness.peer("worker");
    let context = old.lock().unwrap().context.clone().unwrap();
    let old_turn = old.lock().unwrap().turns[0].0.clone();
    old.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }));
    tick(&mut owner, 2);
    let item = owner
        .recovery_items()
        .unwrap()
        .into_iter()
        .find(|i| i.role == MessageAuthor::Executor)
        .unwrap();
    assert!(item.can_resume && item.can_end && !item.can_start_new);
    assert_eq!(item.run_id.as_deref(), Some(dispatched.run_id.as_str()));
    owner
        .control(
            "pause-before-recovery",
            owner.state().unwrap().version,
            "pause",
        )
        .unwrap();
    let version = owner.state().unwrap().version;
    let request = SessionRecoveryRequest {
        session_id: context.session_id.clone(),
        action: RecoveryAction::ResumeOriginal,
        process_stopped: true,
        effects_checked: true,
        reason: "Checked output files\nand stopped prior process".into(),
    };
    assert_eq!(
        owner.recover_session(
            "unchecked-worker",
            version,
            SessionRecoveryRequest {
                effects_checked: false,
                ..request.clone()
            }
        ),
        Err(CollaborationError::InvalidInput)
    );
    owner
        .recover_session("recover-worker", version, request.clone())
        .unwrap();
    owner
        .recover_session("recover-worker", version, request.clone())
        .unwrap();
    assert_eq!(
        owner.recover_session(
            "recover-worker",
            version,
            SessionRecoveryRequest {
                reason: "different decision".into(),
                ..request
            }
        ),
        Err(CollaborationError::IdempotencyConflict)
    );
    assert_eq!(
        owner.conversation.turn(&old_turn).unwrap().state,
        TurnState::Abandoned
    );
    tick(&mut owner, 2);
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    assert_eq!(harness.0.lock().unwrap().len(), 1);
    owner
        .control("resume-project", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 3);
    let current = harness.peer("worker");
    let resumed = current.lock().unwrap().context.clone().unwrap();
    assert_eq!(resumed.session_id, context.session_id);
    assert_ne!(resumed.attempt_id, context.attempt_id);
    assert_eq!(
        resumed.resume_native.as_deref(),
        Some(format!("native-{}", context.session_id).as_str())
    );
    assert!(current.lock().unwrap().turns.is_empty());
    owner
        .send_worker(
            "after-resume",
            "recover-task",
            &dispatched.run_id,
            "Continue after check",
        )
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(current.lock().unwrap().turns.len(), 1);
    assert!(
        current.lock().unwrap().turns[0]
            .1
            .contains("Continue after check")
    );
    assert!(
        !current.lock().unwrap().turns[0]
            .1
            .contains("shared directory")
    );
    assert!(
        !current.lock().unwrap().turns[0]
            .1
            .contains("first execution")
    );
    let task = owner
        .application
        .task(&TaskId::new("recover-task").unwrap())
        .unwrap()
        .task;
    assert_eq!(task.runs().len(), 1);
    let question = tool(
        &mut owner,
        &harness,
        "worker",
        1,
        "lab_question",
        json!({"question":"Need a decision", "dependent_work":"next file edit"}),
    );
    current
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }));
    tick(&mut owner, 2);
    let version = owner.state().unwrap().version;
    owner
        .recover_session(
            "end-worker",
            version,
            SessionRecoveryRequest {
                session_id: resumed.session_id,
                action: RecoveryAction::ConfirmEnded,
                process_stopped: true,
                effects_checked: true,
                reason: "User ends this attempt after checking effects".into(),
            },
        )
        .unwrap();
    assert!(owner.conversation.active_turns().unwrap().is_empty());
    assert!(owner.recovery_items().unwrap().is_empty());
    assert!(owner.pending_questions().unwrap().is_empty());
    owner
        .answer(
            "answer-after-ended",
            question["question_id"].as_str().unwrap(),
            "later information",
            None,
        )
        .unwrap();
    let q = &owner.state().unwrap().questions[question["question_id"].as_str().unwrap()];
    assert!(q.answer.is_none() && q.closed_reason.is_some());
    assert!(!q.answers[0].effective);
    let view = owner
        .application
        .task(&TaskId::new("recover-task").unwrap())
        .unwrap();
    assert_eq!(
        view.task.runs()[0].exit,
        Some(prismlab_domain::RunExit::Interrupted)
    );
    assert_eq!(owner.state().unwrap().control, LabControl::Active);
    owner
        .control(
            "resume-after-ended",
            owner.state().unwrap().version,
            "resume",
        )
        .unwrap();
    owner
        .dispatch_task(
            "retry-after-check",
            TaskDispatchRequest {
                task_id: "recover-task".into(),
                expected_version: view.version,
                revision: 1,
                instance_id: "worker".into(),
                reason: "Explicit new independent attempt".into(),
            },
        )
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(
        owner
            .application
            .task(&TaskId::new("recover-task").unwrap())
            .unwrap()
            .task
            .runs()
            .len(),
        2
    );
    owner.shutdown().unwrap();
}

#[test]
fn coordinator_replacement_keeps_instance_links_sessions_and_preserves_unknown_input() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .send(
            "uncertain-original",
            owner.state().unwrap().version,
            "unknown side effect command",
        )
        .unwrap();
    tick(&mut owner, 3);
    let peer = harness.peer("main");
    let old = peer.lock().unwrap().context.clone().unwrap();
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }));
    tick(&mut owner, 2);
    let version = owner.state().unwrap().version;
    let request = SessionRecoveryRequest {
        session_id: old.session_id.clone(),
        action: RecoveryAction::NewCoordinatorSession,
        process_stopped: true,
        effects_checked: true,
        reason: "Original native conversation cannot be resumed".into(),
    };
    owner
        .recover_session("replace-session", version, request.clone())
        .unwrap();
    assert_eq!(owner.state().unwrap().control, LabControl::Active);
    owner
        .send(
            "after-replace",
            owner.state().unwrap().version,
            "Continue in replacement session",
        )
        .unwrap();
    tick(&mut owner, 3);
    owner
        .recover_session("replace-session", version, request)
        .unwrap();
    let state = owner.state().unwrap();
    let coordinator = state.coordinator.unwrap();
    assert_eq!(coordinator.instance_id, "main");
    assert_ne!(coordinator.session_id.as_ref(), Some(&old.session_id));
    assert_eq!(
        state.session_recovery_results["replace-session"].replacement_session_id,
        coordinator.session_id
    );
    assert_eq!(
        owner
            .conversation
            .message("uncertain-original")
            .unwrap()
            .delivery,
        MessageDelivery::Reconcile
    );
    let peer = harness.peer("main");
    assert_eq!(peer.lock().unwrap().turns.len(), 1);
    assert!(
        !peer.lock().unwrap().turns[0]
            .1
            .contains("unknown side effect command")
    );
    assert!(
        peer.lock().unwrap().turns[0]
            .1
            .contains("恢复后的 Lab 工作上下文")
    );
    owner.shutdown().unwrap();
}

#[test]
fn live_revision_waits_for_turn_boundary_and_explicit_adoption_before_current_submission() {
    use prismlab_application::Command;
    for mode in [ControlMode::Automatic, ControlMode::Fine] {
        let fixture = Fixture::new();
        let harness = Harness::default();
        let mut owner = fixture.owner(harness.clone());
        configured(&mut owner, AgentRuntime::Codex, AgentRuntime::Claude, mode);
        owner
            .send("start", owner.state().unwrap().version, "work")
            .unwrap();
        tick(&mut owner, 3);
        let dispatched = tool(
            &mut owner,
            &harness,
            "main",
            1,
            "lab_dispatch",
            json!({"instance_id":"worker","requirements":requirement()}),
        );
        if mode == ControlMode::Fine {
            owner
                .approve(
                    "approve-first",
                    dispatched["approval_id"].as_str().unwrap(),
                    true,
                )
                .unwrap();
        }
        tick(&mut owner, 3);
        let task_id = TaskId::new(dispatched["task_id"].as_str().unwrap()).unwrap();
        let run_id = owner.application.task(&task_id).unwrap().task.runs()[0]
            .id
            .as_str()
            .to_owned();
        let initial_session = harness
            .peer("worker")
            .lock()
            .unwrap()
            .context
            .as_ref()
            .unwrap()
            .session_id
            .clone();
        tool(
            &mut owner,
            &harness,
            "worker",
            1,
            "lab_adopt_revision",
            json!({"revision":1}),
        );
        let mut requirements: prismlab_application::Requirements =
            serde_json::from_value(requirement()).unwrap();
        requirements.goal = "updated authorized goal".into();
        user_task_command(
            &mut owner,
            "revise",
            task_id.as_str(),
            Command::Revise {
                revision: 1,
                requirements,
                reason: "User changes goal".into(),
            },
        );
        let version = owner.application.task(&task_id).unwrap().version;
        let delivered = tool(
            &mut owner,
            &harness,
            "main",
            2,
            "lab_deliver_revision",
            json!({"task_id":task_id.as_str(),"run_id":run_id,"expected_version":version.to_string(),"revision":2,"reason":"Continue same live run with authorized new requirements"}),
        );
        if mode == ControlMode::Fine {
            assert_eq!(
                owner
                    .application
                    .task(&task_id)
                    .unwrap()
                    .task
                    .authorizations()
                    .len(),
                1
            );
            owner
                .approve(
                    "approve-revision",
                    delivered["approval_id"].as_str().unwrap(),
                    true,
                )
                .unwrap();
            owner
                .approve(
                    "approve-revision",
                    delivered["approval_id"].as_str().unwrap(),
                    true,
                )
                .unwrap();
        }
        tick(&mut owner, 2);
        assert_eq!(harness.peer("worker").lock().unwrap().turns.len(), 1);
        let old = tool(
            &mut owner,
            &harness,
            "worker",
            2,
            "lab_submit",
            json!({"adopted_revision":1,"summary":"old revision evidence","artifacts":[],"checks":[],"remaining_work":[]}),
        );
        assert_eq!(old["state"], "historical_submission");
        harness.finish("worker", ChannelTurnOutcome::Completed);
        tick(&mut owner, 3);
        let peer = harness.peer("worker");
        assert_eq!(
            peer.lock().unwrap().context.as_ref().unwrap().session_id,
            initial_session
        );
        assert_eq!(peer.lock().unwrap().turns.len(), 2);
        assert!(
            peer.lock().unwrap().turns[1]
                .1
                .contains("updated authorized goal")
        );
        let task = owner.application.task(&task_id).unwrap().task;
        assert_eq!(task.runs().len(), 1);
        assert_eq!(task.runs()[0].adopted_revisions.len(), 1);
        assert!(task.current_review_candidate().is_none());
        let adopted = tool(
            &mut owner,
            &harness,
            "worker",
            1,
            "lab_adopt_revision",
            json!({"revision":2}),
        );
        assert_eq!(adopted["adopted"], true);
        // The r1 submission is historical. An r2 turn waiting for a peer must
        // remain alive until r2 itself submits, not close because r1 once did.
        harness.finish("worker", ChannelTurnOutcome::Completed);
        tick(&mut owner, 2);
        assert!(!peer.lock().unwrap().closed);
        assert!(
            owner.application.task(&task_id).unwrap().task.runs()[0]
                .exit
                .is_none()
        );
        tool(
            &mut owner,
            &harness,
            "main",
            99,
            "lab_send_message",
            json!({"recipient":"worker","text":"Peer evidence for revision 2 is ready"}),
        );
        tick(&mut owner, 2);
        assert_eq!(peer.lock().unwrap().turns.len(), 3);
        let submitted = tool(
            &mut owner,
            &harness,
            "worker",
            2,
            "lab_submit",
            json!({"adopted_revision":2,"summary":"new revision evidence","artifacts":[],"checks":["synthetic"],"remaining_work":[]}),
        );
        assert_eq!(submitted["state"], "awaiting_review");
        harness.finish("worker", ChannelTurnOutcome::Completed);
        tick(&mut owner, 2);
        let view = owner.application.task(&task_id).unwrap();
        assert_eq!(view.task.runs()[0].revision_for_progress().get(), 2);
        assert_eq!(view.task.submissions().len(), 2);
        tool(
            &mut owner,
            &harness,
            "main",
            3,
            "lab_review",
            json!({"task_id":task_id.as_str(),"expected_version":view.version.to_string(),"revision":2,"submission_id":submitted["submission_id"],"outcome":"rework","rationale":"additional work required","assessments":[{"criterion_index":0,"verdict":"NotSatisfied","evidence":[["ExecutorReport","reported missing evidence"]]}]}),
        );
        tick(&mut owner, 2);
        let version = owner.application.task(&task_id).unwrap().version;
        let continued = tool(
            &mut owner,
            &harness,
            "main",
            4,
            "lab_continue_task",
            json!({"task_id":task_id.as_str(),"expected_version":version.to_string(),"revision":2,"instance_id":"worker","reason":"Address the review findings in another attempt"}),
        );
        if mode == ControlMode::Fine {
            owner
                .approve(
                    "approve-continue",
                    continued["approval_id"].as_str().unwrap(),
                    true,
                )
                .unwrap();
        }
        tick(&mut owner, 3);
        assert_eq!(
            owner.application.task(&task_id).unwrap().task.runs().len(),
            2
        );
        assert_eq!(
            owner.application.task_page(None, 256).unwrap().items.len(),
            1
        );
        owner.shutdown().unwrap();
    }
}

#[test]
fn both_runtime_role_orders_dispatch_submit_and_return_without_user_nudge() {
    for (main, worker) in [
        (AgentRuntime::Codex, AgentRuntime::Claude),
        (AgentRuntime::Claude, AgentRuntime::Codex),
    ] {
        let fixture = Fixture::new();
        let harness = Harness::default();
        let mut owner = fixture.owner(harness.clone());
        configured(&mut owner, main, worker, ControlMode::Automatic);
        owner
            .send(
                "user-message",
                owner.state().unwrap().version,
                "请协作完成任务",
            )
            .unwrap();
        tick(&mut owner, 3);
        let dispatched = tool(
            &mut owner,
            &harness,
            "main",
            1,
            "lab_dispatch",
            json!({"instance_id":"worker","requirements":requirement()}),
        );
        let duplicate = tool(
            &mut owner,
            &harness,
            "main",
            1,
            "lab_dispatch",
            json!({"instance_id":"worker","requirements":requirement()}),
        );
        assert_eq!(dispatched, duplicate);
        let task = dispatched["task_id"].as_str().unwrap().to_owned();
        harness.finish("main", ChannelTurnOutcome::Completed);
        tick(&mut owner, 3);
        assert!(
            owner
                .application
                .task(&TaskId::new(&task).unwrap())
                .unwrap()
                .task
                .runs()[0]
                .started
        );
        let submitted = tool(
            &mut owner,
            &harness,
            "worker",
            1,
            "lab_submit",
            json!({"adopted_revision":1,"summary":"finished","artifacts":["result.txt"],"checks":["synthetic check"],"remaining_work":[]}),
        );
        assert_eq!(submitted["applied"], true);
        // Delivery and start alone started no coordinator turn (F2).
        assert_eq!(harness.peer("main").lock().unwrap().turns.len(), 1);
        harness.finish("worker", ChannelTurnOutcome::Completed);
        tick(&mut owner, 2);
        // The submission wakes the coordinator once; the progress records
        // and the normal exit after it travel along as a summary.
        let feedback_turn = {
            let main_peer = harness.peer("main");
            let peer = main_peer.lock().unwrap();
            assert_eq!(peer.turns.len(), 2);
            peer.turns[1].1.clone()
        };
        assert!(
            feedback_turn.contains("Lab return card:") && feedback_turn.contains("kind=submitted")
        );
        let (actionable, progress) = feedback_turn.split_once("\n\nProgress records").unwrap();
        assert!(!actionable.contains("\"Delivery\"") && !actionable.contains("\"Started\""));
        for note in [
            "native input receipt recorded",
            "native execution start observed",
            "executor reported adopting the delivered revision",
        ] {
            assert!(progress.contains(note), "{note}: {progress}");
        }
        let status = tool(
            &mut owner,
            &harness,
            "main",
            2,
            "lab_task_status",
            json!({"task_id":task}),
        );
        tool(
            &mut owner,
            &harness,
            "main",
            3,
            "lab_review",
            json!({"task_id":task,"expected_version":status["version"],"revision":1,"submission_id":submitted["submission_id"],"outcome":"accepted","rationale":"checked synthetic evidence","assessments":[{"criterion_index":0,"verdict":"Satisfied","evidence":[["ExecutorReport","synthetic reported checks"]]}]}),
        );
        assert_eq!(
            owner
                .application
                .task(&TaskId::new(&task).unwrap())
                .unwrap()
                .task
                .status(),
            TaskStatus::Completed
        );
        // After the review a normal exit following the submission (if it was
        // not already in that batch) does not start another turn.
        harness.finish("main", ChannelTurnOutcome::Completed);
        tick(&mut owner, 3);
        assert_eq!(harness.peer("main").lock().unwrap().turns.len(), 2);
        assert!(
            !owner
                .application
                .outbox_page(DeliveryState::Confirmed, None, 256)
                .unwrap()
                .items
                .is_empty()
        );
        assert_eq!(
            owner
                .conversation
                .messages(None, None, 256)
                .unwrap()
                .items
                .iter()
                .filter(|m| m.author == MessageAuthor::User)
                .count(),
            1
        );
        owner.shutdown().unwrap();
    }
}

#[test]
fn pause_retains_feedback_first_answer_wins_and_executor_cannot_dispatch() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .send("message", owner.state().unwrap().version, "work")
        .unwrap();
    tick(&mut owner, 3);
    tool(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    let question = tool(
        &mut owner,
        &harness,
        "worker",
        1,
        "lab_question",
        json!({"question":"which dataset?"}),
    );
    let denied=owner.bridge(&harness.token("worker"),json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"lab_dispatch","arguments":{"instance_id":"main","requirements":requirement()}}})).unwrap().unwrap();
    assert_eq!(denied["result"]["isError"], true);
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    let before = harness.peer("main").lock().unwrap().turns.len();
    tick(&mut owner, 2);
    assert_eq!(harness.peer("main").lock().unwrap().turns.len(), before);
    owner
        .answer(
            "answer-user",
            question["question_id"].as_str().unwrap(),
            "dataset A",
            None,
        )
        .unwrap();
    owner
        .answer(
            "answer-late",
            question["question_id"].as_str().unwrap(),
            "dataset B",
            Some("main"),
        )
        .unwrap();
    let state = owner.state().unwrap();
    let question = &state.questions[question["question_id"].as_str().unwrap()];
    assert_eq!(question.answer.as_deref(), Some("dataset A"));
    assert_eq!(question.answers.len(), 2);
    assert!(question.answers[0].effective);
    assert!(!question.answers[1].effective);
    assert!(question.answers[0].answered_at_ms > 0);
    let copy = owner
        .conversation
        .message("answer-user-coordinator")
        .unwrap();
    assert_eq!(copy.recipient.as_deref(), Some("main"));
    assert_eq!(copy.delivery, MessageDelivery::Queued);
    assert!(owner.coordinator_lock_reason().unwrap().is_none());
    assert!(owner.roster_lock_reason().unwrap().is_some());
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    owner
        .control("stop", owner.state().unwrap().version, "stop")
        .unwrap();
    tick(&mut owner, 1);
    assert_eq!(owner.state().unwrap().control, LabControl::Active);
    owner.shutdown().unwrap();
}

#[test]
fn worker_answer_turn_preserves_message_receipts_without_repeating_run_progress() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let task = dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let peer = harness.peer("worker");
    let first_turn = peer.lock().unwrap().turns[0].0.clone();
    let question = tool(
        &mut owner,
        &harness,
        "worker",
        31,
        "lab_question",
        json!({"question":"How many sentences?"}),
    );
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    let question_id = question["question_id"].as_str().unwrap();
    owner
        .answer(
            "answer-two",
            question_id,
            "Use two sentences.",
            Some("main"),
        )
        .unwrap();
    let before = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap()
        .version;
    tick(&mut owner, 3);
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(&task).unwrap())
            .unwrap()
            .version,
        before
    );
    assert_eq!(peer.lock().unwrap().turns.len(), 2);
    let second_turn = peer.lock().unwrap().turns[1].0.clone();
    assert_ne!(first_turn, second_turn);
    assert!(
        peer.lock().unwrap().turns[1]
            .1
            .contains("Use two sentences.")
    );
    assert_eq!(
        owner.conversation.message("answer-two").unwrap().delivery,
        MessageDelivery::Accepted
    );
    let submitted = tool(
        &mut owner,
        &harness,
        "worker",
        32,
        "lab_submit",
        json!({
            "adopted_revision":1,"summary":"First sentence. Second sentence.",
            "artifacts":["answer"],"checks":["two sentences"],"remaining_work":[]
        }),
    );
    assert_eq!(submitted["applied"], true);
    harness.finish("worker", ChannelTurnOutcome::Completed);
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }));
    tick(&mut owner, 2);
    for turn_id in [&first_turn, &second_turn] {
        let turn = owner.conversation.turn(turn_id).unwrap();
        assert_eq!(turn.state, TurnState::Completed);
        assert!(!turn.messages.is_empty());
        for message_id in turn.messages {
            let message = owner.conversation.message(&message_id).unwrap();
            assert_eq!(message.delivery, MessageDelivery::Processed);
            assert_eq!(message.turn_id.as_ref(), Some(turn_id));
        }
    }
    let facts = owner
        .conversation
        .messages(None, Some(&task), 256)
        .unwrap()
        .items
        .into_iter()
        .filter(|message| message.source_outbox.is_some())
        .filter_map(|message| serde_json::from_str::<Value>(&message.text).ok())
        .filter_map(|value| {
            value["RecordFact"]
                .as_object()
                .map(|_| value["RecordFact"]["kind"].clone())
        })
        .collect::<Vec<_>>();
    assert_eq!(facts.iter().filter(|kind| **kind == "Delivery").count(), 1);
    assert_eq!(facts.iter().filter(|kind| **kind == "Started").count(), 1);
    assert_eq!(
        facts
            .iter()
            .filter(|kind| kind.get("Submitted").is_some())
            .count(),
        1
    );
    assert_eq!(
        facts
            .iter()
            .filter(|kind| kind.get("Exited").is_some())
            .count(),
        1
    );
    assert_eq!(
        owner.state().unwrap().questions[question_id]
            .answer
            .as_deref(),
        Some("Use two sentences.")
    );
    owner.shutdown().unwrap();
}

#[test]
fn fine_dispatch_is_a_real_gate_and_native_text_never_dispatches() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Codex,
        ControlMode::Fine,
    );
    owner
        .send("message", owner.state().unwrap().version, "work")
        .unwrap();
    tick(&mut owner, 3);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::AssistantText {
            turn_key: turn,
            message_id: "m".into(),
            text: "{\"dispatch\":\"worker\"}".into(),
            delta: false,
        });
    tick(&mut owner, 1);
    assert!(
        owner
            .application
            .task_page(None, 256)
            .unwrap()
            .items
            .is_empty()
    );
    let dispatched = tool(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    assert_eq!(dispatched["state"], "awaiting_approval");
    tick(&mut owner, 2);
    assert_eq!(harness.0.lock().unwrap().len(), 1);
    owner
        .approve("approve", dispatched["approval_id"].as_str().unwrap(), true)
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(harness.0.lock().unwrap().len(), 2);
    owner.shutdown().unwrap();
}

#[test]
fn store_pages_registry_and_command_replays_preserve_exact_identity() {
    let fixture = Fixture::new();
    let mut registry = ProjectRegistry::open(&fixture.root.join("registry")).unwrap();
    let p = registry
        .register("register", &fixture.root.join("work"), "P")
        .unwrap();
    assert_eq!(
        registry
            .register("register", &fixture.root.join("work"), "P")
            .unwrap(),
        p
    );
    assert_eq!(registry.list().unwrap().len(), 1);
    assert_eq!(
        registry.register("register", &fixture.root.join("work"), "Changed"),
        Err(CollaborationError::IdempotencyConflict)
    );
    assert!(registry.register("bad", &fixture.root, "overlap").is_err());
    let mut store =
        ConversationStore::open(&fixture.root.join("private/chat.sqlite"), "p").unwrap();
    store
        .decide("decision", Some(0), &json!({"x":1}), |s| {
            s.control = LabControl::Paused;
            Ok(())
        })
        .unwrap();
    assert!(
        store
            .decide("decision", Some(0), &json!({"x":1}), |_| panic!(
                "replay mutated"
            ))
            .unwrap()
    );
    assert_eq!(
        store.decide("decision", Some(0), &json!({"x":2}), |_| Ok(())),
        Err(CollaborationError::IdempotencyConflict)
    );
    for n in 0..3 {
        store
            .append(ChatMessage {
                id: format!("m{n}"),
                sequence: 0,
                author: MessageAuthor::User,
                instance_id: None,
                task_id: None,
                run_id: None,
                kind: MessageKind::Text,
                text: "text".into(),
                delivery: MessageDelivery::Queued,
                turn_id: None,
                recipient: Some("main".into()),
                source_outbox: None,
                target_run: None,
            })
            .unwrap();
    }
    let first = store.messages(None, None, 2).unwrap();
    assert_eq!(first.items.len(), 2);
    assert_eq!(
        store
            .messages(first.next_after, None, 2)
            .unwrap()
            .items
            .len(),
        1
    );
    assert!(store.messages(None, None, 0).is_err());
    let turn = ChatTurn {
        id: "turn".into(),
        instance_id: "main".into(),
        session_id: "session".into(),
        attempt_id: "attempt".into(),
        role: MessageAuthor::Coordinator,
        task_id: None,
        run_id: None,
        revision: None,
        messages: vec!["m0".into()],
        redelivered: vec![],
        continuation_of: None,
        auto_continued_by: None,
        state: TurnState::Writing,
        native_turn_id: None,
        summary_only: false,
        last_activity_at_ms: None,
        context: None,
    };
    store.begin_turn(&turn).unwrap();
    assert!(store.begin_turn(&turn).is_err());
    store.update_turn("turn", TurnState::Running, None).unwrap();
    store
        .update_turn("turn", TurnState::Accepted, None)
        .unwrap();
    assert_eq!(store.turn("turn").unwrap().state, TurnState::Running);
    store
        .update_turn("turn", TurnState::Completed, None)
        .unwrap();
    store
        .update_turn("turn", TurnState::Accepted, None)
        .unwrap();
    assert_eq!(
        store.message("m0").unwrap().delivery,
        MessageDelivery::Processed
    );
    assert!(
        store
            .begin_tool("tool", &json!({"name":"x"}))
            .unwrap()
            .is_none()
    );
    store.finish_tool("tool", &json!({"result":1})).unwrap();
    assert_eq!(
        store.begin_tool("tool", &json!({"name":"x"})).unwrap(),
        Some(json!({"result":1}))
    );
    assert_eq!(
        store.begin_tool("tool", &json!({"name":"y"})),
        Err(CollaborationError::IdempotencyConflict)
    );
}

fn running(main: AgentRuntime, worker: AgentRuntime) -> (Fixture, Harness, ProjectController) {
    running_in(main, worker, ControlMode::Automatic)
}
/// A person decides native approvals only in Fine mode: Automatic mode
/// approves each native request itself (2026-10-25 user decision).
fn running_fine(main: AgentRuntime, worker: AgentRuntime) -> (Fixture, Harness, ProjectController) {
    running_in(main, worker, ControlMode::Fine)
}
fn running_in(
    main: AgentRuntime,
    worker: AgentRuntime,
    mode: ControlMode,
) -> (Fixture, Harness, ProjectController) {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(&mut owner, main, worker, mode);
    owner
        .send(
            "first-user",
            owner.state().unwrap().version,
            "do not replay this side effect",
        )
        .unwrap();
    tick(&mut owner, 3);
    (fixture, harness, owner)
}
/// Fine mode: the coordinator's dispatch waits for the user's approval.
fn dispatch_fine(owner: &mut ProjectController, harness: &Harness) -> String {
    let proposal = tool(
        owner,
        harness,
        "main",
        20,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    owner
        .approve(
            "approve-dispatch",
            proposal["approval_id"].as_str().unwrap(),
            true,
        )
        .unwrap();
    proposal["task_id"].as_str().unwrap().into()
}
fn dispatch(owner: &mut ProjectController, harness: &Harness) -> String {
    tool(
        owner,
        harness,
        "main",
        20,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    )["task_id"]
        .as_str()
        .unwrap()
        .into()
}
fn rejected_tool(
    owner: &mut ProjectController,
    harness: &Harness,
    instance: &str,
    id: i64,
    name: &str,
    args: Value,
) {
    let response=owner.bridge(&harness.token(instance),json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})).unwrap().unwrap();
    assert_eq!(response["result"]["isError"], true, "{response}");
}

#[test]
fn authorization_budget_and_configuration_locks_precede_external_effects() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    assert_eq!(
        owner.send("empty", 0, "text"),
        Err(CollaborationError::InvalidTransition)
    );
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .authorize("revoke", owner.state().unwrap().version, false, false, 1)
        .unwrap();
    assert_eq!(
        owner.send("blocked", owner.state().unwrap().version, "text"),
        Err(CollaborationError::AuthorizationRequired)
    );
    tick(&mut owner, 1);
    assert!(harness.0.lock().unwrap().is_empty());
    owner
        .authorize("one-turn", owner.state().unwrap().version, true, true, 1)
        .unwrap();
    owner
        .send("send", owner.state().unwrap().version, "one turn only")
        .unwrap();
    tick(&mut owner, 3);
    rejected_tool(
        &mut owner,
        &harness,
        "main",
        10,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    assert!(
        owner
            .application
            .task_page(None, 256)
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(
        owner.select_coordinator(
            "swap",
            owner.state().unwrap().version,
            "worker",
            vec![],
            ControlMode::Automatic
        ),
        Err(CollaborationError::CoordinatorLocked)
    );
    // The native source of a coordinator with a registered session stays
    // fixed; a model edit keeps the session and leaves a pending restart.
    let mut main = owner.state().unwrap().instances.remove("main").unwrap();
    main.profile = Some(json!({"synthetic_profile":"other source"}));
    assert_eq!(
        owner.put_instance("edit-main", 1, main.clone()),
        Err(CollaborationError::CoordinatorLocked)
    );
    main.profile = None;
    main.runtime = AgentRuntime::Claude;
    assert_eq!(
        owner.put_instance("edit-main-runtime", 1, main.clone()),
        Err(CollaborationError::CoordinatorLocked)
    );
    main.runtime = AgentRuntime::Codex;
    main.model = Some("next-synthetic-model".into());
    owner.put_instance("edit-main-model", 1, main).unwrap();
    let pending = owner.instance_restarts().unwrap();
    assert_eq!(pending.len(), 1);
    let pending = pending[0].pending.as_ref().unwrap();
    assert!(pending.restartable && pending.turn_active);
    assert_eq!(pending.categories, ["model"]);
    owner
        .send(
            "next",
            owner.state().unwrap().version,
            "queued until budget increased",
        )
        .unwrap();
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    assert_eq!(harness.peer("main").lock().unwrap().turns.len(), 1);
    // Zero max_turns represents unlimited turns (user opts into limits on demand).
    owner
        .authorize(
            "unlimited-budget",
            owner.state().unwrap().version,
            true,
            true,
            0,
        )
        .unwrap();
    assert!(!owner.state().unwrap().authorization.turns_exhausted());
    owner
        .authorize("second-turn", owner.state().unwrap().version, true, true, 2)
        .unwrap();
    tick(&mut owner, 2);
    assert_eq!(harness.peer("main").lock().unwrap().turns.len(), 2);
    owner.shutdown().unwrap();
}

#[test]
fn abnormal_recovery_keeps_exact_identity_and_never_replays_old_input() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let session = owner
        .state()
        .unwrap()
        .coordinator
        .unwrap()
        .session_id
        .unwrap();
    let original = owner
        .application
        .session(&session)
        .unwrap()
        .native_session_id
        .unwrap();
    assert!(owner.recovery().unwrap().is_none());
    assert_eq!(
        owner.recover("live", owner.state().unwrap().version, &session, true, true),
        Err(CollaborationError::InvalidTransition)
    );
    // Mid-turn process exit without TurnEnded leaves the turn in Reconcile for explicit recovery.
    harness
        .peer("main")
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }));
    tick(&mut owner, 2);
    let recovery = owner.recovery().unwrap().unwrap();
    assert_eq!(recovery.session_id, session);
    assert!(recovery.available);
    assert_eq!(
        owner.conversation.message("first-user").unwrap().delivery,
        MessageDelivery::Reconcile
    );
    let version = owner.state().unwrap().version;
    assert_eq!(
        owner.recover("not-checked", version, &session, true, false),
        Err(CollaborationError::InvalidInput)
    );
    assert_eq!(
        owner.recover("stale", version - 1, &session, true, true),
        Err(CollaborationError::VersionConflict)
    );
    owner
        .recover("recover", version, &session, true, true)
        .unwrap();
    owner
        .recover("recover", version, &session, true, true)
        .unwrap();
    assert!(owner.recovery().unwrap().is_none());
    assert!(owner.conversation.active_turns().unwrap().is_empty());
    owner
        .send(
            "after-recovery",
            owner.state().unwrap().version,
            "Continue after side-effect check",
        )
        .unwrap();
    tick(&mut owner, 3);
    let peer = harness.peer("main");
    let peer = peer.lock().unwrap();
    assert_eq!(peer.context.as_ref().unwrap().session_id, session);
    assert_eq!(
        peer.context.as_ref().unwrap().resume_native.as_deref(),
        Some(original.as_str())
    );
    assert_eq!(peer.turns.len(), 1);
    assert!(!peer.turns[0].1.contains("do not replay this side effect"));
    assert!(peer.turns[0].1.contains("Continue after side-effect check"));
    drop(peer);
    owner
        .recover("recover", version, &session, true, true)
        .unwrap();
    assert_eq!(
        owner.application.session(&session).unwrap().attempts.len(),
        2
    );
    assert_eq!(
        owner.conversation.message("first-user").unwrap().delivery,
        MessageDelivery::Reconcile
    );
    owner.shutdown().unwrap();
}

#[test]
fn normally_closed_coordinator_needs_project_resume_but_not_session_recovery() {
    let (fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let session = owner
        .state()
        .unwrap()
        .coordinator
        .unwrap()
        .session_id
        .unwrap();
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    owner
        .control(
            "pause-before-close",
            owner.state().unwrap().version,
            "pause",
        )
        .unwrap();
    owner.shutdown().unwrap();
    drop(owner);
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    assert!(owner.recovery().unwrap().is_none());
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    owner
        .send(
            "after-restart",
            owner.state().unwrap().version,
            "next normal message",
        )
        .unwrap();
    tick(&mut owner, 3);
    assert!(harness.0.lock().unwrap().is_empty());
    assert_eq!(
        owner
            .conversation
            .message("after-restart")
            .unwrap()
            .delivery,
        MessageDelivery::Queued
    );
    owner
        .control(
            "resume-reopened-project",
            owner.state().unwrap().version,
            "resume",
        )
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(
        harness
            .peer("main")
            .lock()
            .unwrap()
            .context
            .as_ref()
            .unwrap()
            .session_id,
        session
    );
    assert_eq!(
        owner.application.session(&session).unwrap().attempts.len(),
        2
    );
    owner.shutdown().unwrap();
}

fn starting_coordinator() -> (Fixture, Harness, ProjectController) {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .send(
            "first-user",
            owner.state().unwrap().version,
            "first queued input",
        )
        .unwrap();
    tick(&mut owner, 1);
    (fixture, harness, owner)
}

#[test]
fn uninitialized_coordinator_retries_only_on_explicit_idempotent_resume() {
    let (_fixture, harness, mut owner) = starting_coordinator();
    let old_peer = harness.peer("main");
    let old_session = old_peer
        .lock()
        .unwrap()
        .context
        .as_ref()
        .unwrap()
        .session_id
        .clone();
    old_peer.lock().unwrap().events = VecDeque::from([ChannelEvent::ProcessExited(ProcessExit {
        success: false,
        code: Some(1),
    })]);
    owner
        .record_problem("startup failed before initialization")
        .unwrap();
    owner.tick().unwrap();
    tick(&mut owner, 3);
    assert_eq!(harness.0.lock().unwrap().len(), 1);
    assert_eq!(owner.state().unwrap().authorization.used_turns, 0);
    assert_eq!(
        owner.conversation.message("first-user").unwrap().delivery,
        MessageDelivery::Queued
    );
    let original = owner.application.session(&old_session).unwrap();
    assert!(original.native_session_id.is_none());
    assert_eq!(
        original.current_attempt().state,
        prismlab_application::SessionAttemptState::Closed
    );
    assert_eq!(original.attempts.len(), 1);
    assert!(owner.recovery_items().unwrap().is_empty());

    let version = owner.state().unwrap().version;
    owner.control("retry-startup", version, "resume").unwrap();
    owner.control("retry-startup", version, "resume").unwrap();
    assert!(
        owner
            .state()
            .unwrap()
            .coordinator
            .unwrap()
            .session_id
            .is_none()
    );
    tick(&mut owner, 3);
    let new_peer = harness.peer("main");
    let peer = new_peer.lock().unwrap();
    let context = peer.context.as_ref().unwrap();
    let new_session = context.session_id.clone();
    assert_ne!(new_session, old_session);
    assert_eq!(context.instance.instance_id, "main");
    assert_eq!(context.resume_native, None);
    assert_eq!(peer.turns.len(), 1);
    assert!(peer.turns[0].1.contains("first queued input"));
    drop(peer);
    assert!(old_peer.lock().unwrap().turns.is_empty());
    assert_eq!(
        owner.conversation.message("first-user").unwrap().delivery,
        MessageDelivery::Accepted
    );
    assert_eq!(owner.application.session(&old_session).unwrap(), original);
    owner.control("retry-startup", version, "resume").unwrap();
    tick(&mut owner, 2);
    assert_eq!(harness.0.lock().unwrap().len(), 2);
    assert_eq!(harness.peer("main").lock().unwrap().turns.len(), 1);
    assert_eq!(
        owner
            .state()
            .unwrap()
            .coordinator
            .unwrap()
            .session_id
            .as_deref(),
        Some(new_session.as_str())
    );
    owner.shutdown().unwrap();
}

#[test]
fn uninitialized_retry_never_replaces_a_confirmed_native_session() {
    let (_fixture, harness, mut owner) = starting_coordinator();
    let peer = harness.peer("main");
    let session = peer
        .lock()
        .unwrap()
        .context
        .as_ref()
        .unwrap()
        .session_id
        .clone();
    peer.lock().unwrap().events = VecDeque::from([
        ChannelEvent::Ready {
            native_session: NativeSessionId::new("confirmed-before-input").unwrap(),
            resumed: false,
        },
        ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }),
    ]);
    owner
        .control(
            "pause-before-close",
            owner.state().unwrap().version,
            "pause",
        )
        .unwrap();
    tick(&mut owner, 1);
    assert_eq!(owner.state().unwrap().authorization.used_turns, 0);
    owner
        .control("resume-confirmed", owner.state().unwrap().version, "resume")
        .unwrap();
    assert_eq!(
        owner
            .state()
            .unwrap()
            .coordinator
            .unwrap()
            .session_id
            .as_deref(),
        Some(session.as_str())
    );
    tick(&mut owner, 3);
    let resumed_peer = harness.peer("main");
    let peer = resumed_peer.lock().unwrap();
    assert_eq!(peer.context.as_ref().unwrap().session_id, session);
    assert_eq!(
        peer.context.as_ref().unwrap().resume_native.as_deref(),
        Some("confirmed-before-input")
    );
    drop(peer);
    assert_eq!(
        owner.application.session(&session).unwrap().attempts.len(),
        2
    );
    owner.shutdown().unwrap();
}

#[test]
fn uninitialized_retry_requires_zero_user_turns_and_confirmed_process_closure() {
    for sent_input in [false, true] {
        let (_fixture, harness, mut owner) = starting_coordinator();
        let peer = harness.peer("main");
        let session = peer
            .lock()
            .unwrap()
            .context
            .as_ref()
            .unwrap()
            .session_id
            .clone();
        peer.lock().unwrap().events.clear();
        if sent_input {
            peer.lock()
                .unwrap()
                .events
                .push_back(ChannelEvent::InputReady);
            tick(&mut owner, 1);
            assert_eq!(owner.state().unwrap().authorization.used_turns, 1);
            owner.shutdown().unwrap();
            assert_eq!(
                owner.conversation.message("first-user").unwrap().delivery,
                MessageDelivery::Reconcile
            );
        }
        owner
            .control(
                "resume-ineligible",
                owner.state().unwrap().version,
                "resume",
            )
            .unwrap();
        assert_eq!(
            owner
                .state()
                .unwrap()
                .coordinator
                .unwrap()
                .session_id
                .as_deref(),
            Some(session.as_str())
        );
        assert_eq!(harness.0.lock().unwrap().len(), 1);
        assert!(
            owner
                .application
                .session(&session)
                .unwrap()
                .native_session_id
                .is_none()
        );
        if sent_input {
            assert_eq!(owner.tick(), Ok(()));
            assert_eq!(
                owner.conversation.message("first-user").unwrap().delivery,
                MessageDelivery::Reconcile
            );
        } else {
            tick(&mut owner, 2);
            assert_eq!(
                owner.conversation.message("first-user").unwrap().delivery,
                MessageDelivery::Queued
            );
        }
        assert_eq!(harness.0.lock().unwrap().len(), 1);
        owner.shutdown().unwrap();
    }
}

#[test]
fn task_pause_reaches_native_interrupt_and_keeps_real_receipts() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let task = dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let mut worker = owner.state().unwrap().instances.remove("worker").unwrap();
    worker.runtime = AgentRuntime::Codex;
    assert_eq!(
        owner.put_instance("edit-active-worker", 1, worker),
        Err(CollaborationError::WorkerInstanceBusy)
    );
    let id = TaskId::new(&task).unwrap();
    let version = owner.application.task(&id).unwrap().version;
    owner
        .application
        .execute(
            "user-token",
            prismlab_application::CommandRequest {
                id: "pause-task".into(),
                task_id: id.clone(),
                expected_version: Some(version),
                command: prismlab_application::Command::Pause {
                    reason: "inspect".into(),
                },
            },
        )
        .unwrap();
    tick(&mut owner, 2);
    let confirmed = owner
        .application
        .outbox_page(DeliveryState::Confirmed, None, 256)
        .unwrap()
        .items;
    assert!(
        confirmed
            .iter()
            .any(|record| record.message.kind == prismlab_application::MessageKind::Stop)
    );
    assert_eq!(
        owner.application.task(&id).unwrap().task.control(),
        prismlab_domain::TaskControl::Paused
    );
    assert!(harness.0.lock().unwrap().values().any(|peer| {
        let peer = peer.lock().unwrap();
        peer.context.as_ref().unwrap().instance.instance_id == "worker" && peer.closed
    }));
    assert_eq!(
        owner.application.task(&id).unwrap().task.runs()[0].exit,
        Some(prismlab_domain::RunExit::Interrupted),
        "a native interruption cannot become a successful Run on clean process exit"
    );
    owner.shutdown().unwrap();
}

#[test]
fn early_submission_is_durably_reconciled_when_native_start_arrives() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let task = dispatch(&mut owner, &harness);
    tick(&mut owner, 2);
    let peer = harness.peer("worker");
    let events = std::mem::take(&mut peer.lock().unwrap().events);
    let submitted = tool(
        &mut owner,
        &harness,
        "worker",
        1,
        "lab_submit",
        json!({"adopted_revision":1,"summary":"early result","artifacts":["result"],"checks":["check"],"remaining_work":[]}),
    );
    assert_eq!(submitted["applied"], false);
    assert!(
        !owner
            .application
            .pending_fact_page(None, 256)
            .unwrap()
            .items
            .is_empty()
    );
    peer.lock().unwrap().events.extend(events);
    tick(&mut owner, 3);
    assert!(
        owner
            .application
            .pending_fact_page(None, 256)
            .unwrap()
            .items
            .is_empty()
    );
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(task).unwrap())
            .unwrap()
            .task
            .submissions()
            .len(),
        1
    );
    assert!(owner.application.pending_fact_page(None, 0).is_err());
    assert!(owner.application.pending_fact_page(Some(""), 1).is_err());
    owner.shutdown().unwrap();
}

#[test]
fn native_activity_updates_one_scoped_record_and_retains_only_safe_projection() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let task = dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let peer = harness.peer("worker");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    let before = owner.conversation.feed_rev().unwrap();
    peer.lock().unwrap().events.extend([
        ChannelEvent::ToolObserved {
            turn_key: turn.clone(), item_id: "native-command".into(), name: "commandExecution".into(), completed: false,
            payload: json!({"type":"commandExecution","command":"cargo test","cwd":"D:/work","status":"inProgress","environment":{"PRIVATE":"not-persisted"}}),
            duration_ms: None,
        },
        ChannelEvent::ToolOutput {
            turn_key: turn.clone(), item_id: "native-command".into(), name: "commandExecution".into(), text: "first\n".into(), delta: true,
        },
        ChannelEvent::ToolOutput {
            turn_key: turn.clone(), item_id: "native-command".into(), name: "commandExecution".into(), text: "second\n".into(), delta: true,
        },
        ChannelEvent::ToolOutput {
            turn_key: turn.clone(), item_id: "native-command".into(), name: "commandExecution".into(), text: "third, unfinished".into(), delta: true,
        },
    ]);
    tick(&mut owner, 1);
    // One content write for all four events, then one coalesced turn-clock write.
    assert_eq!(owner.conversation.feed_rev().unwrap(), before + 2);
    let id = format!("act:{turn}:native-command");
    let started = owner.conversation.activity(&id).unwrap();
    assert_eq!(started.task_id.as_deref(), Some(task.as_str()));
    assert!(started.run_id.is_some() && started.revision == Some(1));
    assert_eq!(started.instance_id, "worker");
    assert_eq!(started.role, MessageAuthor::Executor);
    assert_eq!(started.turn_id, turn);
    assert_eq!(started.status, ActivityStatus::Started);
    let output = started.output.clone().unwrap();
    assert_eq!(output.head, "first\nsecond\n");
    assert_eq!(output.held_bytes, 17);
    assert!(
        !serde_json::to_string(&started)
            .unwrap()
            .contains("not-persisted")
    );
    // Tool facts are structured activities, never chat messages.
    assert!(
        owner
            .conversation
            .messages(None, None, 256)
            .unwrap()
            .items
            .iter()
            .all(|m| m.kind != MessageKind::Tool && !m.id.contains("native-command"))
    );
    peer.lock().unwrap().events.extend([
        ChannelEvent::ToolObserved {
            turn_key: turn.clone(), item_id: "native-command".into(), name: "commandExecution".into(), completed: true,
            payload: json!({"type":"commandExecution","command":"cargo test","cwd":"D:/work","status":"failed","exitCode":3,"aggregatedOutput":"native failure detail\nAPI_KEY=do-not-save"}),
            duration_ms: Some(7),
        },
        ChannelEvent::ToolOutput {
            turn_key: turn.clone(), item_id: "native-command".into(), name: "commandExecution".into(), text: "late duplicate\n".into(), delta: true,
        },
        ChannelEvent::ToolObserved {
            turn_key: turn.clone(), item_id: "native-mcp".into(), name: "mcpToolCall".into(), completed: true,
            payload: json!({"type":"mcpToolCall","server":"prismlab","tool":"lab_submit","arguments":{"adopted_revision":1,"summary":"ready"},"status":"failed","error":{"message":"user rejected MCP tool call"},"_meta":{"credential":"not-persisted"}}),
            duration_ms: None,
        },
    ]);
    tick(&mut owner, 1);
    let completed = owner.conversation.activity(&id).unwrap();
    assert_eq!(started.order, completed.order);
    assert!(completed.rev > started.rev);
    assert_eq!(completed.status, ActivityStatus::Failed);
    assert_eq!(completed.exit_code, Some(3));
    assert_eq!(completed.cwd.as_deref(), Some("D:/work"));
    assert_eq!(completed.duration(), Some((7, DurationSource::Native)));
    let text = serde_json::to_string(&completed).unwrap();
    assert!(text.contains("native failure detail"));
    assert!(
        !text.contains("first") && !text.contains("late duplicate") && !text.contains("unfinished")
    );
    let mcp = owner
        .conversation
        .activity(&format!("act:{turn}:native-mcp"))
        .unwrap();
    assert_eq!(
        (mcp.kind, mcp.status),
        (ActivityKind::LabTool, ActivityStatus::Failed)
    );
    assert!(
        mcp.output
            .unwrap()
            .head
            .contains("user rejected MCP tool call")
    );
    let run = owner
        .conversation
        .feed(&FeedQuery {
            scope: FeedScope::Run {
                task_id: task.clone(),
                run_id: completed.run_id.clone().unwrap(),
            },
            cursor: FeedCursor::Latest,
            limit: 500,
        })
        .unwrap();
    assert_eq!(
        run.activities
            .iter()
            .map(|a| a.id.as_str())
            .collect::<Vec<_>>(),
        [id.as_str(), &format!("act:{turn}:native-mcp")]
    );
    for page in [
        &run,
        &owner
            .conversation
            .feed(&FeedQuery {
                scope: FeedScope::Main,
                cursor: FeedCursor::Since(0),
                limit: 500,
            })
            .unwrap(),
    ] {
        for item in &page.activities {
            let text = serde_json::to_string(item).unwrap();
            assert!(!text.contains("do-not-save") && !text.contains("not-persisted"));
        }
    }
    let main = owner
        .conversation
        .feed(&FeedQuery {
            scope: FeedScope::Main,
            cursor: FeedCursor::Latest,
            limit: 500,
        })
        .unwrap();
    assert!(
        main.activities
            .iter()
            .all(|a| a.role == MessageAuthor::Coordinator)
    );
    let card = main.runs.iter().find(|r| r.task_id == task).unwrap();
    assert_eq!(card.instance_id, "worker");
    assert_eq!(
        card.latest_activity.as_ref().unwrap().id,
        format!("act:{turn}:native-mcp")
    );
    // The turn ends with no further native frame for a started item.
    peer.lock().unwrap().events.extend([
        ChannelEvent::ToolObserved {
            turn_key: turn.clone(),
            item_id: "never-finished".into(),
            name: "Bash".into(),
            completed: false,
            payload: json!({"type":"tool_use","input":{"command":"sleep 99"}}),
            duration_ms: None,
        },
        ChannelEvent::TurnEnded {
            turn_key: turn.clone(),
            outcome: ChannelTurnOutcome::Completed,
            usage: None,
        },
    ]);
    tick(&mut owner, 1);
    let open = format!("act:{turn}:never-finished");
    assert_eq!(
        owner.conversation.activity(&open).unwrap().status,
        ActivityStatus::Unresolved
    );
    assert_eq!(
        owner.conversation.activity(&id).unwrap().status,
        ActivityStatus::Failed
    );
    let ended = owner
        .conversation
        .feed(&FeedQuery {
            scope: FeedScope::Run {
                task_id: task.clone(),
                run_id: completed.run_id.clone().unwrap(),
            },
            cursor: FeedCursor::Since(completed.rev),
            limit: 500,
        })
        .unwrap();
    let ended_turn = ended.turns.iter().find(|t| t.turn.id == turn).unwrap();
    assert_eq!(ended_turn.turn.state, TurnState::Completed);
    assert!(ended_turn.ended_at_ms.is_some());
    // Late frames reload the stored item: a final snapshot can still settle
    // an unresolved item, and a final item never changes again.
    peer.lock().unwrap().events.extend([
        ChannelEvent::ToolObserved {
            turn_key: turn.clone(),
            item_id: "never-finished".into(),
            name: "Bash".into(),
            completed: true,
            payload: json!({"type":"tool_result","content":"slept","is_error":false}),
            duration_ms: None,
        },
        ChannelEvent::ToolOutput {
            turn_key: turn.clone(),
            item_id: "native-command".into(),
            name: "commandExecution".into(),
            text: "after the end\n".into(),
            delta: true,
        },
    ]);
    let settled_rev = owner.conversation.feed_rev().unwrap();
    tick(&mut owner, 1);
    let settled = owner.conversation.activity(&open).unwrap();
    assert_eq!(settled.status, ActivityStatus::Completed);
    assert_eq!(settled.input[0].value.as_deref(), Some("sleep 99"));
    assert_eq!(owner.conversation.activity(&id).unwrap(), completed);
    assert_eq!(settled.rev, settled_rev + 1);
    // Only a changed millisecond adds the one turn-clock revision.
    assert!(owner.conversation.feed_rev().unwrap() <= settled.rev + 1);
    assert!(
        owner
            .application
            .task(&TaskId::new(task).unwrap())
            .unwrap()
            .task
            .submissions()
            .is_empty()
    );
    owner.shutdown().unwrap();
}

#[test]
fn acp_tool_facts_become_scoped_activities_without_raw_secrets() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns.last().unwrap().0.clone();
    let observed =
        |item: &str, name: &str, completed: bool, payload: Value| ChannelEvent::ToolObserved {
            turn_key: turn.clone(),
            item_id: item.into(),
            name: name.into(),
            completed,
            payload,
            duration_ms: None,
        };
    let input =
        json!({"command":"cargo test","cwd":"D:/work","env":{"API_TOKEN":"acp-not-persisted"}});
    let plan = |status: &str| json!({"type":"acp_plan","entries":[{"content":"Run tests","priority":"high","status":status}]});
    peer.lock().unwrap().events.extend([
        observed(
            "acp-cmd",
            "execute",
            false,
            json!({"type":"acp_tool_call","kind":"execute","title":"Run tests","status":"pending","rawInput":input}),
        ),
        ChannelEvent::ToolOutput {
            turn_key: turn.clone(),
            item_id: "acp-cmd".into(),
            name: "execute".into(),
            text: "running\nAPI_KEY=acp-not-persisted\n".into(),
            delta: false,
        },
        observed(
            "acp-cmd",
            "execute",
            true,
            json!({"type":"acp_tool_call","kind":"execute","title":"Run tests","status":"failed",
                "rawInput":input,"rawOutput":{"stderr":"acp-not-persisted"},
                "content":[{"type":"content","content":{"type":"text","text":"1 test failed"}}]}),
        ),
        observed(
            "acp-edit",
            "edit",
            true,
            json!({"type":"acp_tool_call","kind":"edit","title":"Edit","status":"completed",
                "content":[
                    {"type":"diff","path":"D:/work/src/lib.rs","oldText":"a\n","newText":"b\n"},
                    {"type":"diff","path":"D:/work/.env","oldText":"A=1\n","newText":"TOKEN=acp-not-persisted\n"}
                ]}),
        ),
        observed("acp-plan", "plan", false, plan("in_progress")),
        observed("acp-plan", "plan", true, plan("completed")),
    ]);
    tick(&mut owner, 1);
    let activity = |item: &str| {
        owner
            .conversation
            .activity(&format!("act:{turn}:{item}"))
            .unwrap()
    };
    let command = activity("acp-cmd");
    assert_eq!(
        (command.kind, command.status, command.tool_name.as_str()),
        (ActivityKind::Command, ActivityStatus::Failed, "execute")
    );
    assert_eq!(command.summary, "cargo test");
    assert_eq!(command.cwd.as_deref(), Some("D:/work"));
    assert!(
        command
            .input
            .iter()
            .any(|field| field.label == "env" && field.hidden && field.value.is_none())
    );
    assert_eq!(command.output.clone().unwrap().head, "1 test failed");
    let edit = activity("acp-edit");
    assert_eq!(
        (edit.kind, edit.status),
        (ActivityKind::FileChange, ActivityStatus::Completed)
    );
    assert!(edit.flags.private_file);
    assert_eq!(
        edit.files
            .iter()
            .map(|file| (file.path.as_deref(), file.hidden, file.detail_id.as_deref()))
            .collect::<Vec<_>>(),
        [
            (Some("D:/work/src/lib.rs"), false, Some("d1")),
            (Some("D:/work/.env"), true, None)
        ]
    );
    let diff = owner
        .conversation
        .activity_detail(&edit.id, "d1")
        .unwrap()
        .text;
    assert!(diff.contains("-a\n+b\n") && !diff.contains("acp-not-persisted"));
    let plan = activity("acp-plan");
    assert_eq!(
        (plan.kind, plan.status),
        (ActivityKind::Plan, ActivityStatus::Completed)
    );
    assert_eq!(plan.plan.unwrap()[0].status, PlanStepStatus::Completed);
    for record in [&command, &edit] {
        assert!(
            !serde_json::to_string(record)
                .unwrap()
                .contains("acp-not-persisted")
        );
    }
    // Tool facts are structured activities, never chat messages.
    assert!(
        owner
            .conversation
            .messages(None, None, 256)
            .unwrap()
            .items
            .iter()
            .all(|m| m.kind != MessageKind::Tool && !m.id.contains("acp-"))
    );
    owner.shutdown().unwrap();
}

#[test]
fn a_failed_display_write_stops_its_channel_once_and_is_not_retried() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock().unwrap().events.extend([
        ChannelEvent::AssistantText {
            turn_key: turn.clone(),
            message_id: "huge".into(),
            text: "x".repeat(1024 * 1024 + 1),
            delta: false,
        },
        ChannelEvent::ToolObserved {
            turn_key: turn.clone(),
            item_id: "kept".into(),
            name: "Read".into(),
            completed: false,
            payload: json!({"type":"tool_use","input":{"file_path":"README.md"}}),
            duration_ms: None,
        },
    ]);
    assert_eq!(owner.tick(), Err(CollaborationError::InvalidInput));
    // The failed record is dropped; the next record still reaches storage.
    owner.tick().unwrap();
    assert_eq!(
        owner.conversation.message(&format!("{turn}:huge")),
        Err(CollaborationError::NotFound)
    );
    assert_eq!(
        owner
            .conversation
            .activity(&format!("act:{turn}:kept"))
            .unwrap()
            .status,
        ActivityStatus::Started
    );
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::AssistantText {
            turn_key: turn.clone(),
            message_id: "after".into(),
            text: "not read from a failed channel".into(),
            delta: false,
        });
    owner.tick().unwrap();
    assert_eq!(
        owner.conversation.message(&format!("{turn}:after")),
        Err(CollaborationError::NotFound)
    );
    owner.shutdown().unwrap();
}

#[test]
fn native_text_tools_permissions_and_snapshots_are_observed_without_raw_payloads() {
    let (_fixture, harness, mut owner) = running_fine(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock().unwrap().events.extend([
        ChannelEvent::AssistantText {
            turn_key: turn.clone(),
            message_id: "text".into(),
            text: "a".into(),
            delta: true,
        },
        ChannelEvent::AssistantText {
            turn_key: turn.clone(),
            message_id: "text".into(),
            text: "b".into(),
            delta: true,
        },
        ChannelEvent::AssistantText {
            turn_key: turn.clone(),
            message_id: "text".into(),
            text: "final snapshot".into(),
            delta: false,
        },
        ChannelEvent::ToolObserved {
            turn_key: turn.clone(),
            item_id: "tool".into(),
            name: "read_file".into(),
            completed: false,
            payload: json!({"credential":"secret-raw"}),
            duration_ms: None,
        },
        ChannelEvent::ToolObserved {
            turn_key: turn.clone(),
            item_id: "tool".into(),
            name: "read_file".into(),
            completed: true,
            payload: json!({"credential":"secret-raw"}),
            duration_ms: None,
        },
        ChannelEvent::PermissionRequested {
            turn_key: turn.clone(),
            request_id: "p".into(),
            tool_item_id: None,
            kind: "shell".into(),
            payload: json!({"credential":"secret-raw"}),
        },
        ChannelEvent::Diagnostic {
            code: "native_diagnostic",
        },
    ]);
    tick(&mut owner, 1);
    let messages = owner.conversation.messages(None, None, 256).unwrap().items;
    assert!(
        messages
            .iter()
            .any(|message| message.text == "final snapshot")
    );
    let tool = owner
        .conversation
        .activity(&format!("act:{turn}:tool"))
        .unwrap();
    assert_eq!(
        (tool.kind, tool.status),
        (ActivityKind::Read, ActivityStatus::Completed)
    );
    assert!(tool.flags.unsupported_shape && tool.input.is_empty() && tool.output.is_none());
    assert!(!serde_json::to_string(&tool).unwrap().contains("secret-raw"));
    assert_eq!(
        messages
            .iter()
            .filter(|message| message.id == format!("{turn}:text"))
            .count(),
        1
    );
    assert!(
        messages
            .iter()
            .all(|message| !message.text.contains("secret-raw"))
    );
    let permission = format!("{turn}:p");
    owner.approve("permission", &permission, false).unwrap();
    assert_eq!(
        peer.lock().unwrap().permissions,
        vec![("p".into(), ChannelPermissionDecision::Deny)]
    );
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::PermissionResolved {
            turn_key: turn,
            request_id: "p".into(),
        });
    tick(&mut owner, 1);
    assert_eq!(
        owner.approve("too-late", &permission, true),
        Err(CollaborationError::InvalidTransition)
    );
    assert!(
        !serde_json::to_string(&owner.state().unwrap())
            .unwrap()
            .contains("secret-raw")
    );
    owner.shutdown().unwrap();
}

#[test]
fn unsubmitted_worker_waits_without_new_turn_or_false_completion() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let task = dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let peer = harness.peer("worker");
    let used = owner.state().unwrap().authorization.used_turns;
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 10);
    assert_eq!(peer.lock().unwrap().turns.len(), 1);
    assert!(!peer.lock().unwrap().closed);
    assert_eq!(owner.state().unwrap().authorization.used_turns, used);
    assert!(
        owner
            .conversation
            .messages(None, None, 256)
            .unwrap()
            .items
            .iter()
            .all(|message| !message.id.starts_with("submit-reminder-"))
    );
    let task = owner
        .application
        .task(&TaskId::new(task).unwrap())
        .unwrap()
        .task;
    assert!(task.submissions().is_empty());
    assert_ne!(task.status(), TaskStatus::Completed);
    assert!(task.runs()[0].exit.is_none());
    owner
        .control("stop-idle", owner.state().unwrap().version, "stop")
        .unwrap();
    assert!(peer.lock().unwrap().closed);
    owner.shutdown().unwrap();
}

#[test]
fn idle_unsubmitted_workers_still_close_on_task_pause_and_cancel() {
    for cancel in [false, true] {
        let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
        let task = dispatch(&mut owner, &harness);
        tick(&mut owner, 3);
        let peer = harness.peer("worker");
        harness.finish("worker", ChannelTurnOutcome::Completed);
        tick(&mut owner, 2);
        assert!(!peer.lock().unwrap().closed);
        let task_id = TaskId::new(task).unwrap();
        owner
            .application
            .execute(
                "user-token",
                prismlab_application::CommandRequest {
                    id: "control-idle".into(),
                    expected_version: Some(owner.application.task(&task_id).unwrap().version),
                    task_id,
                    command: if cancel {
                        prismlab_application::Command::Cancel {
                            reason: "cancel idle run".into(),
                        }
                    } else {
                        prismlab_application::Command::Pause {
                            reason: "pause idle run".into(),
                        }
                    },
                },
            )
            .unwrap();
        tick(&mut owner, 2);
        assert!(peer.lock().unwrap().closed);
        assert_eq!(peer.lock().unwrap().turns.len(), 1);
        owner.shutdown().unwrap();
    }
}

#[test]
fn database_aliases_unknown_schema_and_cross_project_state_are_rejected() {
    let fixture = Fixture::new();
    let source = fixture.root.join("outside.sqlite");
    std::fs::write(&source, "do not modify").unwrap();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let path = fixture.root.join(format!("private/linked-{suffix}.sqlite"));
        let linked = PathBuf::from(format!("{}{suffix}", path.display()));
        std::fs::hard_link(&source, &linked).unwrap();
        assert!(matches!(
            ConversationStore::open(&path, "p"),
            Err(CollaborationError::Forbidden)
        ));
        std::fs::remove_file(linked).unwrap();
    }
    assert_eq!(std::fs::read_to_string(&source).unwrap(), "do not modify");
    let path = fixture.root.join("private/chat.sqlite");
    drop(ConversationStore::open(&path, "p").unwrap());
    assert!(matches!(
        ConversationStore::open(&path, "other"),
        Err(CollaborationError::Forbidden)
    ));
    let other = fixture.root.join("private/other.sqlite");
    rusqlite::Connection::open(&other)
        .unwrap()
        .execute_batch("CREATE TABLE unrelated(x INTEGER);")
        .unwrap();
    assert!(matches!(
        ConversationStore::open(&other, "p"),
        Err(CollaborationError::CorruptStore)
    ));
    let registry = fixture.root.join("registry/projects.sqlite");
    std::fs::hard_link(&source, &registry).unwrap();
    assert!(matches!(
        ProjectRegistry::open(&fixture.root.join("registry")),
        Err(CollaborationError::Forbidden)
    ));
    std::fs::remove_file(registry).unwrap();
    assert!(ProjectRegistry::open(&PathBuf::from("relative")).is_err());
}

#[test]
fn catalog_registration_is_atomic_across_independent_connections() {
    let fixture = Fixture::new();
    drop(ProjectRegistry::open(&fixture.root.join("registry")).unwrap());
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let handles = (0..2)
        .map(|n| {
            let registry = fixture.root.join("registry");
            let work = fixture.root.join("work");
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let mut registry = ProjectRegistry::open(&registry).unwrap();
                barrier.wait();
                registry
                    .register(&format!("register-{n}"), &work, &format!("name-{n}"))
                    .unwrap()
            })
        })
        .collect::<Vec<_>>();
    let results = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(results[0], results[1]);
    let mut registry = ProjectRegistry::open(&fixture.root.join("registry")).unwrap();
    assert_eq!(registry.list().unwrap().len(), 1);
    for n in 0..2 {
        assert_eq!(
            registry
                .register(
                    &format!("register-{n}"),
                    &fixture.root.join("work"),
                    &format!("name-{n}")
                )
                .unwrap(),
            results[0]
        );
    }
}

#[test]
fn shutdown_drains_all_batches_and_never_closes_an_attempt_on_termination_error() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let session = peer
        .lock()
        .unwrap()
        .context
        .as_ref()
        .unwrap()
        .session_id
        .clone();
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock().unwrap().shutdown_reports.extend([
        ChannelShutdown {
            events: vec![
                ChannelEvent::AssistantText {
                    turn_key: turn.clone(),
                    message_id: "tail".into(),
                    text: "late buffered output".into(),
                    delta: false,
                },
                ChannelEvent::TurnEnded {
                    turn_key: turn,
                    outcome: ChannelTurnOutcome::Completed,
                    usage: None,
                },
            ],
            leader_exit: None,
            termination_error: None,
            wait_error: None,
            complete: false,
            timed_out: false,
            batch_limit_reached: true,
        },
        ChannelShutdown {
            events: vec![ChannelEvent::ProcessExited(ProcessExit {
                success: false,
                code: Some(1),
            })],
            leader_exit: Some(ProcessExit {
                success: false,
                code: Some(1),
            }),
            termination_error: Some(std::io::ErrorKind::PermissionDenied),
            wait_error: None,
            complete: false,
            timed_out: false,
            batch_limit_reached: false,
        },
    ]);
    assert_eq!(owner.shutdown(), Err(CollaborationError::InvalidTransition));
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    assert_ne!(
        owner
            .application
            .session(&session)
            .unwrap()
            .current_attempt()
            .state,
        prismlab_application::SessionAttemptState::Closed
    );
    assert!(
        owner
            .conversation
            .messages(None, None, 256)
            .unwrap()
            .items
            .iter()
            .any(|message| message.text == "late buffered output")
    );
    assert!(owner.recovery().unwrap().is_none());
    owner.shutdown().unwrap();
    assert_eq!(
        owner
            .application
            .session(&session)
            .unwrap()
            .current_attempt()
            .state,
        prismlab_application::SessionAttemptState::Closed
    );
}

#[test]
fn queued_dispatch_survives_clean_shutdown_or_crash_without_automatic_restart() {
    for graceful in [false, true] {
        let (fixture, harness, mut owner) = manual_repair_task();
        let receipt = owner
            .dispatch_task(
                "queued-before-exit",
                TaskDispatchRequest {
                    task_id: "repair-task".into(),
                    expected_version: 1,
                    revision: 1,
                    instance_id: "worker".into(),
                    reason: "authorized but not started".into(),
                },
            )
            .unwrap();
        owner
            .control("pause-before-exit", owner.state().unwrap().version, "pause")
            .unwrap();
        if graceful {
            owner.shutdown().unwrap();
        }
        drop(owner);
        let mut owner = fixture.owner(harness.clone());
        tick(&mut owner, 3);
        assert_eq!(owner.state().unwrap().control, LabControl::Paused);
        assert!(harness.0.lock().unwrap().is_empty());
        let task = owner
            .application
            .task(&TaskId::new("repair-task").unwrap())
            .unwrap()
            .task;
        assert_eq!(task.runs()[0].id.as_str(), receipt.run_id);
        assert!(!task.runs()[0].started);
        owner
            .control(
                "resume-after-exit",
                owner.state().unwrap().version,
                "resume",
            )
            .unwrap();
        tick(&mut owner, 3);
        assert_eq!(harness.0.lock().unwrap().len(), 1);
        assert!(
            owner
                .application
                .task(&TaskId::new("repair-task").unwrap())
                .unwrap()
                .task
                .runs()[0]
                .started
        );
        owner.shutdown().unwrap();
    }
}

#[test]
fn queued_user_input_is_not_consumed_by_shutdown_or_reopening() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Codex,
        ControlMode::Automatic,
    );
    owner
        .send(
            "waiting-input",
            owner.state().unwrap().version,
            "must wait for explicit resume",
        )
        .unwrap();
    assert_eq!(owner.conversation.exit_input_summary().unwrap().0, 1);
    owner
        .control(
            "pause-before-shutdown",
            owner.state().unwrap().version,
            "pause",
        )
        .unwrap();
    owner.shutdown().unwrap();
    tick(&mut owner, 3);
    assert!(harness.0.lock().unwrap().is_empty());
    drop(owner);
    let mut owner = fixture.owner(harness.clone());
    tick(&mut owner, 3);
    assert_eq!(
        owner
            .conversation
            .message("waiting-input")
            .unwrap()
            .delivery,
        MessageDelivery::Queued
    );
    assert_eq!(owner.state().unwrap().authorization.used_turns, 0);
    assert!(harness.0.lock().unwrap().is_empty());
    owner
        .control(
            "resume-pending-input",
            owner.state().unwrap().version,
            "resume",
        )
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(harness.peer("main").lock().unwrap().turns.len(), 1);
    assert_eq!(
        owner
            .conversation
            .message("waiting-input")
            .unwrap()
            .delivery,
        MessageDelivery::Accepted
    );
    owner.shutdown().unwrap();
}

#[test]
fn shutdown_fence_keeps_inflight_submission_feedback_without_dispatching_more_work() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let dispatched = tool(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    tick(&mut owner, 3);
    owner.pause_for_shutdown().unwrap();
    let denied = owner.bridge(&harness.token("main"), json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"lab_dispatch","arguments":{"instance_id":"worker","requirements":requirement()}}})).unwrap().unwrap();
    assert_eq!(denied["result"]["isError"], true);
    let submitted = tool(
        &mut owner,
        &harness,
        "worker",
        1,
        "lab_submit",
        json!({"adopted_revision":1,"summary":"last submission","artifacts":[],"checks":["saved before stop"],"remaining_work":[]}),
    );
    assert_eq!(submitted["applied"], true);
    owner.shutdown().unwrap();
    let task = owner
        .application
        .task(&TaskId::new(dispatched["task_id"].as_str().unwrap()).unwrap())
        .unwrap()
        .task;
    assert_eq!(task.submissions().len(), 1);
    assert_eq!(
        owner.application.task_page(None, 256).unwrap().items.len(),
        1
    );
    let feedback = owner.conversation.pending_for("main", None, 256).unwrap();
    assert!(
        feedback
            .iter()
            .any(|m| m.source_outbox.is_some() && m.text.contains("Submitted"))
    );
    assert!(
        owner
            .conversation
            .messages(None, None, 256)
            .unwrap()
            .items
            .iter()
            .any(|m| m.kind == MessageKind::Submission && m.text.contains("last submission"))
    );
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
}

#[test]
fn uncertain_write_pauses_and_requires_closed_process_plus_explicit_recovery() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Codex,
        ControlMode::Automatic,
    );
    owner
        .send(
            "uncertain",
            owner.state().unwrap().version,
            "input with unknown delivery",
        )
        .unwrap();
    tick(&mut owner, 2);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock().unwrap().events = VecDeque::from([ChannelEvent::WriteCompleted {
        write_id: 1,
        turn_key: Some(turn),
        outcome: WriteOutcome::NotWritten,
    }]);
    tick(&mut owner, 1);
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    assert_eq!(
        owner.conversation.message("uncertain").unwrap().delivery,
        MessageDelivery::Reconcile
    );
    assert!(owner.recovery().unwrap().is_none());
    owner
        .control("close-uncertain", owner.state().unwrap().version, "stop")
        .unwrap();
    let recovery = owner.recovery().unwrap().unwrap();
    assert!(recovery.available);
    owner
        .recover(
            "recover-uncertain",
            owner.state().unwrap().version,
            &recovery.session_id,
            true,
            true,
        )
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(
        owner.conversation.message("uncertain").unwrap().delivery,
        MessageDelivery::Reconcile
    );
    owner.shutdown().unwrap();
}

#[test]
fn target_run_queue_cannot_starve_another_role_of_the_same_instance() {
    let fixture = Fixture::new();
    let mut store =
        ConversationStore::open(&fixture.root.join("private/many.sqlite"), "project").unwrap();
    for n in 0..270 {
        store
            .append(ChatMessage {
                id: format!("queued-{n}"),
                sequence: 0,
                author: MessageAuthor::Lab,
                instance_id: None,
                task_id: None,
                run_id: None,
                kind: MessageKind::Text,
                text: "worker input".into(),
                delivery: MessageDelivery::Queued,
                turn_id: None,
                recipient: Some("same".into()),
                source_outbox: None,
                target_run: Some("worker-run".into()),
            })
            .unwrap();
    }
    let main = ChatMessage {
        id: "main-input".into(),
        sequence: 0,
        author: MessageAuthor::User,
        instance_id: None,
        task_id: None,
        run_id: None,
        kind: MessageKind::Text,
        text: "coordinator input".into(),
        delivery: MessageDelivery::Queued,
        turn_id: None,
        recipient: Some("same".into()),
        source_outbox: None,
        target_run: None,
    };
    store.append(main.clone()).unwrap();
    assert_eq!(
        store.pending_for("same", None, 1).unwrap()[0].id,
        "main-input"
    );
    assert_eq!(
        store.pending_for("same", Some("worker-run"), 1).unwrap()[0].id,
        "queued-0"
    );
    assert!(store.pending_for("same", None, 0).is_err());
    assert!(store.pending("same", 0).is_err());
    assert!(store.messages(Some(u64::MAX), None, 1).is_err());
    assert_eq!(store.message("missing"), Err(CollaborationError::NotFound));
    let mut conflict = main;
    conflict.text = "changed".into();
    assert_eq!(
        store.append(conflict),
        Err(CollaborationError::IdempotencyConflict)
    );
    assert_eq!(
        store.finish_tool("missing", &json!({})),
        Err(CollaborationError::NotFound)
    );
    store.begin_tool("pending", &json!({"call":1})).unwrap();
    store.finish_tool("pending", &json!({"value":1})).unwrap();
    assert_eq!(
        store.finish_tool("pending", &json!({"value":2})),
        Err(CollaborationError::IdempotencyConflict)
    );
    assert_eq!(
        store.decide("stale", Some(9), &json!({}), |_| Ok(())),
        Err(CollaborationError::VersionConflict)
    );
}

#[test]
fn native_approvals_bind_the_live_task_revision_and_show_safe_action_details() {
    for action in ["pause", "cancel", "revise"] {
        let (_fixture, harness, mut owner) =
            running_fine(AgentRuntime::Codex, AgentRuntime::Claude);
        let task = dispatch_fine(&mut owner, &harness);
        tick(&mut owner, 3);
        let peer = harness.peer("worker");
        let turn = peer.lock().unwrap().turns[0].0.clone();
        peer.lock().unwrap().events.extend([
            ChannelEvent::PermissionRequested {turn_key:turn.clone(),request_id:"first".into(),tool_item_id:None,kind:"Bash".into(),payload:json!({"command":"echo first","cwd":"/workspace"})},
            ChannelEvent::PermissionRequested {turn_key:turn.clone(),request_id:"second".into(),tool_item_id:None,kind:"Bash".into(),payload:json!({"command":"echo second","cwd":"/workspace"})},
            ChannelEvent::PermissionRequested {turn_key:turn.clone(),request_id:"secret".into(),tool_item_id:None,kind:"Bash".into(),payload:json!({"command":"echo secret-value","env":{"API_TOKEN":"never-show-this"}})},
        ]);
        tick(&mut owner, 1);
        let state = owner.state().unwrap();
        let first = format!("{turn}:first");
        let second = format!("{turn}:second");
        let secret = format!("{turn}:secret");
        assert!(state.approvals[&first].summary.contains("echo first"));
        assert!(state.approvals[&second].summary.contains("echo second"));
        assert_ne!(
            state.approvals[&first].summary,
            state.approvals[&second].summary
        );
        assert!(
            !serde_json::to_string(&state)
                .unwrap()
                .contains("never-show-this")
        );
        assert_eq!(state.approvals[&secret].payload["allow_available"], true);
        assert_eq!(state.approvals[&secret].payload["high_risk"], true);
        assert!(
            state.approvals[&secret].payload["risk_warnings"]
                .as_array()
                .is_some_and(|warnings| !warnings.is_empty())
        );
        let id = TaskId::new(task).unwrap();
        let version = owner.application.task(&id).unwrap().version;
        let command = match action {
            "pause" => prismlab_application::Command::Pause {
                reason: "hold".into(),
            },
            "cancel" => prismlab_application::Command::Cancel {
                reason: "stop".into(),
            },
            _ => prismlab_application::Command::Revise {
                revision: 1,
                requirements: serde_json::from_value(requirement()).unwrap(),
                reason: "new requirements".into(),
            },
        };
        owner
            .application
            .execute(
                "user-token",
                prismlab_application::CommandRequest {
                    id: format!("control-{action}"),
                    task_id: id,
                    expected_version: Some(version),
                    command,
                },
            )
            .unwrap();
        assert_eq!(
            owner.approve("stale-allow", &first, true),
            Err(CollaborationError::InvalidTransition)
        );
        assert_eq!(
            owner.approve("stale-secret-allow", &secret, true),
            Err(CollaborationError::InvalidTransition)
        );
        assert!(peer.lock().unwrap().permissions.is_empty());
        owner.approve("deny-stale", &first, false).unwrap();
        assert_eq!(peer.lock().unwrap().permissions.len(), 1);
        owner.shutdown().unwrap();
    }
}

fn request_claude_permission(
    owner: &mut ProjectController,
    harness: &Harness,
    instance: &str,
    request: &str,
    name: &str,
    input: Value,
) -> String {
    use prismlab_runtime::claude::{ClaudeCodec, ClaudeEvent};

    let session = NativeSessionId::new("10000000-0000-4000-8000-000000000001").unwrap();
    let mut codec = ClaudeCodec::new(session).unwrap();
    codec.initialize("init").unwrap();
    codec
        .receive(json!({"type":"control_response","response":{"subtype":"success","request_id":"init","response":{}}}))
        .unwrap();
    let mut echo = codec
        .user_input("20000000-0000-4000-8000-000000000001", "synthetic input")
        .unwrap()
        .into_value();
    echo["isReplay"] = json!(true);
    codec.receive(echo).unwrap();
    let event = codec
        .receive(json!({"type":"control_request","request_id":request,"request":{"subtype":"can_use_tool","tool_name":name,"tool_use_id":"synthetic-tool","input":input}}))
        .unwrap();
    let ClaudeEvent::PermissionRequested {
        request_id,
        tool_name,
        input,
        ..
    } = event
    else {
        panic!("expected a native permission request");
    };
    let peer = harness.peer(instance);
    let turn = peer.lock().unwrap().turns.last().unwrap().0.clone();
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::PermissionRequested {
            turn_key: turn.clone(),
            request_id,
            tool_item_id: None,
            kind: tool_name,
            payload: input.into_value(),
        });
    tick(owner, 1);
    format!("{turn}:{request}")
}

#[test]
fn known_lab_permissions_show_complete_arguments_and_require_explicit_approval() {
    let (_fixture, harness, mut owner) = running_fine(AgentRuntime::Claude, AgentRuntime::Codex);
    let cases = [
        (
            "lab_dispatch",
            json!({"instance_id":"worker","requirements":requirement()}),
            "验收标准",
        ),
        (
            "lab_submit",
            json!({"adopted_revision":1,"summary":"17+26+39=82，短标记青榫7K","artifacts":["结果82","短标记青榫7K","核算说明"],"checks":["17+26=43；43+39=82"],"remaining_work":[]}),
            "17+26+39=82",
        ),
        (
            "lab_question",
            json!({"question":"Which result should @worker use?"}),
            "@worker use?",
        ),
        (
            "lab_send_message",
            json!({"recipient":"worker","text":"Use the recorded result"}),
            "接收实例",
        ),
        ("lab_task_status", json!({"task_id":"task-1"}), "任务"),
        ("lab_task_status", json!({}), "列出可见任务"),
        (
            "lab_answer",
            json!({"id":"question-1","text":"Use the first result"}),
            "答复",
        ),
        (
            "lab_review",
            json!({"task_id":"task-1","expected_version":"7","revision":1,"submission_id":"submission-1","outcome":"accepted","rationale":"checked evidence","assessments":[{"criterion_index":0,"verdict":"Satisfied","evidence":[["ExecutorReport","synthetic reported checks"]]}]}),
            "逐项评估",
        ),
    ];
    for (index, (name, input, label)) in cases.into_iter().enumerate() {
        let request = format!("lab-{index}");
        let id = request_claude_permission(
            &mut owner,
            &harness,
            "main",
            &request,
            &format!("mcp__prismlab__{name}"),
            input,
        );
        let state = owner.state().unwrap();
        assert_eq!(
            state.approvals[&id].payload["allow_available"], true,
            "{name}"
        );
        assert!(state.approvals[&id].summary.contains(label), "{name}");
        // Known PrismLab bridge tools are auto-approved at the native transport layer.
        assert_eq!(state.approvals[&id].decision, Some(true), "{name}");
        assert_eq!(
            state.approvals[&id].payload["lab_bridge_auto"], true,
            "{name}"
        );
        assert_eq!(
            state.approvals[&id].payload["auto_approved"], true,
            "{name}"
        );
        let peer = harness.peer("main");
        assert_eq!(peer.lock().unwrap().permissions.len(), index + 1);
        let turn = peer.lock().unwrap().turns.last().unwrap().0.clone();
        assert_eq!(
            peer.lock().unwrap().permissions.last().unwrap(),
            &(request, ChannelPermissionDecision::AllowOnce)
        );
        peer.lock()
            .unwrap()
            .events
            .push_back(ChannelEvent::WriteCompleted {
                write_id: 1001 + index as u64,
                turn_key: Some(turn),
                outcome: WriteOutcome::Written { bytes: 32 },
            });
        tick(&mut owner, 1);
        assert_eq!(
            owner.state().unwrap().approvals[&id].payload["response_delivery"],
            "written"
        );
    }
    assert!(
        owner
            .application
            .task_page(None, 256)
            .unwrap()
            .items
            .is_empty()
    );
    owner.shutdown().unwrap();
}

#[test]
fn lab_permissions_reject_unrecognized_shapes_sensitive_values_and_oversized_inputs() {
    let (_fixture, harness, mut owner) = running_fine(AgentRuntime::Claude, AgentRuntime::Codex);
    let cases = [
        (
            "mcp__other__lab_question",
            json!({"question":"plain question"}),
        ),
        ("mcp__prismlab__lab_unknown", json!({"command":"echo safe"})),
        (
            "mcp__prismlab__LAB_QUESTION",
            json!({"question":"plain question"}),
        ),
        ("lab_question", json!({"command":"echo safe"})),
        ("LAB_QUESTION", json!({"command":"echo safe"})),
        (
            "mcp__prismlab__lab_question",
            json!({"question":"plain question","path":"unexpected"}),
        ),
        (
            "mcp__prismlab__lab_question",
            json!({"question":"Bearer never-show-this"}),
        ),
        (
            "mcp__prismlab__lab_question",
            json!({"question":format!("{}{}", "sk-", "synthetic-never-show-this")}),
        ),
        (
            "mcp__prismlab__lab_question",
            json!({"question":format!("Open https://user:{}@example.invalid/", "opaque-fixture")}),
        ),
        (
            "mcp__prismlab__lab_question",
            json!({"question":"Open https://example.invalid/?key=opaque-fixture"}),
        ),
        (
            "mcp__prismlab__lab_question",
            json!({"question":"plain question","env":{"value":"never-show-this"}}),
        ),
        (
            "mcp__prismlab__lab_question",
            json!({"question":"contains\u{0}control"}),
        ),
        (
            "mcp__prismlab__lab_question",
            json!({"question":"a".repeat(16 * 1024 + 1)}),
        ),
        (
            "mcp__prismlab__lab_dispatch",
            json!({"instance_id":"worker","requirements":{"goal":"work","work_scope":"shared","deliverables":[],"acceptance_criteria":[],"other":"unshown"}}),
        ),
        (
            "mcp__prismlab__lab_submit",
            json!({"adopted_revision":0,"summary":"result","artifacts":[],"checks":[],"remaining_work":[]}),
        ),
        (
            "mcp__prismlab__lab_submit",
            json!({"adopted_revision":1,"summary":"result","artifacts":vec!["result";101],"checks":[],"remaining_work":[]}),
        ),
        (
            "mcp__prismlab__lab_review",
            json!({"task_id":"task","expected_version":"1","revision":1,"submission_id":"submission","outcome":"accepted","rationale":"evidence","assessments":[{"criterion_index":0,"verdict":"Satisfied","evidence":[["UnknownSource","unshown"]]}]}),
        ),
    ];
    let mut auto_denied_count = 0usize;
    for (index, (name, input)) in cases.into_iter().enumerate() {
        let id = request_claude_permission(
            &mut owner,
            &harness,
            "main",
            &format!("unsafe-{index}"),
            name,
            input,
        );
        let approval = owner.state().unwrap().approvals[&id].clone();
        if approval.payload["auto_denied_invalid_args"] == true {
            auto_denied_count += 1;
            assert_eq!(approval.payload["allow_available"], false, "{name}");
            assert_eq!(approval.decision, Some(false), "{name}");
            assert!(approval.payload["auto_deny_reason"].is_string(), "{name}");
            assert_eq!(
                owner.approve(&format!("unsafe-allow-{index}"), &id, true),
                Err(CollaborationError::Forbidden)
            );
            assert_eq!(
                owner.approve(&format!("unsafe-deny-again-{index}"), &id, false),
                Err(CollaborationError::InvalidTransition)
            );
        } else {
            assert_eq!(approval.payload["allow_available"], true, "{name}");
            assert_eq!(approval.payload["high_risk"], true, "{name}");
            assert_eq!(approval.payload["lab_bridge_auto"], false, "{name}");
            assert_eq!(approval.decision, None, "{name}");
            assert!(
                approval.payload["risk_warnings"]
                    .as_array()
                    .is_some_and(|warnings| !warnings.is_empty()),
                "{name}"
            );
            assert!(
                approval.summary.contains("参数预览（已脱敏）"),
                "{name}: {}",
                approval.summary
            );
            owner.approve(&format!("deny-{index}"), &id, false).unwrap();
        }
    }
    assert_eq!(auto_denied_count, 5);
    assert!(
        harness
            .peer("main")
            .lock()
            .unwrap()
            .permissions
            .iter()
            .all(|(_, decision)| *decision == ChannelPermissionDecision::Deny)
    );
    // High-risk external MCP tools can also be explicitly allowed by the user.
    let ext_id = request_claude_permission(
        &mut owner,
        &harness,
        "main",
        "ext-allow",
        "mcp__other__custom_tool",
        json!({"query": "safe external lookup"}),
    );
    let ext_approval = owner.state().unwrap().approvals[&ext_id].clone();
    assert_eq!(ext_approval.payload["allow_available"], true);
    assert_eq!(ext_approval.payload["high_risk"], true);
    assert_eq!(ext_approval.payload["lab_bridge_auto"], false);
    owner.approve("allow-ext", &ext_id, true).unwrap();
    assert_eq!(
        harness.peer("main").lock().unwrap().permissions.last(),
        Some(&("ext-allow".into(), ChannelPermissionDecision::AllowOnce))
    );
    let serialized = serde_json::to_string(&owner.state().unwrap()).unwrap();
    assert!(!serialized.contains("never-show-this"));
    assert!(!serialized.contains("opaque-fixture"));
    owner.shutdown().unwrap();
}

#[test]
fn acp_approvals_show_title_kind_and_raw_input_under_the_native_rules() {
    let (_fixture, harness, mut owner) = running_fine(AgentRuntime::Claude, AgentRuntime::Codex);
    let options = json!([
        {"optionId":"once","name":"Allow once","kind":"allow_once"},
        {"optionId":"reject","name":"Reject","kind":"reject_once"}
    ]);
    let acp = |kind: &str, title: Value, input: Option<Value>| {
        let mut tool = json!({"toolCallId":"tool-1","title":title,"kind":kind,"status":"pending"});
        if let Some(input) = input {
            tool["rawInput"] = input;
        }
        json!({"toolCall":tool,"options":options})
    };
    let cases = [
        (
            "execute",
            acp(
                "execute",
                json!("Run tests"),
                Some(json!({"command":"cargo test","cwd":"/workspace","description":"run"})),
            ),
            Some([
                "操作：Run tests",
                "命令：cargo test",
                "工作目录：/workspace",
            ]),
        ),
        (
            "read",
            acp(
                "read",
                Value::Null,
                Some(json!({"file_path":"/workspace/notes.md"})),
            ),
            Some(["read", "文件：/workspace/notes.md", "notes.md"]),
        ),
        (
            "execute",
            acp(
                "execute",
                json!("Build"),
                Some(json!({"command":["cargo","build"]})),
            ),
            Some(["操作：Build", "cargo", "build"]),
        ),
        (
            "execute",
            acp(
                "execute",
                json!("Run"),
                Some(json!({"command":"echo ok","env":{"API_TOKEN":"never-show-this"}})),
            ),
            None,
        ),
        (
            "execute",
            acp(
                "execute",
                json!("export TOKEN=never-show-this"),
                Some(json!({"command":"echo ok"})),
            ),
            None,
        ),
        (
            "execute",
            acp(
                "execute",
                json!("Run"),
                Some(json!({"command":"curl -H 'Authorization: Bearer never-show-this'"})),
            ),
            None,
        ),
        // A path alone cannot describe an edit; a title alone describes nothing.
        (
            "edit",
            acp(
                "edit",
                json!("Edit"),
                Some(json!({"file_path":"/workspace/a.rs"})),
            ),
            None,
        ),
        ("execute", acp("execute", json!("Run"), None), None),
        (
            "execute",
            acp("execute", json!("Run"), Some(json!("cargo test"))),
            None,
        ),
        (
            "execute",
            acp("execute", json!("Run"), Some(json!({"description":"x"}))),
            None,
        ),
        (
            "other",
            acp("other", json!("Query"), Some(json!({"query":"x"}))),
            None,
        ),
        (
            "execute",
            json!({"toolCall":{"title":"Run","rawInput":{"command":"echo ok"}}}),
            None,
        ),
    ];
    let turn = harness
        .peer("main")
        .lock()
        .unwrap()
        .turns
        .last()
        .unwrap()
        .0
        .clone();
    for (index, (kind, payload, shown)) in cases.into_iter().enumerate() {
        let request = format!("acp-{index}");
        harness
            .peer("main")
            .lock()
            .unwrap()
            .events
            .push_back(ChannelEvent::PermissionRequested {
                turn_key: turn.clone(),
                request_id: request.clone(),
                tool_item_id: None,
                kind: kind.into(),
                payload,
            });
        tick(&mut owner, 1);
        let id = format!("{turn}:{request}");
        let approval = owner.state().unwrap().approvals[&id].clone();
        assert_eq!(
            approval.payload["allow_available"], true,
            "case {index}: {}",
            approval.summary
        );
        if let Some(parts) = shown {
            assert_eq!(approval.payload["high_risk"], false, "case {index}");
            for part in parts {
                assert!(approval.summary.contains(part), "case {index}: {part}");
            }
            owner.approve(&format!("allow-{index}"), &id, true).unwrap();
            assert_eq!(
                harness.peer("main").lock().unwrap().permissions.last(),
                Some(&(request, ChannelPermissionDecision::AllowOnce))
            );
        } else {
            assert_eq!(
                approval.payload["high_risk"], true,
                "case {index}: {}",
                approval.summary
            );
            assert!(
                approval.payload["risk_warnings"]
                    .as_array()
                    .is_some_and(|warnings| !warnings.is_empty()),
                "case {index}"
            );
            assert!(
                approval.summary.contains("高危 / 需核对")
                    && approval.summary.contains("参数预览（已脱敏）"),
                "case {index}: {}",
                approval.summary
            );
            let allow = index == 10;
            owner
                .approve(&format!("decide-{index}"), &id, allow)
                .unwrap();
            assert_eq!(
                harness.peer("main").lock().unwrap().permissions.last(),
                Some(&(
                    request,
                    if allow {
                        ChannelPermissionDecision::AllowOnce
                    } else {
                        ChannelPermissionDecision::Deny
                    }
                ))
            );
        }
    }
    assert!(
        !serde_json::to_string(&owner.state().unwrap())
            .unwrap()
            .contains("never-show-this")
    );
    owner.shutdown().unwrap();
}

#[test]
fn approving_lab_tools_does_not_grant_bridge_identity_or_dispatch_budget() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let id = request_claude_permission(
        &mut owner,
        &harness,
        "main",
        "dispatch",
        "mcp__prismlab__lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    // Automatic mode approved this native request once by itself.
    let approval = owner.state().unwrap().approvals[&id].clone();
    assert_eq!(approval.decision, Some(true));
    assert_eq!(approval.payload["auto_approved"], true);
    rejected_tool(
        &mut owner,
        &harness,
        "main",
        40,
        "lab_dispatch",
        json!({"instance_id":"not-approved","requirements":requirement()}),
    );
    rejected_tool(
        &mut owner,
        &harness,
        "main",
        41,
        "lab_submit",
        json!({"adopted_revision":1,"summary":"result","artifacts":[],"checks":[],"remaining_work":[]}),
    );
    let used = owner.state().unwrap().authorization.used_turns;
    owner
        .authorize("limit", owner.state().unwrap().version, true, true, used)
        .unwrap();
    rejected_tool(
        &mut owner,
        &harness,
        "main",
        42,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    assert!(
        owner
            .application
            .task_page(None, 256)
            .unwrap()
            .items
            .is_empty()
    );
    owner.shutdown().unwrap();
}

fn auto_approval_records(owner: &ProjectController) -> Vec<ChatMessage> {
    owner
        .conversation
        .messages(None, None, 256)
        .unwrap()
        .items
        .into_iter()
        .filter(|message| {
            message.author == MessageAuthor::Lab && message.text.starts_with("自动模式自动批准")
        })
        .collect()
}

fn native_request(turn: &str, request: &str, kind: &str, payload: Value) -> ChannelEvent {
    ChannelEvent::PermissionRequested {
        turn_key: turn.into(),
        request_id: request.into(),
        tool_item_id: None,
        kind: kind.into(),
        payload,
    }
}

#[test]
fn automatic_mode_approves_native_requests_once_and_records_them_without_asking() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock().unwrap().events.extend([
        native_request(
            &turn,
            "safe",
            "Bash",
            json!({"command":"echo safe","cwd":"/workspace"}),
        ),
        // Not displayable to a person, still approved in Automatic mode.
        native_request(
            &turn,
            "secret",
            "Bash",
            json!({"command":"echo x","env":{"API_TOKEN":"never-show-this"}}),
        ),
    ]);
    tick(&mut owner, 1);
    assert_eq!(
        peer.lock().unwrap().permissions,
        vec![
            ("safe".into(), ChannelPermissionDecision::AllowOnce),
            ("secret".into(), ChannelPermissionDecision::AllowOnce),
        ]
    );
    let state = owner.state().unwrap();
    for request in ["safe", "secret"] {
        let approval = &state.approvals[&format!("{turn}:{request}")];
        assert_eq!(approval.decision, Some(true), "{request}");
        assert_eq!(approval.payload["automatic"], true);
        assert_eq!(approval.payload["auto_approved"], true);
        assert_eq!(approval.payload["response_delivery"], "queued");
    }
    let records = auto_approval_records(&owner);
    assert_eq!(records.len(), 2);
    assert!(records[0].text.contains("echo safe"));
    assert!(records[0].text.contains("不建立持续允许规则"));
    assert!(
        records[1].text.contains("高危 / 需核对") && records[1].text.contains("已脱敏"),
        "{}",
        records[1].text
    );
    assert!(
        records
            .iter()
            .all(|record| record.delivery == MessageDelivery::Processed)
    );
    assert!(
        !serde_json::to_string(&owner.state().unwrap())
            .unwrap()
            .contains("never-show-this")
            && records
                .iter()
                .all(|record| !record.text.contains("never-show-this"))
    );
    // Nothing waits for a person, and a later decision cannot change it.
    let safe = format!("{turn}:safe");
    assert_eq!(
        owner.approve("user-deny", &safe, false),
        Err(CollaborationError::InvalidTransition)
    );
    assert_eq!(peer.lock().unwrap().permissions.len(), 2);
    tick(&mut owner, 2);
    assert_eq!(auto_approval_records(&owner).len(), 2);
    owner.shutdown().unwrap();
}

#[test]
fn automatic_mode_answers_claude_and_acp_shaped_requests_with_one_time_allows_only() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock().unwrap().events.extend([
        native_request(
            &turn,
            "claude-read",
            "Read",
            json!({"file_path":"notes.md"}),
        ),
        // An ACP request offering persistent options first: the Lab answers
        // with its only grant, AllowOnce, which the ACP driver maps to
        // `allow_once` and never to `allow_always`/`reject_always`.
        native_request(
            &turn,
            "acp-execute",
            "execute",
            json!({
                "toolCall":{"toolCallId":"call-1","title":"Run tests","kind":"execute","rawInput":{"command":"cargo test"}},
                "options":[
                    {"optionId":"always","name":"Always allow","kind":"allow_always"},
                    {"optionId":"never","name":"Always reject","kind":"reject_always"},
                    {"optionId":"once","name":"Allow once","kind":"allow_once"}
                ]
            }),
        ),
    ]);
    tick(&mut owner, 1);
    assert_eq!(
        peer.lock().unwrap().permissions,
        vec![
            ("claude-read".into(), ChannelPermissionDecision::AllowOnce),
            ("acp-execute".into(), ChannelPermissionDecision::AllowOnce),
        ]
    );
    let records = auto_approval_records(&owner);
    assert_eq!(records.len(), 2);
    assert!(records[0].text.contains("notes.md"), "{}", records[0].text);
    assert!(
        records[1].text.contains("cargo test"),
        "{}",
        records[1].text
    );
    assert!(records[1].text.contains("Run tests"), "{}", records[1].text);
    assert!(records.iter().all(|record| record.task_id.is_none()));
    let state = owner.state().unwrap();
    for request in ["claude-read", "acp-execute"] {
        let approval = &state.approvals[&format!("{turn}:{request}")];
        assert_eq!(approval.decision, Some(true), "{request}");
        assert_eq!(approval.payload["auto_approved"], true, "{request}");
    }
    owner.shutdown().unwrap();
}

#[test]
fn automatic_approval_records_keep_a_bounded_summary_of_long_lab_requests() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let rationale = "证据充分，结论可复核。".repeat(200);
    let id = request_claude_permission(
        &mut owner,
        &harness,
        "main",
        "long-auto-review",
        "mcp__prismlab__lab_review",
        json!({"task_id":"task-1","expected_version":"7","revision":1,"submission_id":"submission-1","outcome":"accepted","rationale":rationale,"assessments":[{"criterion_index":0,"verdict":"Satisfied","evidence":[["ExecutorReport","synthetic check"]]}]}),
    );
    let approval = owner.state().unwrap().approvals[&id].clone();
    assert_eq!(approval.decision, Some(true));
    assert_eq!(approval.payload["allow_available"], true);
    // The approval keeps the full summary; its chat record is bounded.
    assert!(approval.summary.contains(&rationale));
    let records = auto_approval_records(&owner);
    assert_eq!(records.len(), 1);
    assert!(records[0].text.contains("评审提交"));
    assert!(records[0].text.ends_with("…（摘要已截断）"));
    assert!(records[0].text.len() < 2048 + 512);
    owner.shutdown().unwrap();
}

#[test]
fn automatic_worker_requests_never_wait_for_the_collaboration_panel() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Codex);
    let task = dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let peer = harness.peer("worker");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    let run = owner.conversation.turn(&turn).unwrap().run_id;
    // A Lab tool elicitation like the one Codex sent in R4 (F8).
    peer.lock().unwrap().events.push_back(native_request(
        &turn,
        "lab-submit",
        "mcp__prismlab__lab_submit",
        json!({"adopted_revision":1,"summary":"done","artifacts":[],"checks":[],"remaining_work":[]}),
    ));
    tick(&mut owner, 1);
    assert_eq!(
        peer.lock().unwrap().permissions,
        vec![("lab-submit".into(), ChannelPermissionDecision::AllowOnce)]
    );
    let records = auto_approval_records(&owner);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].task_id.as_deref(), Some(task.as_str()));
    assert_eq!(records[0].run_id, run);
    assert!(records[0].text.contains("提交结果"));
    owner.shutdown().unwrap();
}

#[test]
fn automatic_requests_wait_while_paused_and_are_approved_once_the_lab_resumes() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock().unwrap().events.push_back(native_request(
        &turn,
        "paused",
        "Bash",
        json!({"command":"echo later"}),
    ));
    tick(&mut owner, 2);
    let id = format!("{turn}:paused");
    assert!(peer.lock().unwrap().permissions.is_empty());
    assert_eq!(owner.state().unwrap().approvals[&id].decision, None);
    assert!(auto_approval_records(&owner).is_empty());
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 1);
    assert_eq!(
        peer.lock().unwrap().permissions,
        vec![("paused".into(), ChannelPermissionDecision::AllowOnce)]
    );
    assert_eq!(owner.state().unwrap().approvals[&id].decision, Some(true));
    assert_eq!(auto_approval_records(&owner).len(), 1);
    owner.shutdown().unwrap();
}

#[test]
fn automatic_reply_that_cannot_be_queued_is_retried_without_a_person() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    // The first answer fails when the request arrives, the retry in the same
    // tick fails too; the next tick queues it.
    peer.lock().unwrap().permission_failures = 2;
    peer.lock().unwrap().events.push_back(native_request(
        &turn,
        "busy",
        "Read",
        json!({"file_path":"safe.txt"}),
    ));
    tick(&mut owner, 1);
    assert!(peer.lock().unwrap().permissions.is_empty());
    let id = format!("{turn}:busy");
    assert_eq!(
        owner.state().unwrap().approvals[&id].payload["response_delivery"],
        "not_queued"
    );
    assert!(auto_approval_records(&owner).is_empty());
    tick(&mut owner, 1);
    assert_eq!(
        peer.lock().unwrap().permissions,
        vec![("busy".into(), ChannelPermissionDecision::AllowOnce)]
    );
    assert_eq!(
        owner.state().unwrap().approvals[&id].payload["response_delivery"],
        "queued"
    );
    assert_eq!(auto_approval_records(&owner).len(), 1);
    owner.shutdown().unwrap();
}

#[test]
fn automatic_requests_cannot_start_tools_after_a_scoped_stop() {
    for worker in [false, true] {
        let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
        let (instance, scope) = if worker {
            let task = dispatch(&mut owner, &harness);
            tick(&mut owner, 3);
            let peer = harness.peer("worker");
            let turn = peer.lock().unwrap().turns[0].0.clone();
            let run = owner.conversation.turn(&turn).unwrap().run_id.unwrap();
            (
                "worker",
                ControlScope::Run {
                    task_id: task,
                    run_id: run,
                },
            )
        } else {
            ("main", ControlScope::Coordinator)
        };
        let peer = harness.peer(instance);
        let turn = peer.lock().unwrap().turns[0].0.clone();
        owner
            .control_scoped("stop-scope", owner.state().unwrap().version, "stop", scope)
            .unwrap();
        // The interrupt reached the native process, but its terminal event
        // has not arrived. A permission request can still arrive in between.
        peer.lock()
            .unwrap()
            .events
            .retain(|event| !matches!(event, ChannelEvent::TurnEnded { .. }));
        peer.lock().unwrap().events.push_back(native_request(
            &turn,
            "late",
            "Bash",
            json!({"command":"echo too-late"}),
        ));
        tick(&mut owner, 2);
        let id = format!("{turn}:late");
        assert!(peer.lock().unwrap().permissions.is_empty(), "{instance}");
        assert_eq!(owner.state().unwrap().approvals[&id].decision, None);
        assert!(auto_approval_records(&owner).is_empty());
        // An explicit approval cannot override the same stop barrier.
        assert_eq!(
            owner.approve("late-user-allow", &id, true),
            Err(CollaborationError::InvalidTransition),
        );
        harness.finish(instance, ChannelTurnOutcome::Interrupted);
        tick(&mut owner, 1);
        owner.shutdown().unwrap();
    }
}

#[test]
fn automatic_reply_not_queued_before_stop_is_not_retried_after_stop() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock().unwrap().permission_failures = 2;
    peer.lock().unwrap().events.push_back(native_request(
        &turn,
        "busy-stop",
        "Read",
        json!({"file_path":"safe.txt"}),
    ));
    tick(&mut owner, 1);
    let id = format!("{turn}:busy-stop");
    assert_eq!(
        owner.state().unwrap().approvals[&id].payload["response_delivery"],
        "not_queued"
    );
    owner
        .control_scoped(
            "stop-main",
            owner.state().unwrap().version,
            "stop",
            ControlScope::Coordinator,
        )
        .unwrap();
    peer.lock()
        .unwrap()
        .events
        .retain(|event| !matches!(event, ChannelEvent::TurnEnded { .. }));
    tick(&mut owner, 2);
    assert!(peer.lock().unwrap().permissions.is_empty());
    assert_eq!(
        owner.state().unwrap().approvals[&id].payload["response_delivery"],
        "not_queued"
    );
    assert!(auto_approval_records(&owner).is_empty());
    harness.finish("main", ChannelTurnOutcome::Interrupted);
    tick(&mut owner, 1);
    owner.shutdown().unwrap();
}

#[test]
fn an_accepted_scoped_stop_blocks_permissions_even_when_interrupt_cannot_be_queued() {
    for worker in [false, true] {
        let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
        let (instance, scope) = if worker {
            let task = dispatch(&mut owner, &harness);
            tick(&mut owner, 3);
            let peer = harness.peer("worker");
            let turn = peer.lock().unwrap().turns[0].0.clone();
            let run = owner.conversation.turn(&turn).unwrap().run_id.unwrap();
            (
                "worker",
                ControlScope::Run {
                    task_id: task,
                    run_id: run,
                },
            )
        } else {
            ("main", ControlScope::Coordinator)
        };
        let peer = harness.peer(instance);
        let turn = peer.lock().unwrap().turns[0].0.clone();
        peer.lock().unwrap().permission_failures = 2;
        peer.lock().unwrap().events.push_back(native_request(
            &turn,
            "before-stop",
            "Read",
            json!({"file_path":"safe.txt"}),
        ));
        tick(&mut owner, 1);
        let pending = format!("{turn}:before-stop");
        assert_eq!(
            owner.state().unwrap().approvals[&pending].payload["response_delivery"],
            "not_queued"
        );
        let version = owner.state().unwrap().version;
        peer.lock().unwrap().interrupt_failures = 1;
        assert_eq!(
            owner.control_scoped("stop-unwritten", version, "stop", scope.clone()),
            Err(CollaborationError::Busy),
        );
        assert!(
            owner
                .state()
                .unwrap()
                .scoped_controls
                .contains_key("stop-unwritten")
        );
        peer.lock().unwrap().events.push_back(native_request(
            &turn,
            "after-stop",
            "Bash",
            json!({"command":"echo too-late"}),
        ));
        tick(&mut owner, 2);
        assert!(peer.lock().unwrap().permissions.is_empty(), "{instance}");
        assert_eq!(
            owner.state().unwrap().approvals[&pending].payload["response_delivery"],
            "not_queued"
        );
        assert_eq!(
            owner.state().unwrap().approvals[&format!("{turn}:after-stop")].decision,
            None
        );
        assert!(auto_approval_records(&owner).is_empty());
        // The accepted stop is a barrier, not evidence that the native turn ended.
        assert_eq!(
            owner.conversation.turn(&turn).unwrap().state,
            TurnState::Running
        );
        // Replaying the original stop still sends its previously unqueued interrupt.
        owner
            .control_scoped("stop-unwritten", version, "stop", scope)
            .unwrap();
        assert_eq!(
            owner.conversation.turn(&turn).unwrap().state,
            TurnState::Running
        );
        tick(&mut owner, 1);
        assert_eq!(
            owner.conversation.turn(&turn).unwrap().state,
            TurnState::Interrupted
        );
        assert!(peer.lock().unwrap().permissions.is_empty());
        owner.shutdown().unwrap();
    }
}

#[test]
fn fine_mode_native_requests_still_wait_for_an_explicit_decision() {
    let (_fixture, harness, mut owner) = running_fine(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock().unwrap().events.push_back(native_request(
        &turn,
        "fine",
        "Bash",
        json!({"command":"echo fine"}),
    ));
    tick(&mut owner, 3);
    let id = format!("{turn}:fine");
    let approval = owner.state().unwrap().approvals[&id].clone();
    assert_eq!(approval.decision, None);
    assert_eq!(approval.payload["automatic"], false);
    assert!(peer.lock().unwrap().permissions.is_empty());
    assert!(auto_approval_records(&owner).is_empty());
    owner.approve("fine-allow", &id, true).unwrap();
    assert_eq!(
        peer.lock().unwrap().permissions,
        vec![("fine".into(), ChannelPermissionDecision::AllowOnce)]
    );
    assert!(auto_approval_records(&owner).is_empty());
    owner.shutdown().unwrap();
}

#[test]
fn long_lab_tool_arguments_are_shown_field_by_field_and_only_oversized_ones_are_deny_only() {
    let (_fixture, harness, mut owner) = running_fine(AgentRuntime::Claude, AgentRuntime::Codex);
    // R4 F9: a 2.6 KB lab_review exceeded the old 2048-byte display limit.
    let rationale = format!("核对了每项证据。\n{}", "证据充分，结论可复核。".repeat(80));
    let review = |rationale: &str| json!({"task_id":"task-1","expected_version":"7","revision":1,"submission_id":"submission-1","outcome":"accepted","rationale":rationale,"assessments":[{"criterion_index":0,"verdict":"Satisfied","evidence":[["ExecutorReport","checks passed"],["LabObservation","file present"]]}]});
    assert!(review(&rationale).to_string().len() > 2048);
    let id = request_claude_permission(
        &mut owner,
        &harness,
        "main",
        "long-review",
        "mcp__prismlab__lab_review",
        review(&rationale),
    );
    let approval = owner.state().unwrap().approvals[&id].clone();
    assert_eq!(
        approval.payload["allow_available"], true,
        "{}",
        approval.summary
    );
    let indented = rationale.replace('\n', "\n  ");
    assert!(approval.summary.contains(&format!("理由：{indented}")));
    assert!(approval.summary.contains("结论：accepted"));
    assert!(
        approval
            .summary
            .contains("逐项评估：\n  - 第 0 项：Satisfied")
    );
    assert!(
        approval
            .summary
            .contains("\n      · ExecutorReport：checks passed")
    );
    assert!(
        approval
            .summary
            .contains("\n      · LabObservation：file present")
    );
    assert_eq!(approval.decision, Some(true));
    assert_eq!(approval.payload["lab_bridge_auto"], true);
    let id = request_claude_permission(
        &mut owner,
        &harness,
        "main",
        "dispatch-lists",
        "mcp__prismlab__lab_dispatch",
        json!({"instance_id":"worker","requirements":{"goal":"work","work_scope":"shared","deliverables":["report.md","data.csv"],"acceptance_criteria":["report matches data"]}}),
    );
    let approval = owner.state().unwrap().approvals[&id].clone();
    let summary = approval.summary;
    assert!(
        summary.contains("交付物：\n  - report.md\n  - data.csv"),
        "{summary}"
    );
    assert!(
        summary.contains("验收标准：\n  - report matches data"),
        "{summary}"
    );
    assert!(!summary.contains('"'), "{summary}");
    assert_eq!(approval.decision, Some(true));
    assert_eq!(approval.payload["lab_bridge_auto"], true);
    let oversized = "长".repeat(16 * 1024 / 3 + 1);
    let id = request_claude_permission(
        &mut owner,
        &harness,
        "main",
        "oversized-review",
        "mcp__prismlab__lab_review",
        review(&oversized),
    );
    let approval = owner.state().unwrap().approvals[&id].clone();
    assert_eq!(approval.payload["allow_available"], true);
    assert_eq!(approval.payload["high_risk"], true);
    assert_eq!(approval.payload["lab_bridge_auto"], false);
    assert_eq!(approval.decision, None);
    assert!(
        approval.payload["risk_warnings"]
            .as_array()
            .is_some_and(|warnings| !warnings.is_empty())
    );
    assert!(approval.summary.contains("16 KiB"), "{}", approval.summary);
    assert!(
        approval.summary.contains("预览已截断"),
        "{}",
        approval.summary
    );
    assert!(approval.summary.len() <= 16 * 1024);
    owner.approve("oversized-deny", &id, false).unwrap();
    // Other MCP servers' tools require explicit user decision with a redacted
    // high-risk preview (truncated when oversized), never lab_bridge_auto.
    for (request, size, allow) in [
        ("other-small", 100, true),
        ("other-large", 16 * 1024 + 1, false),
    ] {
        let id = request_claude_permission(
            &mut owner,
            &harness,
            "main",
            request,
            "mcp__other__lab_review",
            json!({"text":"a".repeat(size)}),
        );
        let approval = owner.state().unwrap().approvals[&id].clone();
        assert_eq!(approval.payload["allow_available"], true);
        assert_eq!(approval.payload["high_risk"], true);
        assert_eq!(approval.payload["lab_bridge_auto"], false);
        assert_eq!(approval.decision, None);
        assert!(
            approval.payload["risk_warnings"]
                .as_array()
                .is_some_and(|warnings| !warnings.is_empty())
        );
        assert!(
            approval.summary.contains("参数预览（已脱敏）"),
            "{}",
            approval.summary
        );
        if size > 16 * 1024 {
            assert!(
                approval.summary.contains("预览已截断"),
                "{}",
                approval.summary
            );
        }
        assert!(approval.summary.len() <= 16 * 1024);
        owner
            .approve(&format!("{request}-decide"), &id, allow)
            .unwrap();
    }
    owner.shutdown().unwrap();
}

#[test]
fn queued_inputs_and_unanswered_approvals_cannot_be_stranded_by_coordinator_change() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::PermissionRequested {
            turn_key: turn.clone(),
            request_id: "pending".into(),
            tool_item_id: None,
            kind: "Read".into(),
            payload: json!({"file_path":"file.txt"}),
        });
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    assert_eq!(
        owner.state().unwrap().approvals[&format!("{turn}:pending")].payload["invalidated"],
        true
    );
    assert!(owner.coordinator_lock_reason().unwrap().is_none());
    owner
        .control("pause-queue", owner.state().unwrap().version, "pause")
        .unwrap();
    owner
        .send(
            "queued",
            owner.state().unwrap().version,
            "keep my destination",
        )
        .unwrap();
    // Switching coordinator while idle retargets queued user input so nothing is stranded.
    owner
        .select_coordinator(
            "retarget-queued",
            owner.state().unwrap().version,
            "worker",
            vec!["main".into()],
            ControlMode::Automatic,
        )
        .unwrap();
    assert_eq!(
        owner
            .conversation
            .message("queued")
            .unwrap()
            .recipient
            .as_deref(),
        Some("worker")
    );
    owner
        .control("resume-queue", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 3);
    assert!(
        harness
            .peer("worker")
            .lock()
            .unwrap()
            .turns
            .last()
            .unwrap()
            .1
            .contains("keep my destination")
    );
    owner.shutdown().unwrap();
}

#[test]
fn direct_messages_ignore_closed_workers_and_reject_two_live_runs_of_one_instance() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    harness
        .peer("worker")
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }));
    tick(&mut owner, 1);
    rejected_tool(
        &mut owner,
        &harness,
        "main",
        30,
        "lab_send_message",
        json!({"recipient":"worker","text":"no live target"}),
    );
    let mut second_req = requirement();
    second_req["goal"] = json!("second task work");
    let next = tool(
        &mut owner,
        &harness,
        "main",
        21,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":second_req}),
    );
    tick(&mut owner, 3);
    let sent = tool(
        &mut owner,
        &harness,
        "main",
        31,
        "lab_send_message",
        json!({"recipient":"worker","text":"second task"}),
    );
    let message = owner
        .conversation
        .message(sent["message_id"].as_str().unwrap())
        .unwrap();
    let task = owner
        .application
        .task(&TaskId::new(next["task_id"].as_str().unwrap()).unwrap())
        .unwrap()
        .task;
    assert_eq!(
        message.target_run.as_deref(),
        Some(task.runs()[0].id.as_str())
    );
    let mut third_req = requirement();
    third_req["goal"] = json!("third task work");
    tool(
        &mut owner,
        &harness,
        "main",
        22,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":third_req}),
    );
    tick(&mut owner, 3);
    rejected_tool(
        &mut owner,
        &harness,
        "main",
        32,
        "lab_send_message",
        json!({"recipient":"worker","text":"ambiguous target"}),
    );
    owner.shutdown().unwrap();
}

fn running_collaborators() -> (Fixture, Harness, ProjectController) {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Codex,
        ControlMode::Automatic,
    );
    owner
        .put_instance(
            "instance-peer",
            0,
            AgentInstance {
                reasoning_effort: None,
                service_tier: None,
                fast_mode: None,
                ultracode: None,
                reasoning_native_reset: false,
                instance_id: "peer".into(),
                version: 0,
                label: "peer".into(),
                runtime: AgentRuntime::Claude,
                model: None,
                role_description: None,
                profile: None,
            },
        )
        .unwrap();
    owner
        .select_coordinator(
            "select-peers",
            owner.state().unwrap().version,
            "main",
            vec!["worker".into(), "peer".into()],
            ControlMode::Automatic,
        )
        .unwrap();
    owner
        .send(
            "first-user",
            owner.state().unwrap().version,
            "coordinate two workers",
        )
        .unwrap();
    tick(&mut owner, 3);
    dispatch(&mut owner, &harness);
    let mut peer_req = requirement();
    peer_req["goal"] = json!("peer task work");
    tool(
        &mut owner,
        &harness,
        "main",
        21,
        "lab_dispatch",
        json!({"instance_id":"peer","requirements":peer_req}),
    );
    tick(&mut owner, 3);
    (fixture, harness, owner)
}

#[test]
fn executor_peer_messages_have_an_independently_delivered_coordinator_copy() {
    let (_fixture, harness, mut owner) = running_collaborators();
    for (source, target) in [("main", "worker"), ("worker", "main")] {
        let result = tool(
            &mut owner,
            &harness,
            source,
            50,
            "lab_send_message",
            json!({"recipient":target,"text":"direct message"}),
        );
        assert!(result.get("coordinator_copy_id").is_none());
        assert_eq!(
            owner.conversation.message(&format!(
                "{}-coordinator",
                result["message_id"].as_str().unwrap()
            )),
            Err(CollaborationError::NotFound)
        );
    }
    let input = json!({"recipient":"peer","text":"Use the verified peer result"});
    let sent = tool(
        &mut owner,
        &harness,
        "worker",
        51,
        "lab_send_message",
        input.clone(),
    );
    assert_eq!(
        tool(
            &mut owner,
            &harness,
            "worker",
            51,
            "lab_send_message",
            input
        ),
        sent
    );
    let id = sent["message_id"].as_str().unwrap();
    let copy_id = sent["coordinator_copy_id"].as_str().unwrap();
    assert_eq!(copy_id, format!("{id}-coordinator"));
    let primary = owner.conversation.message(id).unwrap();
    let copy = owner.conversation.message(copy_id).unwrap();
    assert_eq!(primary.text, "Use the verified peer result");
    assert_eq!(primary.recipient.as_deref(), Some("peer"));
    assert!(primary.target_run.is_some());
    assert_eq!(copy.recipient.as_deref(), Some("main"));
    assert_eq!(copy.target_run, None);
    assert_eq!(copy.author, MessageAuthor::Executor);
    assert_eq!(copy.instance_id.as_deref(), Some("worker"));
    assert_eq!(copy.task_id, primary.task_id);
    assert_eq!(copy.run_id, primary.run_id);
    assert!(copy.text.contains(id));
    assert!(copy.text.contains("原接收实例：peer"));
    assert!(copy.text.contains("协作消息同步"));
    assert!(copy.text.contains(&primary.text));
    assert_eq!(primary.delivery, MessageDelivery::Queued);
    assert_eq!(copy.delivery, MessageDelivery::Queued);
    assert_eq!(
        owner
            .conversation
            .messages(None, None, 256)
            .unwrap()
            .items
            .iter()
            .filter(|message| message.id == id || message.id == copy_id)
            .count(),
        2
    );

    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    assert!(
        harness
            .peer("main")
            .lock()
            .unwrap()
            .turns
            .last()
            .unwrap()
            .1
            .contains(&copy.text)
    );
    assert_eq!(
        owner.conversation.message(copy_id).unwrap().delivery,
        MessageDelivery::Accepted
    );
    assert_eq!(
        owner.conversation.message(id).unwrap().delivery,
        MessageDelivery::Queued
    );
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    assert_eq!(
        owner.conversation.message(copy_id).unwrap().delivery,
        MessageDelivery::Processed
    );
    harness.finish("peer", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    assert_eq!(
        owner.conversation.message(id).unwrap().delivery,
        MessageDelivery::Accepted
    );
    assert_eq!(
        owner.conversation.message(copy_id).unwrap().delivery,
        MessageDelivery::Processed
    );
    assert_ne!(
        owner.conversation.message(id).unwrap().turn_id,
        owner.conversation.message(copy_id).unwrap().turn_id
    );
    owner.shutdown().unwrap();
}

#[test]
fn delayed_peer_reply_reaches_the_same_run_after_multiple_idle_turns() {
    let (_fixture, harness, mut owner) = running_collaborators();
    let sender = harness.peer("worker");
    let original = sender.lock().unwrap().context.clone().unwrap();
    let original_turn = owner
        .conversation
        .turn(&sender.lock().unwrap().turns[0].0)
        .unwrap();
    let sent = tool(
        &mut owner,
        &harness,
        "worker",
        51,
        "lab_send_message",
        json!({
            "recipient":"peer", "text":"marker from sender"
        }),
    );
    harness.finish("worker", ChannelTurnOutcome::Completed);
    let used = owner.state().unwrap().authorization.used_turns;
    tick(&mut owner, 8);
    assert_eq!(sender.lock().unwrap().turns.len(), 1);
    assert_eq!(owner.state().unwrap().authorization.used_turns, used);
    tool(
        &mut owner,
        &harness,
        "main",
        52,
        "lab_send_message",
        json!({
            "recipient":"worker", "text":"The peer is still processing; keep waiting."
        }),
    );
    tick(&mut owner, 3);
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 8);
    assert_eq!(sender.lock().unwrap().turns.len(), 2);
    assert!(!sender.lock().unwrap().closed);
    harness.finish("peer", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    assert_eq!(
        owner
            .conversation
            .message(sent["message_id"].as_str().unwrap())
            .unwrap()
            .delivery,
        MessageDelivery::Accepted
    );
    let reply = tool(
        &mut owner,
        &harness,
        "peer",
        53,
        "lab_send_message",
        json!({
            "recipient":"worker", "text":"Confirmed: marker from sender"
        }),
    );
    let reply_id = reply["message_id"].as_str().unwrap();
    owner
        .control("pause-reply", owner.state().unwrap().version, "pause")
        .unwrap();
    tick(&mut owner, 3);
    let used = owner.state().unwrap().authorization.used_turns;
    owner
        .authorize(
            "reply-limit",
            owner.state().unwrap().version,
            true,
            true,
            used,
        )
        .unwrap();
    owner
        .control("resume-reply", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(
        owner.conversation.message(reply_id).unwrap().delivery,
        MessageDelivery::Queued
    );
    assert_eq!(sender.lock().unwrap().turns.len(), 2);
    owner
        .authorize(
            "allow-reply",
            owner.state().unwrap().version,
            true,
            true,
            used + 1,
        )
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(sender.lock().unwrap().turns.len(), 3);
    assert!(
        sender.lock().unwrap().turns[2]
            .1
            .contains("Confirmed: marker from sender")
    );
    let turn = owner
        .conversation
        .turn(&sender.lock().unwrap().turns[2].0)
        .unwrap();
    assert_eq!(turn.session_id, original.session_id);
    assert_eq!(turn.run_id, original_turn.run_id);
    assert_eq!(
        owner.conversation.message(reply_id).unwrap().delivery,
        MessageDelivery::Accepted
    );
    tool(
        &mut owner,
        &harness,
        "worker",
        54,
        "lab_submit",
        json!({
            "adopted_revision":1, "summary":"Peer confirmed the marker", "artifacts":[],
            "checks":["actual peer reply received"], "remaining_work":[]
        }),
    );
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    assert_eq!(
        owner.conversation.message(reply_id).unwrap().delivery,
        MessageDelivery::Processed
    );
    // Submitted workers stay resident while awaiting review.
    assert!(!sender.lock().unwrap().closed);
    owner.shutdown().unwrap();
}

#[test]
fn peer_message_copies_wait_for_pause_and_turn_budget_without_user_resending() {
    let (_fixture, harness, mut owner) = running_collaborators();
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    let sent = tool(
        &mut owner,
        &harness,
        "worker",
        51,
        "lab_send_message",
        json!({"recipient":"peer","text":"queued peer finding"}),
    );
    let id = sent["message_id"].as_str().unwrap();
    let copy_id = sent["coordinator_copy_id"].as_str().unwrap();
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    assert_eq!(
        owner.conversation.message(id).unwrap().delivery,
        MessageDelivery::Queued
    );
    assert_eq!(
        owner.conversation.message(copy_id).unwrap().delivery,
        MessageDelivery::Queued
    );
    let used = owner.state().unwrap().authorization.used_turns;
    owner
        .authorize("limit", owner.state().unwrap().version, true, true, used)
        .unwrap();
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 2);
    assert_eq!(
        owner.conversation.message(copy_id).unwrap().delivery,
        MessageDelivery::Queued
    );
    assert_eq!(harness.peer("main").lock().unwrap().turns.len(), 1);
    owner
        .authorize("more", owner.state().unwrap().version, true, true, used + 5)
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(
        owner.conversation.message(copy_id).unwrap().delivery,
        MessageDelivery::Accepted
    );
    assert_eq!(
        owner.conversation.message(id).unwrap().delivery,
        MessageDelivery::Queued
    );
    assert_eq!(harness.peer("main").lock().unwrap().turns.len(), 2);
    owner.shutdown().unwrap();
}

#[test]
fn peer_message_partial_writes_replay_without_rebinding_or_duplicate_delivery() {
    for fail_copy in [false, true] {
        let (fixture, harness, mut owner) = running_collaborators();
        let db =
            rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
        db.execute_batch(if fail_copy {
            "CREATE TRIGGER fail_message BEFORE INSERT ON messages WHEN NEW.id LIKE '%-coordinator' BEGIN SELECT RAISE(ABORT,'synthetic copy write failure'); END;"
        } else {
            "CREATE TRIGGER fail_message BEFORE INSERT ON messages WHEN json_extract(NEW.record,'$.text')='peer finding' BEGIN SELECT RAISE(ABORT,'synthetic primary write failure'); END;"
        }).unwrap();
        let input = json!({"recipient":"peer","text":"peer finding"});
        rejected_tool(
            &mut owner,
            &harness,
            "worker",
            51,
            "lab_send_message",
            input.clone(),
        );
        db.execute_batch("DROP TRIGGER fail_message;").unwrap();
        if fail_copy {
            harness.finish("peer", ChannelTurnOutcome::Completed);
            tick(&mut owner, 3);
            harness.finish("peer", ChannelTurnOutcome::Completed);
            tick(&mut owner, 1);
            harness
                .peer("peer")
                .lock()
                .unwrap()
                .events
                .push_back(ChannelEvent::ProcessExited(ProcessExit {
                    success: true,
                    code: Some(0),
                }));
            tick(&mut owner, 1);
            assert!(harness.0.lock().unwrap().values().any(|peer| {
                let peer = peer.lock().unwrap();
                peer.context.as_ref().unwrap().instance.instance_id == "peer" && peer.closed
            }));
        }
        let sent = tool(
            &mut owner,
            &harness,
            "worker",
            51,
            "lab_send_message",
            input.clone(),
        );
        assert_eq!(
            tool(
                &mut owner,
                &harness,
                "worker",
                51,
                "lab_send_message",
                input
            ),
            sent
        );
        let id = sent["message_id"].as_str().unwrap();
        let copy_id = sent["coordinator_copy_id"].as_str().unwrap();
        assert_eq!(
            owner
                .conversation
                .messages(None, None, 256)
                .unwrap()
                .items
                .iter()
                .filter(|message| message.id == id || message.id == copy_id)
                .count(),
            2
        );
        assert_eq!(
            owner.conversation.message(copy_id).unwrap().delivery,
            MessageDelivery::Queued
        );
        assert_eq!(
            owner.conversation.message(id).unwrap().delivery,
            if fail_copy {
                MessageDelivery::Processed
            } else {
                MessageDelivery::Queued
            }
        );
        owner.shutdown().unwrap();
    }
}

#[test]
fn identical_worker_questions_retain_sender_task_and_run_in_delivered_context() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .put_instance(
            "other-instance",
            0,
            AgentInstance {
                reasoning_effort: None,
                service_tier: None,
                fast_mode: None,
                ultracode: None,
                reasoning_native_reset: false,
                instance_id: "other".into(),
                version: 0,
                label: "other".into(),
                runtime: AgentRuntime::Codex,
                model: None,
                role_description: None,
                profile: None,
            },
        )
        .unwrap();
    owner
        .select_coordinator(
            "both",
            owner.state().unwrap().version,
            "main",
            vec!["worker".into(), "other".into()],
            ControlMode::Automatic,
        )
        .unwrap();
    owner
        .send("first", owner.state().unwrap().version, "coordinate")
        .unwrap();
    tick(&mut owner, 3);
    let mut questions = vec![];
    for (n, instance) in [(1, "worker"), (2, "other")] {
        let mut req = requirement();
        req["goal"] = json!(format!("{instance} task work"));
        let task = tool(
            &mut owner,
            &harness,
            "main",
            n,
            "lab_dispatch",
            json!({"instance_id":instance,"requirements":req}),
        );
        tick(&mut owner, 3);
        let question = tool(
            &mut owner,
            &harness,
            instance,
            1,
            "lab_question",
            json!({"question":"same question"}),
        );
        questions.push((
            instance.to_owned(),
            task["task_id"].as_str().unwrap().to_owned(),
            question["question_id"].as_str().unwrap().to_owned(),
        ));
    }
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    let peer = harness.peer("main");
    let peer = peer.lock().unwrap();
    let prompt = &peer.turns.last().unwrap().1;
    for (instance, task, question) in questions {
        assert!(prompt.contains(&format!("\"sender_instance\":\"{instance}\"")));
        assert!(prompt.contains(&format!("\"task_id\":\"{task}\"")));
        assert!(prompt.contains(&format!("\"message_id\":\"{question}\"")));
        let run = owner
            .application
            .task(&TaskId::new(task).unwrap())
            .unwrap()
            .task
            .runs()[0]
            .id
            .as_str()
            .to_owned();
        assert!(prompt.contains(&format!("\"run_id\":\"{run}\"")));
    }
    drop(peer);
    owner.shutdown().unwrap();
}

#[test]
fn late_failed_pipe_receipt_preserves_completed_input_and_exposes_close_path() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .send("input", owner.state().unwrap().version, "work")
        .unwrap();
    tick(&mut owner, 2);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock().unwrap().events = VecDeque::from([
        ChannelEvent::InputAccepted {
            turn_key: turn.clone(),
            native_turn: Some("native".into()),
        },
        ChannelEvent::TurnStarted {
            turn_key: turn.clone(),
            native_turn: Some("native".into()),
        },
        ChannelEvent::TurnEnded {
            turn_key: turn.clone(),
            outcome: ChannelTurnOutcome::Completed,
            usage: None,
        },
        ChannelEvent::WriteCompleted {
            write_id: 1,
            turn_key: Some(turn),
            outcome: WriteOutcome::Indeterminate {
                bytes_confirmed: 1,
                kind: std::io::ErrorKind::BrokenPipe,
            },
        },
    ]);
    tick(&mut owner, 1);
    assert_eq!(
        owner.conversation.message("input").unwrap().delivery,
        MessageDelivery::Processed
    );
    assert!(!owner.active());
    assert!(owner.can_stop());
    assert!(owner.recovery().unwrap().is_none());
    owner
        .control("close-failed", owner.state().unwrap().version, "stop")
        .unwrap();
    assert!(!owner.can_stop());
    assert!(owner.recovery().unwrap().is_none());
    owner
        .control("resume-failed", owner.state().unwrap().version, "resume")
        .unwrap();
    owner
        .send("new", owner.state().unwrap().version, "new authorized turn")
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(
        owner.conversation.message("input").unwrap().delivery,
        MessageDelivery::Processed
    );
    owner.shutdown().unwrap();
}

#[test]
fn permission_queue_failure_retries_once_and_uncertain_write_is_not_approval_success() {
    let (_fixture, harness, mut owner) = running_fine(AgentRuntime::Codex, AgentRuntime::Claude);
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    let id = format!("{turn}:permission");
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::PermissionRequested {
            turn_key: turn.clone(),
            request_id: "permission".into(),
            tool_item_id: None,
            kind: "Read".into(),
            payload: json!({"file_path":"safe.txt"}),
        });
    tick(&mut owner, 1);
    peer.lock().unwrap().permission_failures = 1;
    assert_eq!(
        owner.approve("answer", &id, true),
        Err(CollaborationError::Busy)
    );
    assert!(peer.lock().unwrap().permissions.is_empty());
    assert_eq!(
        owner.state().unwrap().approvals[&id].payload["response_delivery"],
        "not_queued"
    );
    owner.approve("answer", &id, true).unwrap();
    owner.approve("answer", &id, true).unwrap();
    assert_eq!(peer.lock().unwrap().permissions.len(), 1);
    assert_eq!(
        owner.state().unwrap().approvals[&id].payload["response_delivery"],
        "queued"
    );
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::WriteCompleted {
            write_id: 1001,
            turn_key: Some(turn),
            outcome: WriteOutcome::Indeterminate {
                bytes_confirmed: 1,
                kind: std::io::ErrorKind::BrokenPipe,
            },
        });
    tick(&mut owner, 1);
    assert_eq!(
        owner.state().unwrap().approvals[&id].payload["response_delivery"],
        "reconcile"
    );
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    assert_eq!(
        owner.approve("answer", &id, true),
        Err(CollaborationError::InvalidTransition)
    );
    assert!(owner.can_stop());
    owner
        .control("close", owner.state().unwrap().version, "stop")
        .unwrap();
    assert!(owner.state().unwrap().approvals[&id].payload["invalidated"] == true);
}

#[test]
fn permission_write_id_does_not_settle_the_same_turns_pending_input_receipt() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let task = dispatch(&mut owner, &harness);
    tick(&mut owner, 2);
    let peer = harness.peer("worker");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    let input_write = peer.lock().unwrap().events.pop_front().unwrap();
    assert!(matches!(
        input_write,
        ChannelEvent::WriteCompleted { write_id: 1, .. }
    ));
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::PermissionRequested {
            turn_key: turn.clone(),
            request_id: "native-permission".into(),
            tool_item_id: None,
            kind: "Bash".into(),
            payload: json!({"command":"echo safe"}),
        });
    tick(&mut owner, 1);
    let record = owner
        .application
        .outbox_page(DeliveryState::Confirmed, None, 256)
        .unwrap()
        .items
        .into_iter()
        .find(|record| {
            record.message.task == task
                && record.message.kind == prismlab_application::MessageKind::Execute
        })
        .unwrap();
    assert!(
        owner.application.attempts(record.id).unwrap()[0]
            .receipt
            .is_none()
    );
    // Automatic mode answered the request itself, with its own write ID.
    let permission = format!("{turn}:native-permission");
    assert_eq!(
        harness.peer("worker").lock().unwrap().permissions,
        vec![(
            "native-permission".into(),
            ChannelPermissionDecision::AllowOnce
        )]
    );
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::WriteCompleted {
            write_id: 1001,
            turn_key: Some(turn),
            outcome: WriteOutcome::Written { bytes: 7 },
        });
    tick(&mut owner, 1);
    assert_eq!(
        owner.state().unwrap().approvals[&permission].payload["response_delivery"],
        "written"
    );
    assert!(
        owner.application.attempts(record.id).unwrap()[0]
            .receipt
            .is_none()
    );
    peer.lock().unwrap().events.push_back(input_write);
    tick(&mut owner, 1);
    assert!(
        matches!(owner.application.attempts(record.id).unwrap()[0].receipt,Some(prismlab_application::WriteReceipt::Written {bytes}) if bytes>7)
    );
    owner.shutdown().unwrap();
}

#[test]
fn explicit_coordinator_reselection_closes_the_idle_channel_before_profile_changes() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Codex, AgentRuntime::Claude);
    let old_session = owner
        .state()
        .unwrap()
        .coordinator
        .unwrap()
        .session_id
        .unwrap();
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    let version = owner.state().unwrap().version;
    owner
        .select_coordinator(
            "reselect",
            version,
            "main",
            vec!["worker".into()],
            ControlMode::Automatic,
        )
        .unwrap();
    assert_eq!(
        owner
            .application
            .session(&old_session)
            .unwrap()
            .current_attempt()
            .state,
        prismlab_application::SessionAttemptState::Closed
    );
    let mut main = owner.state().unwrap().instances.remove("main").unwrap();
    main.model = Some("a-new-synthetic-model".into());
    assert_eq!(owner.put_instance("edit-idle", 1, main).unwrap().version, 2);
    owner
        .send(
            "new-session",
            owner.state().unwrap().version,
            "new selection",
        )
        .unwrap();
    tick(&mut owner, 3);
    owner
        .select_coordinator(
            "reselect",
            version,
            "main",
            vec!["worker".into()],
            ControlMode::Automatic,
        )
        .unwrap();
    assert!(owner.active());
    assert_ne!(
        owner
            .state()
            .unwrap()
            .coordinator
            .unwrap()
            .session_id
            .unwrap(),
        old_session
    );
    owner.shutdown().unwrap();
}

#[test]
fn editing_only_executor_roster_keeps_the_idle_coordinator_session_and_live_authority() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Codex);
    let original = harness.peer("main");
    let session = original
        .lock()
        .unwrap()
        .context
        .as_ref()
        .unwrap()
        .session_id
        .clone();
    assert_eq!(
        owner.select_coordinator(
            "busy-roster",
            owner.state().unwrap().version,
            "main",
            vec![],
            ControlMode::Automatic
        ),
        Err(CollaborationError::CoordinatorLocked)
    );
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    for (command, executors) in [
        ("remove-worker", vec!["main".into()]),
        ("add-worker", vec!["worker".into()]),
    ] {
        let version = owner.state().unwrap().version;
        owner
            .select_coordinator(
                command,
                version,
                "main",
                executors.clone(),
                ControlMode::Automatic,
            )
            .unwrap();
        owner
            .select_coordinator(
                command,
                version,
                "main",
                executors.clone(),
                ControlMode::Automatic,
            )
            .unwrap();
        assert_eq!(
            owner
                .state()
                .unwrap()
                .coordinator
                .unwrap()
                .session_id
                .as_deref(),
            Some(session.as_str())
        );
        assert!(!original.lock().unwrap().closed);
        assert_eq!(
            owner.application.session(&session).unwrap().attempts.len(),
            1
        );
        owner
            .send(
                &format!("message-{command}"),
                owner.state().unwrap().version,
                "continue the same conversation",
            )
            .unwrap();
        tick(&mut owner, 3);
        let peer = harness.peer("main");
        assert!(Arc::ptr_eq(&peer, &original));
        let peer = peer.lock().unwrap();
        let context: Value = serde_json::from_str(
            peer.turns
                .last()
                .unwrap()
                .1
                .lines()
                .find_map(|line| line.strip_prefix("Current PrismLab turn context: "))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(context["approved_executors"], json!(executors));
        drop(peer);
        if !executors.iter().any(|id| id == "worker") {
            rejected_tool(
                &mut owner,
                &harness,
                "main",
                81,
                "lab_dispatch",
                json!({"instance_id":"worker", "requirements":requirement()}),
            );
        }
        harness.finish("main", ChannelTurnOutcome::Completed);
        tick(&mut owner, 1);
    }
    assert_eq!(original.lock().unwrap().turns.len(), 3);
    owner
        .select_coordinator(
            "real-switch",
            owner.state().unwrap().version,
            "worker",
            vec!["main".into()],
            ControlMode::Automatic,
        )
        .unwrap();
    assert!(original.lock().unwrap().closed);
    assert!(
        owner
            .state()
            .unwrap()
            .coordinator
            .unwrap()
            .session_id
            .is_none()
    );
    owner
        .send(
            "new-coordinator",
            owner.state().unwrap().version,
            "new selection",
        )
        .unwrap();
    tick(&mut owner, 3);
    let replacement = harness.peer("worker");
    assert_ne!(
        replacement
            .lock()
            .unwrap()
            .context
            .as_ref()
            .unwrap()
            .session_id,
        session
    );
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 1);
    let replacement_session = replacement
        .lock()
        .unwrap()
        .context
        .as_ref()
        .unwrap()
        .session_id
        .clone();
    owner
        .select_coordinator(
            "change-mode",
            owner.state().unwrap().version,
            "worker",
            vec!["main".into()],
            ControlMode::Fine,
        )
        .unwrap();
    // Same coordinator changing mode retains its session and closes the old process on tick.
    assert_eq!(
        owner.state().unwrap().coordinator.unwrap().session_id,
        Some(replacement_session)
    );
    tick(&mut owner, 1);
    assert!(replacement.lock().unwrap().closed);
    owner.shutdown().unwrap();
}
