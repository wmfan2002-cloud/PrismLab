//! Rule dispatch crosses the real controller, bridge and synthetic native channel.
use super::*;
use prismlab_application::{
    Command, DispatchRuleDefinition, DispatchRuleRef, Role, RunSideEffectCheckInput,
    RunTerminalState, SideEffectConclusion, TaskExecutionPolicyInput,
};

type AvailabilityMap = Arc<Mutex<BTreeMap<String, &'static str>>>;
struct RuleFactory {
    harness: Harness,
    statuses: AvailabilityMap,
}
impl ChannelFactory for RuleFactory {
    fn availability(&self, instance: &AgentInstance) -> Availability {
        Availability {
            availability: self
                .statuses
                .lock()
                .unwrap()
                .get(&instance.instance_id)
                .copied()
                .unwrap_or("available"),
            detail: Some("Synthetic availability observation".into()),
        }
    }
    fn start(
        &mut self,
        context: &ChannelContext,
    ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        FakeFactory(self.harness.clone()).start(context)
    }
}

fn setup(mode: ControlMode) -> (Fixture, Harness, ProjectController, AvailabilityMap) {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let statuses = AvailabilityMap::default();
    let mut owner = fixture.owner_factory(Box::new(RuleFactory {
        harness: harness.clone(),
        statuses: statuses.clone(),
    }));
    configured(&mut owner, AgentRuntime::Claude, AgentRuntime::Claude, mode);
    let mut worker = owner.state().unwrap().instances["worker"].clone();
    worker.profile = Some(json!({"synthetic":"original"}));
    worker.model = Some("model-original".into());
    owner
        .put_instance("worker-profile", worker.version, worker)
        .unwrap();
    owner
        .put_instance(
            "backup",
            0,
            AgentInstance {
                reasoning_effort: None,
                service_tier: None,
                fast_mode: None,
                ultracode: None,
                reasoning_native_reset: false,
                instance_id: "backup".into(),
                version: 0,
                label: "Approved backup".into(),
                runtime: AgentRuntime::Codex,
                model: None,
                role_description: None,
                profile: Some(json!({"synthetic":true})),
            },
        )
        .unwrap();
    owner
        .select_coordinator(
            "roster",
            owner.state().unwrap().version,
            "main",
            vec!["worker".into(), "backup".into()],
            mode,
        )
        .unwrap();
    owner
        .put_dispatch_rule(
            "rule",
            "evidence",
            0,
            DispatchRuleDefinition {
                name: "Evidence work".into(),
                primary_instance_id: "worker".into(),
                fallback_instance_ids: vec!["backup".into()],
                allow_pre_start_fallback: true,
            },
        )
        .unwrap();
    (fixture, harness, owner, statuses)
}

fn create(owner: &mut ProjectController, retries: u32) -> TaskId {
    let id = TaskId::new("governed-task").unwrap();
    user_task_command(
        owner,
        "create-governed",
        id.as_str(),
        Command::Create {
            coordinator: Some("main".into()),
            requirements: serde_json::from_value(requirement()).unwrap(),
        },
    );
    owner
        .set_execution_policy(
            "policy",
            &id,
            1,
            0,
            TaskExecutionPolicyInput {
                tools: None,
                rule_ref: Some(reference()),
                authorized_retry_limit: retries,
                per_run_max_turns: Some(2),
            },
        )
        .unwrap();
    id
}
fn reference() -> DispatchRuleRef {
    DispatchRuleRef {
        rule_id: "evidence".into(),
        version: "1".into(),
    }
}
fn request(
    owner: &ProjectController,
    task: &TaskId,
    explicit: Option<&str>,
    check: Option<&str>,
) -> GovernedDispatchRequest {
    let preview = owner
        .dispatch_rule_preview(task.as_str(), 1, explicit)
        .unwrap();
    assert_eq!(preview.status, "selected", "{preview:?}");
    GovernedDispatchRequest {
        task_id: task.as_str().into(),
        expected_version: preview.expected_version.parse().unwrap(),
        revision: 1,
        reason: "Confirm this exact run".into(),
        expected_selection: preview.selection.unwrap(),
        side_effect_check_id: check.map(str::to_owned),
    }
}
fn start_main(owner: &mut ProjectController) {
    owner
        .send(
            "start-main",
            owner.state().unwrap().version,
            "Plan within the approved task rules",
        )
        .unwrap();
    tick(owner, 3);
}
fn error_tool(
    owner: &mut ProjectController,
    harness: &Harness,
    id: i64,
    name: &str,
    args: Value,
) -> Value {
    let response = owner.bridge(&harness.token("main"), json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})).unwrap().unwrap();
    assert_eq!(response["result"]["isError"], true, "{response}");
    response
}

