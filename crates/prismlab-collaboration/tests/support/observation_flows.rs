//! Per-attempt channel/model observations (CONFIG DESIGN §6.2) over synthetic
//! channels. No external Agent is started and no model is called.

use super::*;
use prismlab_host::NativeModelReport;

/// The launch facts the factory reports, switchable between launches the
/// way a user switches the applied channel between restarts.
#[derive(Clone)]
struct ObservingFactory {
    harness: Harness,
    label: Arc<Mutex<String>>,
    reported: Arc<Mutex<Option<NativeModelReport>>>,
    fail: Arc<Mutex<bool>>,
}
impl ObservingFactory {
    fn new(harness: &Harness) -> Self {
        Self {
            harness: harness.clone(),
            label: Arc::new(Mutex::new("Channel A".into())),
            reported: Arc::new(Mutex::new(Some(NativeModelReport {
                reasoning_effort: None,
                model: Some("observed-a".into()),
                provider: Some("provider-a".into()),
            }))),
            fail: Arc::new(Mutex::new(false)),
        }
    }
    fn switch(&self, label: &str, model: Option<&str>) {
        *self.label.lock().unwrap() = label.into();
        *self.reported.lock().unwrap() = Some(NativeModelReport {
            reasoning_effort: None,
            model: model.map(Into::into),
            provider: None,
        });
    }
}
impl ChannelFactory for ObservingFactory {
    fn availability(&self, instance: &AgentInstance) -> Availability {
        FakeFactory(self.harness.clone()).availability(instance)
    }
    fn runtime_version(&self, instance: &AgentInstance) -> String {
        FakeFactory(self.harness.clone()).runtime_version(instance)
    }
    fn launch_observation(&self, instance: &AgentInstance, resume: bool) -> LaunchObservation {
        LaunchObservation {
            requested_effort: instance.reasoning_effort.clone(),
            source_kind: "direct_local".into(),
            attribution: ChannelAttribution::LabChannel,
            channel_id: Some("channel".into()),
            channel_version: Some(1),
            channel_label: Some(self.label.lock().unwrap().clone()),
            provider_label: Some("Synthetic provider".into()),
            protocol: Some("openai-responses".into()),
            base_host: Some("vendor.example".into()),
            channel_model: Some("channel-model".into()),
            requested_model: if resume {
                Some("channel-model".into())
            } else {
                instance.model.clone()
            },
            requested_provider: resume.then(|| "prismlab".into()),
            registered_resume_provider: None,
            extra_headers_configured: None,
        }
    }
    fn start(
        &mut self,
        context: &ChannelContext,
    ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        if *self.fail.lock().unwrap() {
            return Err(CollaborationError::Unsupported);
        }
        FakeFactory(self.harness.clone()).start(context)?;
        let peer = self.harness.0.lock().unwrap()[&context.attempt_id].clone();
        Ok(Box::new(ReportingChannel {
            inner: FakeChannel(peer),
            reported: self.reported.lock().unwrap().clone(),
        }))
    }
}

/// A synthetic channel whose handshake reported a fixed model selection.
struct ReportingChannel {
    inner: FakeChannel,
    reported: Option<NativeModelReport>,
}
impl NativeChannel for ReportingChannel {
    fn ready(&self) -> bool {
        self.inner.ready()
    }
    fn send_turn(&mut self, id: &str, text: &str) -> Result<u64, CollaborationError> {
        self.inner.send_turn(id, text)
    }
    fn interrupt(&mut self, id: &str) -> Result<u64, CollaborationError> {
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
        self.inner.poll(limit)
    }
    fn shutdown(&mut self) -> Result<ChannelShutdown, CollaborationError> {
        self.inner.shutdown()
    }
    fn native_model(&self) -> Option<NativeModelReport> {
        self.reported.clone()
    }
    fn tool_projection(&self) -> Option<prismlab_host::LaunchToolProjection> {
        Some(prismlab_host::LaunchToolProjection {
            lab_bridge: Some(prismlab_host::LabBridgeProjection::Configured),
            external_mcp: Some(prismlab_host::NativeToolProjection::Inherited),
            skills: Some(prismlab_host::NativeToolProjection::Inherited),
        })
    }
}

