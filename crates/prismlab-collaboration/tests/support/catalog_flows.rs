//! Catalog (ACP) runtimes in the collaboration engine: persisted identity,
//! coordinator eligibility and Agents without exact session restoration.
//! Synthetic channels only; no Agent is started and no model is called.

use super::*;

const EXECUTOR_ONLY: &str = "acp-no-tools";
const NO_RESUME: &str = "acp-no-resume";

/// Catalog runtimes as the Web factory reports them: Automatic only, an
/// entry without Lab tools only executes, one without `session/load` cannot
/// be restored exactly.
struct CatalogFactory(Harness);
impl ChannelFactory for CatalogFactory {
    fn availability(&self, instance: &AgentInstance) -> Availability {
        FakeFactory(self.0.clone()).availability(instance)
    }
    fn runtime_version(&self, _: &AgentInstance) -> String {
        "synthetic-acp-1".into()
    }
    fn supports_mode(&self, instance: &AgentInstance, mode: ControlMode) -> bool {
        mode == ControlMode::Automatic || instance.runtime.catalog_id().is_none()
    }
    fn can_coordinate(&self, instance: &AgentInstance) -> bool {
        instance.runtime.catalog_id() != Some(EXECUTOR_ONLY)
    }
    fn exact_resume(&self, instance: &AgentInstance) -> bool {
        instance.runtime.catalog_id() != Some(NO_RESUME)
    }
    fn start(
        &mut self,
        context: &ChannelContext,
    ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        // The real resolver refuses a load for such an Agent before spawning.
        if context.resume_native.is_some() && !self.exact_resume(&context.instance) {
            return Err(CollaborationError::Unsupported);
        }
        FakeFactory(self.0.clone()).start(context)
    }
}

fn catalog(id: &str) -> AgentRuntime {
    AgentRuntime::parse(id).unwrap()
}

fn catalog_owner(main: &str) -> (Fixture, Harness, ProjectController) {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner_factory(Box::new(CatalogFactory(harness.clone())));
    configured(
        &mut owner,
        catalog(main),
        AgentRuntime::Codex,
        ControlMode::Automatic,
    );
    (fixture, harness, owner)
}

fn first_turn(owner: &mut ProjectController, harness: &Harness) -> ChannelContext {
    owner
        .send("first", owner.state().unwrap().version, "hello")
        .unwrap();
    tick(owner, 3);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(owner, 2);
    harness
        .peer("main")
        .lock()
        .unwrap()
        .context
        .clone()
        .unwrap()
}

#[test]
fn runtime_identity_keeps_its_plain_string_form_and_rejects_bad_ids() {
    for (text, runtime) in [
        ("\"codex\"", AgentRuntime::Codex),
        ("\"claude\"", AgentRuntime::Claude),
        ("\"opencode\"", AgentRuntime::Catalog("opencode".into())),
        ("\"grok-build\"", AgentRuntime::Catalog("grok-build".into())),
    ] {
        let parsed: AgentRuntime = serde_json::from_str(text).unwrap();
        assert_eq!(parsed, runtime);
        assert_eq!(serde_json::to_string(&parsed).unwrap(), text);
        assert_eq!(format!("\"{parsed}\""), text);
    }
    assert_eq!(AgentRuntime::Claude.catalog_id(), None);
    assert_eq!(catalog("kimi").catalog_id(), Some("kimi"));
    assert_eq!(catalog("kimi").as_str(), "kimi");
    for bad in [
        "\"\"",
        "\"Codex\"",
        "\"has space\"",
        "\"../x\"",
        "\"-lead\"",
        "1",
        "{\"catalog\":\"x\"}",
    ] {
        assert!(serde_json::from_str::<AgentRuntime>(bad).is_err(), "{bad}");
    }
    assert!(AgentRuntime::parse(&"a".repeat(81)).is_none());
    assert!(AgentRuntime::parse(&"a".repeat(80)).is_some());
}

#[test]
fn a_stored_state_with_legacy_and_unlisted_runtimes_still_opens() {
    let fixture = Fixture::new();
    let path = fixture.root.join("private/catalog-legacy.sqlite");
    // A v3 store upgrades through v4/v5; its runtime strings are unchanged.
    let db = legacy_conversation(&path, 3, &[]);
    let mut state = serde_json::to_value(LabState::new("project".into())).unwrap();
    for (id, runtime) in [
        ("old-codex", "codex"),
        ("old-claude", "claude"),
        ("retired", "retired-custom-acp"),
    ] {
        state["instances"][id] = json!({"instance_id":id,"version":1,"label":id,
            "runtime":runtime,"model":null});
    }
    db.execute(
        "UPDATE lab_state SET state=?1 WHERE singleton=1",
        [state.to_string()],
    )
    .unwrap();
    drop(db);
    let store = ConversationStore::open(&path, "project").unwrap();
    let instances = store.state().unwrap().instances;
    assert_eq!(instances["old-codex"].runtime, AgentRuntime::Codex);
    assert_eq!(instances["old-claude"].runtime, AgentRuntime::Claude);
    assert_eq!(
        instances["retired"].runtime,
        AgentRuntime::Catalog("retired-custom-acp".into())
    );
}