#[test]
fn known_unavailability_allows_only_the_approved_fallback_but_unknown_or_common_blockers_do_not() {
    let (_fixture, _harness, mut owner, statuses) = setup(ControlMode::Automatic);
    let task = create(&mut owner, 0);
    statuses.lock().unwrap().insert("worker".into(), "missing");
    let fallback = owner.dispatch_rule_preview(task.as_str(), 1, None).unwrap();
    assert_eq!(fallback.selection.unwrap().instance.instance_id, "backup");
    assert_eq!(fallback.candidates[0].status, "confirmed_unavailable");
    statuses
        .lock()
        .unwrap()
        .insert("worker".into(), "needs_check");
    let unknown = owner.dispatch_rule_preview(task.as_str(), 1, None).unwrap();
    assert_eq!(unknown.status, "needs_check");
    assert!(unknown.selection.is_none());
    assert_eq!(unknown.candidates.len(), 1);
    statuses
        .lock()
        .unwrap()
        .insert("worker".into(), "unsupported");
    let incompatible = owner.dispatch_rule_preview(task.as_str(), 1, None).unwrap();
    assert_eq!(
        incompatible.selection.unwrap().instance.instance_id,
        "backup"
    );
    assert_eq!(incompatible.candidates[0].status, "incompatible");
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    let paused = owner.dispatch_rule_preview(task.as_str(), 1, None).unwrap();
    assert_eq!(paused.status, "common_blocked");
    assert!(paused.candidates.is_empty());
    assert!(paused.selection.is_none());
    owner.shutdown().unwrap();
}

#[test]
fn exact_user_dispatch_preserves_rule_native_configuration_and_budget_without_a_template() {
    let (_fixture, harness, mut owner, _) = setup(ControlMode::Automatic);
    let task = create(&mut owner, 0);
    let first = request(&owner, &task, None, None);
    assert_eq!(
        owner.dispatch_task(
            "old-entry",
            TaskDispatchRequest {
                task_id: task.as_str().into(),
                expected_version: first.expected_version,
                revision: 1,
                instance_id: "worker".into(),
                reason: "cannot bypass policy".into()
            }
        ),
        Err(CollaborationError::ExecutionPolicyRequired)
    );
    let mut changed = owner.state().unwrap().instances["worker"].clone();
    changed.model = Some("model-approved".into());
    owner
        .put_instance("model-before-preview", changed.version, changed)
        .unwrap();
    assert_eq!(
        owner.dispatch_task_by_rule("stale-choice", first),
        Err(CollaborationError::ConfigurationChanged)
    );
    assert!(
        owner
            .application
            .task(&task)
            .unwrap()
            .task
            .runs()
            .is_empty()
    );
    let exact = request(&owner, &task, None, None);
    let receipt = owner
        .dispatch_task_by_rule("dispatch-exact", exact.clone())
        .unwrap();
    let mut future = owner.state().unwrap().instances["worker"].clone();
    future.model = Some("model-future".into());
    owner
        .put_instance("model-after-dispatch", future.version, future)
        .unwrap();
    assert_eq!(
        owner
            .dispatch_task_by_rule("dispatch-exact", exact)
            .unwrap(),
        receipt
    );
    tick(&mut owner, 4);
    let context = harness
        .peer("worker")
        .lock()
        .unwrap()
        .context
        .clone()
        .unwrap();
    assert_eq!(context.instance.model.as_deref(), Some("model-approved"));
    let stored = owner
        .application
        .run_dispatch_selection(&task, &receipt.run_id)
        .unwrap()
        .unwrap();
    assert_eq!(stored.actor.role, Role::User);
    assert_eq!(stored.approval.selection.rule_ref, Some(reference()));
    let budget = owner
        .application
        .run_customization(&task, &receipt.run_id)
        .unwrap();
    assert!(budget.execution_snapshot.is_none());
    assert_eq!(budget.authorized_turn_limit, Some(2));
    assert_eq!(budget.admitted_turns, 1);
    owner.shutdown().unwrap();
}