#[test]
fn worker_tool_facts_flow_from_launch_events_and_real_bridge_calls() {
    use prismlab_runtime::codex::McpStartupStatus;
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = ObservingFactory::new(&harness);
    let mut owner = fixture.owner_factory(Box::new(factory));
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Codex,
        ControlMode::Automatic,
    );
    owner
        .send(
            "user",
            owner.state().unwrap().version,
            "observe worker tools",
        )
        .unwrap();
    tick(&mut owner, 3);
    let task = dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let peer = harness.peer("worker");
    let context = peer.lock().unwrap().context.clone().unwrap();
    let run = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap()
        .task
        .runs()[0]
        .id
        .as_str()
        .to_owned();
    let initial = owner
        .conversation
        .run_tool_evidence(&task, &run)
        .unwrap()
        .unwrap();
    let frozen = owner
        .application
        .run_customization(&TaskId::new(&task).unwrap(), &run)
        .unwrap();
    assert_eq!(
        initial.attempts.len(),
        1,
        "coordinator is not a worker observation"
    );
    assert!(initial.attempts[0].evidence.projection.is_some());
    assert!(initial.attempts[0].evidence.mcp.is_none());
    assert!(initial.attempts[0].evidence.lab_bridge_first_call.is_none());
    let native = owner
        .application
        .session(&context.session_id)
        .unwrap()
        .native_session_id
        .unwrap();
    for identity in ["other-native", native.as_str()] {
        peer.lock()
            .unwrap()
            .events
            .push_back(ChannelEvent::McpStartupStatus {
                native_session: NativeSessionId::new(identity).unwrap(),
                name: if identity == native {
                    "docs"
                } else {
                    "foreign"
                }
                .into(),
                status: McpStartupStatus::Ready,
            });
    }
    tick(&mut owner, 1);
    let report = owner
        .conversation
        .run_tool_evidence(&task, &run)
        .unwrap()
        .unwrap();
    assert_eq!(
        report.attempts[0]
            .evidence
            .mcp
            .as_ref()
            .unwrap()
            .servers
            .len(),
        1
    );
    assert_eq!(
        report.attempts[0].evidence.mcp.as_ref().unwrap().servers[0].name,
        "docs"
    );
    // Handshake/catalogue calls are not tool invocations. Unknown names also
    // do not get published as trusted Lab tool names.
    for method in ["initialize", "tools/list"] {
        owner
            .bridge(
                &harness.token("worker"),
                json!({"jsonrpc":"2.0","id":101,"method":method}),
            )
            .unwrap();
    }
    rejected_tool(
        &mut owner,
        &harness,
        "worker",
        102,
        "not_a_lab_tool",
        json!({}),
    );
    assert!(
        owner
            .conversation
            .run_tool_evidence(&task, &run)
            .unwrap()
            .unwrap()
            .attempts[0]
            .evidence
            .lab_bridge_first_call
            .is_none()
    );
    tool(
        &mut owner,
        &harness,
        "worker",
        103,
        "lab_task_status",
        json!({"task_id":task}),
    );
    let first = owner
        .conversation
        .run_tool_evidence(&task, &run)
        .unwrap()
        .unwrap()
        .attempts[0]
        .evidence
        .lab_bridge_first_call
        .clone()
        .unwrap();
    assert_eq!(first.tool, "lab_task_status");
    assert_eq!(first.turn_id, peer.lock().unwrap().turns[0].0);
    tool(
        &mut owner,
        &harness,
        "worker",
        104,
        "lab_task_status",
        json!({"task_id":task}),
    );
    assert_eq!(
        owner
            .conversation
            .run_tool_evidence(&task, &run)
            .unwrap()
            .unwrap()
            .attempts[0]
            .evidence
            .lab_bridge_first_call
            .as_ref(),
        Some(&first)
    );
    // The old entry point remains usable; evidence never changes the frozen
    // configuration or grants a selected external MCP/Skill permission.
    assert_eq!(
        owner
            .application
            .run_customization(&TaskId::new(&task).unwrap(), &run)
            .unwrap(),
        frozen,
    );
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    owner.shutdown().unwrap();
}

fn observed(fixture: &Fixture, factory: &ObservingFactory) -> ProjectController {
    let mut owner = fixture.owner_factory(Box::new(factory.clone()));
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .send("first-user", owner.state().unwrap().version, "observe")
        .unwrap();
    tick(&mut owner, 3);
    owner
}

fn main_context(harness: &Harness) -> ChannelContext {
    harness
        .peer("main")
        .lock()
        .unwrap()
        .context
        .clone()
        .unwrap()
}