#[test]
fn a_catalog_coordinator_registers_its_session_under_the_catalog_runtime() {
    let (_fixture, harness, mut owner) = catalog_owner("opencode");
    let context = first_turn(&mut owner, &harness);
    assert_eq!(context.instance.runtime, catalog("opencode"));
    let record = owner.application.session(&context.session_id).unwrap();
    assert_eq!(record.intent.runtime, "opencode");
    assert_eq!(
        record.native_session_id.as_deref(),
        Some(format!("native-{}", context.session_id).as_str())
    );
    assert!(owner.can_coordinate(&owner.state().unwrap().instances["main"]));
    // Fine is refused up front for a catalog Agent, never downgraded to Automatic.
    assert_eq!(
        owner.select_coordinator(
            "fine",
            owner.state().unwrap().version,
            "main",
            vec!["worker".into()],
            ControlMode::Fine,
        ),
        Err(CollaborationError::Unsupported)
    );
    assert_eq!(owner.state().unwrap().mode, ControlMode::Automatic);
}

#[test]
fn an_agent_without_lab_tools_executes_but_cannot_coordinate() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner_factory(Box::new(CatalogFactory(harness.clone())));
    for (id, runtime) in [("tools-less", EXECUTOR_ONLY), ("lead", "kimi")] {
        owner
            .put_instance(
                &format!("put-{id}"),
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
                    runtime: catalog(runtime),
                    model: None,
                    role_description: None,
                    profile: None,
                },
            )
            .unwrap();
    }
    let version = owner.state().unwrap().version;
    assert_eq!(
        owner.select_coordinator(
            "tools-less-lead",
            version,
            "tools-less",
            vec![],
            ControlMode::Automatic
        ),
        Err(CollaborationError::Unsupported)
    );
    assert!(owner.state().unwrap().coordinator.is_none());
    assert!(!owner.can_coordinate(&owner.state().unwrap().instances["tools-less"]));
    owner
        .select_coordinator(
            "kimi-lead",
            version,
            "lead",
            vec!["tools-less".into()],
            ControlMode::Automatic,
        )
        .unwrap();
    assert_eq!(owner.state().unwrap().executor_ids, ["tools-less"]);
}

#[test]
fn without_exact_restoration_nothing_restarts_or_resumes_without_the_user() {
    let (fixture, harness, mut owner) = catalog_owner(NO_RESUME);
    let first = first_turn(&mut owner, &harness);
    let mut main = owner.state().unwrap().instances["main"].clone();
    main.model = Some("next-model".into());
    let version = main.version;
    owner.put_instance("model", version, main).unwrap();
    let view = owner
        .instance_restarts()
        .unwrap()
        .into_iter()
        .find(|view| view.instance_id == "main")
        .unwrap();
    let pending = view.pending.unwrap();
    assert!(!pending.exact_resume);
    assert!(!pending.fresh_process);
    assert!(
        pending
            .launch_blocked
            .unwrap()
            .contains("新建会话并附交接材料")
    );
    let input = RestartInput {
        expected_instance_version: pending.instance_version.parse().unwrap(),
        target_revision: pending.revision.parse().unwrap(),
        when: RestartWhen::Now,
    };
    let request = owner
        .restart_instance("restart-now", "main", input)
        .unwrap();
    assert_eq!(request.state, RestartState::Blocked);
    assert!(request.reason.unwrap().contains("须你确认"));
    // The original process keeps running; no second process was started.
    assert_eq!(harness.0.lock().unwrap().len(), 1);
    assert!(!harness.peer("main").lock().unwrap().closed);
    // After a stop and reopen the conversation is not resumed in place.
    owner.shutdown().unwrap();
    drop(owner);
    let mut owner = fixture.owner_factory(Box::new(CatalogFactory(harness.clone())));
    owner.autostart_coordinator().unwrap();
    assert_eq!(harness.0.lock().unwrap().len(), 1);
    let process = owner.coordinator_process().unwrap().unwrap();
    assert!(process.reason.unwrap().contains("不能精确恢复"));
    let item = owner
        .recovery_items()
        .unwrap()
        .into_iter()
        .find(|item| item.session_id == first.session_id)
        .unwrap();
    assert!(!item.can_resume && item.can_start_new);
    assert!(item.reason.contains("新建会话并附交接材料"));
    let resume = SessionRecoveryRequest {
        session_id: first.session_id.clone(),
        action: RecoveryAction::ResumeOriginal,
        process_stopped: true,
        effects_checked: true,
        reason: "try the original".into(),
    };
    let version = owner.state().unwrap().version;
    assert_eq!(
        owner.recover_session("resume-original", version, resume.clone()),
        Err(CollaborationError::InvalidTransition)
    );
    // The user's explicit new-session decision is the only way forward.
    owner
        .recover_session(
            "new-session",
            version,
            SessionRecoveryRequest {
                action: RecoveryAction::NewCoordinatorSession,
                reason: "continue with a handoff".into(),
                ..resume
            },
        )
        .unwrap();
    assert_eq!(owner.state().unwrap().coordinator.unwrap().session_id, None);
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    let version = owner.state().unwrap().version;
    owner
        .send("continue-after-recovery", version, "Continue after handoff")
        .unwrap();
    tick(&mut owner, 3);
    let next = harness
        .peer("main")
        .lock()
        .unwrap()
        .context
        .clone()
        .unwrap();
    assert_ne!(next.session_id, first.session_id);
    assert!(next.resume_native.is_none());
    let turns = harness.peer("main").lock().unwrap().turns.clone();
    assert!(
        turns
            .iter()
            .any(|(_, text)| text.contains("恢复后的 Lab 工作上下文"))
    );
}