#[test]
fn a_single_user_override_does_not_expand_the_coordinators_rule_candidates() {
    let (_fixture, harness, mut owner, _) = setup(ControlMode::Automatic);
    let task = create(&mut owner, 0);
    start_main(&mut owner);
    error_tool(
        &mut owner,
        &harness,
        30,
        "lab_dispatch_preview",
        json!({"task_id":task.as_str(),"revision":1,"instance_id":"backup"}),
    );
    assert!(
        owner
            .application
            .task(&task)
            .unwrap()
            .task
            .runs()
            .is_empty()
    );
    let explicit = request(&owner, &task, Some("backup"), None);
    assert!(explicit.expected_selection.rule_ref.is_none());
    let receipt = owner
        .dispatch_task_by_rule("user-override", explicit)
        .unwrap();
    assert_eq!(
        owner
            .application
            .task_execution_policy(&task)
            .unwrap()
            .policy
            .unwrap()
            .rule_ref,
        Some(reference())
    );
    assert_eq!(
        owner
            .application
            .run_dispatch_selection(&task, &receipt.run_id)
            .unwrap()
            .unwrap()
            .approval
            .selection
            .instance
            .instance_id,
        "backup"
    );
    owner.shutdown().unwrap();
}

#[test]
fn fine_rule_task_creation_and_exact_user_confirmation_reach_the_real_dispatch_path() {
    let (_fixture, harness, mut owner, _) = setup(ControlMode::Fine);
    start_main(&mut owner);
    owner
        .write_project_material(
            "source",
            "source",
            None,
            prismlab_application::MaterialDraft {
                title: "Approved evidence".into(),
                category: "report".into(),
                tags: vec![],
                content: prismlab_application::MaterialSource::Markdown {
                    text: "Fixed evidence for this task".into(),
                },
                change_note: "Initial evidence".into(),
                origin: None,
                inputs: vec![],
            },
        )
        .unwrap();
    let list = tool(
        &mut owner,
        &harness,
        "main",
        30,
        "lab_dispatch_rules",
        json!({}),
    );
    assert_eq!(list["items"][0]["rule_id"], "evidence");
    let proposed = tool(
        &mut owner,
        &harness,
        "main",
        31,
        "lab_dispatch_rule_task",
        json!({"rule_ref":reference(),"requirements":requirement(),"inputs":[{"material_id":"source","version":"1"}]}),
    );
    let task = TaskId::new(proposed["task_id"].as_str().unwrap()).unwrap();
    let id = proposed["approval_id"].as_str().unwrap();
    assert_eq!(proposed["state"], "awaiting_approval");
    assert!(
        owner
            .application
            .task(&task)
            .unwrap()
            .task
            .runs()
            .is_empty()
    );
    assert_eq!(
        owner
            .application
            .task_execution_policy(&task)
            .unwrap()
            .policy
            .unwrap()
            .authorized_retry_limit,
        0
    );
    let proposal = owner.state().unwrap().approvals[id].clone();
    let config = owner.approval_configuration(&proposal).unwrap();
    let selected = config.proposed_selection.unwrap();
    assert_eq!(config.dispatch_preview.unwrap().status, "selected");
    assert_eq!(
        owner.approve("missing-choice", id, true),
        Err(CollaborationError::ConfigurationConfirmationRequired)
    );
    let mut wrong = selected.clone();
    wrong.instance.version = "999".into();
    assert_eq!(
        owner.approve_governed_dispatch("wrong-choice", id, true, Some(wrong)),
        Err(CollaborationError::ConfigurationChanged)
    );
    owner
        .approve_governed_dispatch("exact-approval", id, true, Some(selected.clone()))
        .unwrap();
    owner
        .approve_governed_dispatch("exact-approval", id, true, Some(selected))
        .unwrap();
    let run = owner.application.task(&task).unwrap().task.runs()[0]
        .id
        .as_str()
        .to_owned();
    assert_eq!(
        owner
            .application
            .run_dispatch_selection(&task, &run)
            .unwrap()
            .unwrap()
            .actor
            .role,
        Role::User
    );
    tick(&mut owner, 4);
    let context = harness
        .peer("worker")
        .lock()
        .unwrap()
        .context
        .clone()
        .unwrap();
    assert_eq!(context.mode, ControlMode::Fine);
    assert!(context.restricted_builtin_tools.is_some());
    let inputs = owner.task_materials(task.as_str()).unwrap();
    assert_eq!(inputs.runs[0].inputs[0].material_id, "source");
    assert_eq!(inputs.runs[0].inputs[0].version, "1");
    assert!(inputs.runs[0].inputs[0].delivered_turn_id.is_some());
    owner.shutdown().unwrap();
}