#[test]
fn pi_skill_catalogue_events_are_bound_to_the_confirmed_attempt_not_to_the_task_name() {
    use prismlab_host::{NativeSkillEntry, NativeSkillsFailure, NativeSkillsReport};
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Catalog("pi".into()),
        ControlMode::Automatic,
    );
    owner
        .send(
            "pi-user",
            owner.state().unwrap().version,
            "inspect listed skills",
        )
        .unwrap();
    tick(&mut owner, 3);
    let task = dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let context = harness
        .peer("worker")
        .lock()
        .unwrap()
        .context
        .clone()
        .unwrap();
    let native = owner
        .application
        .session(&context.session_id)
        .unwrap()
        .native_session_id
        .unwrap();
    let run = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap()
        .task
        .runs()[0]
        .id
        .as_str()
        .to_owned();
    harness
        .peer("worker")
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::PiSkillsReported {
            native_session: NativeSessionId::new("foreign-native").unwrap(),
            report: NativeSkillsReport::Failed {
                reason: NativeSkillsFailure::RequestFailed,
            },
        });
    tick(&mut owner, 1);
    assert!(
        owner
            .conversation
            .run_tool_evidence(&task, &run)
            .unwrap()
            .is_none()
    );
    let report = NativeSkillsReport::Reported {
        entries: vec![NativeSkillEntry {
            name: "review".into(),
            scope: None,
            origin: None,
        }],
        truncated: false,
    };
    harness
        .peer("worker")
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::PiSkillsReported {
            native_session: NativeSessionId::new(native).unwrap(),
            report: report.clone(),
        });
    tick(&mut owner, 1);
    let evidence = owner
        .conversation
        .run_tool_evidence(&task, &run)
        .unwrap()
        .unwrap();
    assert_eq!(evidence.attempts.len(), 1);
    assert_eq!(evidence.attempts[0].attempt_id, context.attempt_id);
    assert_eq!(
        evidence.attempts[0]
            .evidence
            .skills
            .as_ref()
            .unwrap()
            .report,
        report
    );
    assert!(
        evidence.attempts[0]
            .evidence
            .lab_bridge_first_call
            .is_none()
    );
    assert!(evidence.attempts[0].evidence.mcp.is_none());
    owner.shutdown().unwrap();
}

#[test]
fn retrying_an_unconfirmed_zero_input_session_records_its_new_projection() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = ObservingFactory::new(&harness);
    let mut owner = fixture.owner_factory(Box::new(factory.clone()));
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner.autostart_coordinator().unwrap();
    let initial = main_context(&harness);
    harness.peer("main").lock().unwrap().events.clear();
    owner.shutdown().unwrap();
    drop(owner);
    let mut owner = fixture.owner_factory(Box::new(factory));
    owner.autostart_coordinator().unwrap();
    let retry = main_context(&harness);
    assert_ne!(retry.session_id, initial.session_id);
    assert_ne!(retry.attempt_id, initial.attempt_id);
    assert!(retry.resume_native.is_none());
    let initial_observations = owner
        .conversation
        .attempt_observations(&initial.session_id)
        .unwrap();
    let retry_observations = owner
        .conversation
        .attempt_observations(&retry.session_id)
        .unwrap();
    assert_eq!(initial_observations.len(), 1);
    assert_eq!(retry_observations.len(), 1);
    assert!(
        initial_observations
            .iter()
            .chain(retry_observations.iter())
            .all(|o| o.tool_evidence.as_ref().unwrap().projection.is_some())
    );
    assert!(
        initial_observations
            .iter()
            .chain(retry_observations.iter())
            .all(|o| o.tool_evidence.as_ref().unwrap().mcp.is_none())
    );
    owner.shutdown().unwrap();
}

#[test]
fn each_attempt_keeps_its_own_observation_and_a_resume_appends_one() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = ObservingFactory::new(&harness);
    let mut owner = observed(&fixture, &factory);
    let first = main_context(&harness);
    // The factory's facts reach `start` unchanged in the context.
    assert_eq!(first.launch.channel_label.as_deref(), Some("Channel A"));
    let records = owner
        .conversation
        .attempt_observations(&first.session_id)
        .unwrap();
    assert_eq!(records.len(), 1);
    let created = records[0].clone();
    assert_eq!(created.attempt_id, first.attempt_id);
    assert_eq!(created.instance_id, "main");
    assert_eq!(created.runtime, AgentRuntime::Codex);
    assert_eq!(created.runtime_version, "synthetic-1");
    assert!(!created.resumed && created.task_id.is_none());
    assert_eq!(created.launch.attribution, ChannelAttribution::LabChannel);
    assert_eq!(created.launch.requested_provider, None);
    assert!(created.observed_at_ms.is_some());
    // Confirmed with what the handshake reported, apart from the request.
    assert!(created.confirmed && created.confirmed_at_ms.is_some());
    assert_eq!(created.observed_model.as_deref(), Some("observed-a"));
    assert_eq!(created.observed_provider.as_deref(), Some("provider-a"));
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    // The user switches channels: earlier records are not rewritten.
    factory.switch("Channel B", Some("observed-b"));
    tick(&mut owner, 2);
    assert_eq!(
        owner
            .conversation
            .attempt_observation(&first.attempt_id)
            .unwrap(),
        Some(created.clone())
    );
    owner.shutdown().unwrap();
    drop(owner);
    let mut owner = fixture.owner_factory(Box::new(factory.clone()));
    owner.autostart_coordinator().unwrap();
    tick(&mut owner, 3);
    let resumed = main_context(&harness);
    assert_eq!(resumed.session_id, first.session_id);
    assert_eq!(
        resumed.launch.requested_provider.as_deref(),
        Some("prismlab")
    );
    let records = owner
        .conversation
        .attempt_observations(&first.session_id)
        .unwrap();
    assert_eq!(records.len(), 2, "a resume appends its own attempt");
    assert_eq!(records[0], created);
    let appended = &records[1];
    assert_eq!(appended.attempt_id, resumed.attempt_id);
    assert!(appended.resumed && appended.confirmed);
    assert_eq!(appended.launch.channel_label.as_deref(), Some("Channel B"));
    assert_eq!(
        appended.launch.requested_model.as_deref(),
        Some("channel-model")
    );
    assert_eq!(appended.observed_model.as_deref(), Some("observed-b"));
    assert_eq!(appended.observed_provider, None);
    // A repeated confirmation of the same attempt keeps the first facts.
    owner
        .conversation
        .confirm_attempt(&resumed.attempt_id, Some("late"), Some("late"), Some(1))
        .unwrap();
    assert_eq!(
        owner
            .conversation
            .attempt_observation(&resumed.attempt_id)
            .unwrap()
            .as_ref(),
        Some(appended)
    );
}

#[test]
fn a_failed_launch_and_a_worker_launch_are_recorded_as_observed() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = ObservingFactory::new(&harness);
    *factory.reported.lock().unwrap() = None;
    let mut owner = observed(&fixture, &factory);
    let main = main_context(&harness);
    let created = owner
        .conversation
        .attempt_observation(&main.attempt_id)
        .unwrap()
        .unwrap();
    // A handshake that reported nothing is confirmed without a model.
    assert!(created.confirmed);
    assert_eq!(
        (created.observed_model, created.observed_provider),
        (None, None)
    );
    let task = dispatch(&mut owner, &harness);
    tick(&mut owner, 3);
    let worker = harness
        .peer("worker")
        .lock()
        .unwrap()
        .context
        .clone()
        .unwrap();
    let record = owner
        .conversation
        .attempt_observation(&worker.attempt_id)
        .unwrap()
        .unwrap();
    assert_eq!(record.instance_id, "worker");
    assert_eq!(record.task_id.as_deref(), Some(task.as_str()));
    assert!(record.run_id.is_some());
    owner.shutdown().unwrap();
    drop(owner);
    // A start that fails still leaves the launch it attempted, unconfirmed:
    // an idle coordinator whose cold resume is refused by the factory.
    let fixture = Fixture::new();
    let harness = Harness::default();
    let factory = ObservingFactory::new(&harness);
    let mut owner = observed(&fixture, &factory);
    let main = main_context(&harness);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    owner.shutdown().unwrap();
    drop(owner);
    *factory.fail.lock().unwrap() = true;
    let mut owner = fixture.owner_factory(Box::new(factory.clone()));
    owner.autostart_coordinator().unwrap();
    let session = owner.application.session(&main.session_id).unwrap();
    let failed = session.current_attempt().id.clone();
    assert_ne!(failed, main.attempt_id);
    let record = owner
        .conversation
        .attempt_observation(&failed)
        .unwrap()
        .expect("the attempted launch is recorded");
    assert!(record.resumed && !record.confirmed);
    assert_eq!(record.observed_model, None);
    // Display facts that are not bounded single-line text are dropped.
    let mut odd = record.clone();
    odd.attempt_id = "attempt-odd".into();
    odd.launch.channel_label = Some("line\nbreak".into());
    odd.launch.source_kind = String::new();
    owner.conversation.record_attempt(&odd).unwrap();
    let stored = owner
        .conversation
        .attempt_observation("attempt-odd")
        .unwrap()
        .unwrap();
    assert_eq!(stored.launch.channel_label, None);
    assert_eq!(stored.launch.source_kind, "unknown");
    // The same attempt with other facts is refused, not overwritten.
    odd.launch.channel_label = Some("other".into());
    assert_eq!(
        owner.conversation.record_attempt(&odd),
        Err(CollaborationError::IdempotencyConflict)
    );
    let mut replay = record.clone();
    replay.observed_at_ms = Some(1);
    owner.conversation.record_attempt(&replay).unwrap();
    assert_eq!(
        owner.conversation.attempt_observation(&failed).unwrap(),
        Some(record)
    );
    assert_eq!(
        owner
            .conversation
            .attempt_observation("attempt-never")
            .unwrap(),
        None
    );
}