#[test]
fn automatic_retries_need_a_finished_run_effect_check_and_remaining_user_allowance() {
    let (_fixture, harness, mut owner, _) = setup(ControlMode::Automatic);
    let task = create(&mut owner, 1);
    start_main(&mut owner);
    let version = owner.application.task(&task).unwrap().version;
    let first = tool(
        &mut owner,
        &harness,
        "main",
        40,
        "lab_dispatch_by_rule",
        json!({"task_id":task.as_str(),"revision":1,"expected_version":version.to_string(),"reason":"initial governed work"}),
    );
    let run = first["run_id"].as_str().unwrap().to_owned();
    tick(&mut owner, 4);
    let check = RunSideEffectCheckInput {
        check_id: "effects-1".into(),
        run_id: run.clone(),
        observed_terminal_state: RunTerminalState::Failed,
        conclusion: SideEffectConclusion::SafeToRetry,
        evidence: vec!["Inspected synthetic output and confirmed no remaining writer".into()],
    };
    assert!(
        owner
            .record_side_effect_check(
                "premature",
                &task,
                owner.application.task(&task).unwrap().version,
                check.clone()
            )
            .is_err()
    );
    harness.finish("worker", ChannelTurnOutcome::Failed);
    tick(&mut owner, 4);
    assert_eq!(
        owner.application.task(&task).unwrap().task.runs()[0].exit,
        Some(prismlab_domain::RunExit::Failed)
    );
    let mut check_args = json!(check);
    check_args["task_id"] = json!(task.as_str());
    check_args["expected_version"] =
        json!(owner.application.task(&task).unwrap().version.to_string());
    tool(
        &mut owner,
        &harness,
        "main",
        43,
        "lab_record_side_effect_check",
        check_args,
    );
    let version = owner.application.task(&task).unwrap().version;
    let retry = tool(
        &mut owner,
        &harness,
        "main",
        41,
        "lab_dispatch_by_rule",
        json!({"task_id":task.as_str(),"revision":1,"expected_version":version.to_string(),"reason":"address checked failure","side_effect_check_id":"effects-1"}),
    );
    assert_ne!(retry["run_id"], first["run_id"]);
    assert_eq!(
        owner
            .application
            .task_execution_policy(&task)
            .unwrap()
            .used_retries,
        1
    );
    tick(&mut owner, 4);
    harness.finish("worker", ChannelTurnOutcome::Failed);
    tick(&mut owner, 4);
    let preview = tool(
        &mut owner,
        &harness,
        "main",
        42,
        "lab_dispatch_preview",
        json!({"task_id":task.as_str(),"revision":1}),
    );
    assert!(
        preview["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|blocker| blocker["code"] == "retry_limit_exhausted")
    );
    assert_eq!(owner.application.task(&task).unwrap().task.runs().len(), 2);
    owner.shutdown().unwrap();
}

#[test]
fn fine_dispatch_committed_before_decision_recovers_its_original_receipt_while_paused() {
    let (fixture, harness, mut owner, _) = setup(ControlMode::Fine);
    start_main(&mut owner);
    let proposed = tool(
        &mut owner,
        &harness,
        "main",
        50,
        "lab_dispatch_rule_task",
        json!({"rule_ref":reference(),"requirements":requirement()}),
    );
    let id = proposed["approval_id"].as_str().unwrap();
    let task = TaskId::new(proposed["task_id"].as_str().unwrap()).unwrap();
    let approval = owner.state().unwrap().approvals[id].clone();
    let selected = owner
        .approval_configuration(&approval)
        .unwrap()
        .proposed_selection
        .unwrap();
    let db = rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_decision BEFORE INSERT ON lab_commands WHEN NEW.id='recover-approval' BEGIN SELECT RAISE(ABORT,'simulated decision failure'); END;").unwrap();
    assert_eq!(
        owner.approve_governed_dispatch("recover-approval", id, true, Some(selected.clone())),
        Err(CollaborationError::Storage)
    );
    assert_eq!(owner.application.task(&task).unwrap().task.runs().len(), 1);
    assert_eq!(owner.state().unwrap().approvals[id].decision, None);
    db.execute_batch("DROP TRIGGER fail_decision;").unwrap();
    owner
        .control(
            "pause-after-dispatch",
            owner.state().unwrap().version,
            "pause",
        )
        .unwrap();
    owner
        .approve_governed_dispatch("recover-approval", id, true, Some(selected))
        .unwrap();
    assert_eq!(owner.application.task(&task).unwrap().task.runs().len(), 1);
    assert_eq!(owner.state().unwrap().approvals[id].decision, Some(true));
    tick(&mut owner, 2);
    assert!(!harness.0.lock().unwrap().values().any(|peer| {
        peer.lock()
            .unwrap()
            .context
            .as_ref()
            .unwrap()
            .instance
            .instance_id
            == "worker"
    }));
    owner.shutdown().unwrap();
}

#[test]
fn revoked_unused_fine_grant_can_close_its_old_proposal_without_dispatching() {
    let (fixture, harness, mut owner, _) = setup(ControlMode::Fine);
    start_main(&mut owner);
    let proposed = tool(
        &mut owner,
        &harness,
        "main",
        51,
        "lab_dispatch_rule_task",
        json!({"rule_ref":reference(),"requirements":requirement()}),
    );
    let id = proposed["approval_id"].as_str().unwrap();
    let task = TaskId::new(proposed["task_id"].as_str().unwrap()).unwrap();
    let approval = owner.state().unwrap().approvals[id].clone();
    let selected = owner
        .approval_configuration(&approval)
        .unwrap()
        .proposed_selection
        .unwrap();
    let db = rusqlite::Connection::open(fixture.root.join("private/lab.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_dispatch BEFORE INSERT ON commands WHEN NEW.id LIKE '%-dispatch' BEGIN SELECT RAISE(ABORT,'simulated dispatch failure'); END;").unwrap();
    assert_eq!(
        owner.approve_governed_dispatch("incomplete-approval", id, true, Some(selected)),
        Err(CollaborationError::Storage)
    );
    db.execute_batch("DROP TRIGGER fail_dispatch;").unwrap();
    let before = owner.application.task(&task).unwrap();
    assert!(before.task.runs().is_empty());
    let grant = before.task.authorizations()[0].id.as_str().to_owned();
    owner
        .revoke_execution_authorization(
            "withdraw-original",
            &task,
            before.version,
            &grant,
            "Reconsider the frozen dispatch",
        )
        .unwrap();
    let preview = owner
        .approval_configuration(&owner.state().unwrap().approvals[id])
        .unwrap();
    assert!(preview.deny_available);
    assert!(
        preview
            .dispatch_preview
            .unwrap()
            .blockers
            .iter()
            .any(|blocker| blocker.code == "authorization_revoked")
    );
    owner
        .approve_governed_dispatch("close-withdrawn", id, false, None)
        .unwrap();
    owner
        .approve_governed_dispatch("close-withdrawn", id, false, None)
        .unwrap();
    assert_eq!(owner.state().unwrap().approvals[id].decision, Some(false));
    assert!(
        owner
            .application
            .task(&task)
            .unwrap()
            .task
            .runs()
            .is_empty()
    );
    assert!(
        owner.application.task(&task).unwrap().task.authorizations()[0]
            .revoked
            .is_some()
    );
    owner.shutdown().unwrap();
}
