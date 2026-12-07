//! Real private resource store + real authorization stores, synthetic native channels only.
use super::*;
use prismlab_application::{
    Command, FrozenToolResource, FrozenToolSet, ModelSelection, PlanCommand,
    TaskExecutionPolicyInput, ToolResourceKind, ToolResourceRef, ToolResourceScope, ToolSelection,
};
use prismlab_host::agent_config::{
    AclBackend, AgentConfigError, AgentConfigPaths, AgentConfigService,
    resources::{ResourceInput, SkillBundle, SkillFile},
};
use std::path::Path;

struct Acl;
impl AclBackend for Acl {
    fn secure_private_directory(&self, _: &Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
    fn copy_acl(&self, _: &Path, _: &Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
}
struct PinnedFactory {
    harness: Harness,
    resources: Arc<AgentConfigService>,
}
impl ChannelFactory for PinnedFactory {
    fn availability(&self, instance: &AgentInstance) -> Availability {
        FakeFactory(self.harness.clone()).availability(instance)
    }
    fn start(
        &mut self,
        context: &ChannelContext,
    ) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        FakeFactory(self.harness.clone()).start(context)
    }
    fn pinned_supported(&self, instance: &AgentInstance, mode: ControlMode) -> bool {
        instance.runtime == AgentRuntime::Codex
            && mode == ControlMode::Automatic
            && instance.profile.is_some()
    }
    fn preview_resources(
        &self,
        scope: &ToolResourceScope,
        refs: &[ToolResourceRef],
    ) -> Result<Vec<FrozenToolResource>, CollaborationError> {
        self.resources
            .preview_resources(scope, refs)
            .map_err(|_| CollaborationError::ConfigurationChanged)
    }
    fn freeze_resources(
        &self,
        scope: &ToolResourceScope,
        command: &str,
        expected: &[FrozenToolResource],
    ) -> Result<FrozenToolSet, CollaborationError> {
        let refs = expected
            .iter()
            .map(|r| r.reference.clone())
            .collect::<Vec<_>>();
        let set = self
            .resources
            .freeze_resources(scope, command, &refs)
            .map_err(|_| CollaborationError::ConfigurationChanged)?;
        if set.resources != expected {
            return Err(CollaborationError::ConfigurationChanged);
        }
        Ok(set)
    }
    fn restore_resources(
        &self,
        scope: &ToolResourceScope,
        set: &FrozenToolSet,
    ) -> Result<(), CollaborationError> {
        self.resources
            .restore_frozen_resources(scope, set)
            .map(|_| ())
            .map_err(|_| CollaborationError::ConfigurationChanged)
    }
}
fn skill(text: &str) -> ResourceInput {
    ResourceInput::Skill {
        name: "Review".into(),
        description: "Evidence".into(),
        bundle: SkillBundle {
            files: vec![SkillFile {
                path: "SKILL.md".into(),
                text: text.into(),
            }],
        },
    }
}
fn selected() -> ToolSelection {
    ToolSelection::InheritPlusPinned {
        resources: vec![ToolResourceRef {
            resource_id: "review".into(),
            version: "1".into(),
            kind: ToolResourceKind::Skill,
        }],
    }
}
fn setup() -> (Fixture, Harness, Arc<AgentConfigService>, ProjectController) {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let resources = Arc::new(
        AgentConfigService::open_with_acl(
            AgentConfigPaths {
                private_root: fixture.root.join("resources"),
                claude_settings: fixture.root.join("unused/claude.json"),
                codex_config: fixture.root.join("unused/codex.toml"),
                forbidden_roots: vec![fixture.root.join("work")],
            },
            Arc::new(Acl),
        )
        .unwrap(),
    );
    resources
        .put_resource("save", "review", 0, skill("captured original"))
        .unwrap();
    let mut owner = fixture.owner_factory(Box::new(PinnedFactory {
        harness: harness.clone(),
        resources: resources.clone(),
    }));
    configured(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Codex,
        ControlMode::Automatic,
    );
    let mut worker = owner.state().unwrap().instances["worker"].clone();
    worker.profile = Some(json!({"private":true}));
    owner.put_instance("profile", 1, worker).unwrap();
    (fixture, harness, resources, owner)
}
fn direct(owner: &mut ProjectController) -> TaskId {
    let task = TaskId::new("pinned-task").unwrap();
    user_task_command(
        owner,
        "create",
        task.as_str(),
        Command::Create {
            coordinator: Some("main".into()),
            requirements: serde_json::from_value(requirement()).unwrap(),
        },
    );
    owner
        .set_execution_policy(
            "select-resources",
            &task,
            1,
            0,
            TaskExecutionPolicyInput {
                rule_ref: None,
                authorized_retry_limit: 0,
                per_run_max_turns: Some(3),
                tools: Some(selected()),
            },
        )
        .unwrap();
    task
}
fn request(owner: &ProjectController, task: &TaskId) -> GovernedDispatchRequest {
    let preview = owner
        .dispatch_rule_preview(task.as_str(), 1, Some("worker"))
        .unwrap();
    assert_eq!(preview.status, "selected", "{preview:?}");
    GovernedDispatchRequest {
        task_id: task.as_str().into(),
        expected_version: preview.expected_version.parse().unwrap(),
        revision: 1,
        reason: "User confirms exact resources".into(),
        expected_selection: preview.selection.unwrap(),
        side_effect_check_id: None,
    }
}

#[test]
fn pinned_direct_grant_freezes_before_start_and_restores_original_after_library_delete() {
    let (_fixture, harness, resources, mut owner) = setup();
    let task = direct(&mut owner);
    let request = request(&owner, &task);
    assert!(request.expected_selection.tools.frozen_set.is_none());
    assert!(harness.0.lock().unwrap().is_empty());
    let receipt = owner
        .dispatch_task_by_rule("dispatch", request.clone())
        .unwrap();
    let grant = owner
        .application
        .run_dispatch_selection(&task, &receipt.run_id)
        .unwrap()
        .unwrap();
    let set = grant.approval.selection.tools.frozen_set.unwrap();
    assert_eq!(set.resources[0].reference.version, "1");
    resources.delete_resource("delete", "review", 1).unwrap();
    owner.dispatch_task_by_rule("dispatch", request).unwrap();
    tick(&mut owner, 3);
    let context = harness
        .peer("worker")
        .lock()
        .unwrap()
        .context
        .clone()
        .unwrap();
    assert_eq!(context.frozen_tools, Some(set.clone()));
    assert!(
        context
            .private_state
            .to_string_lossy()
            .contains(&set.capture_id)
    );
    harness
        .peer("worker")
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
            "restore",
            owner.state().unwrap().version,
            SessionRecoveryRequest {
                session_id: context.session_id.clone(),
                action: RecoveryAction::ResumeOriginal,
                process_stopped: true,
                effects_checked: true,
                reason: "Checked synthetic closure".into(),
            },
        )
        .unwrap();
    tick(&mut owner, 3);
    let restored = harness
        .peer("worker")
        .lock()
        .unwrap()
        .context
        .clone()
        .unwrap();
    assert_eq!(restored.frozen_tools, Some(set));
    assert_eq!(restored.private_state, context.private_state);
    assert!(restored.resume_native.is_some());
    owner.shutdown().unwrap();
}

#[test]
fn pinned_stale_preview_and_pause_refuse_loading_without_grant() {
    let (_fixture, harness, resources, mut owner) = setup();
    let task = direct(&mut owner);
    let expected = request(&owner, &task);
    resources
        .put_resource("v2", "review", 1, skill("updated content"))
        .unwrap();
    assert!(owner.dispatch_task_by_rule("stale", expected).is_err());
    assert!(
        owner
            .application
            .task(&task)
            .unwrap()
            .task
            .runs()
            .is_empty()
    );
    assert!(harness.0.lock().unwrap().is_empty());
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    assert_ne!(
        owner
            .dispatch_rule_preview(task.as_str(), 1, Some("worker"))
            .unwrap()
            .status,
        "selected"
    );
}

#[test]
fn pinned_template_confirmation_is_exact_and_snapshot_does_not_follow_library() {
    let (_fixture, harness, resources, mut owner) = setup();
    let mut def = builtin_templates().remove(0).definition;
    def.steps.truncate(1);
    def.steps[0].depends_on.clear();
    def.steps[0].execution.tools = selected();
    def.steps[0].execution.model = ModelSelection::Inherit {};
    let role = def.roles[0].role_id.clone();
    owner
        .change_plan(
            "plan",
            "pinned-plan",
            0,
            PlanCommand::Create {
                template_ref: None,
                definition: def,
                role_bindings: BTreeMap::from([(role, "worker".into())]),
            },
        )
        .unwrap();
    let plan = owner.materialize_plan("tasks", "pinned-plan", 1).unwrap();
    let task = plan.tasks[0].task_id.clone();
    let preview = owner.execution_preview(&task, "worker", 1).unwrap();
    let mut wrong = preview.expected_configuration.clone().unwrap();
    wrong.pinned_resources.clear();
    let request = TaskDispatchRequest {
        task_id: task.clone(),
        expected_version: 1,
        revision: 1,
        instance_id: "worker".into(),
        reason: "confirm".into(),
    };
    assert_eq!(
        owner.dispatch_task_configured(
            "missing-resource-confirmation",
            request.clone(),
            Some(wrong)
        ),
        Err(CollaborationError::ConfigurationChanged)
    );
    let receipt = owner
        .dispatch_task_configured("confirmed", request, preview.expected_configuration)
        .unwrap();
    resources.delete_resource("delete", "review", 1).unwrap();
    tick(&mut owner, 3);
    let context = harness
        .peer("worker")
        .lock()
        .unwrap()
        .context
        .clone()
        .unwrap();
    let snapshot = owner
        .application
        .run_customization(&TaskId::new(task).unwrap(), &receipt.run_id)
        .unwrap()
        .execution_snapshot
        .unwrap();
    assert_eq!(context.frozen_tools, snapshot.tools.frozen_set);
    assert!(context.frozen_tools.is_some());
    owner.shutdown().unwrap();
}

#[test]
fn pinned_pause_between_prepare_and_ready_does_not_send_prompt() {
    let (_fixture, harness, _resources, mut owner) = setup();
    let task = direct(&mut owner);
    owner
        .dispatch_task_by_rule("dispatch", request(&owner, &task))
        .unwrap();
    tick(&mut owner, 1);
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    tick(&mut owner, 3);
    assert!(harness.peer("worker").lock().unwrap().turns.is_empty());
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(harness.peer("worker").lock().unwrap().turns.len(), 1);
    owner.shutdown().unwrap();
}

#[test]
fn pinned_automatic_coordinator_dispatch_waits_for_exact_user_confirmation() {
    let (_fixture, harness, _resources, mut owner) = setup();
    let task = direct(&mut owner);
    owner
        .send(
            "start-main",
            owner.state().unwrap().version,
            "Plan the configured task",
        )
        .unwrap();
    tick(&mut owner, 3);
    let proposed = tool(
        &mut owner,
        &harness,
        "main",
        80,
        "lab_dispatch_by_rule",
        json!({"task_id":task.as_str(),"revision":1,"instance_id":"worker","expected_version":"2","reason":"Use the saved resource intent"}),
    );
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
    assert!(!harness.0.lock().unwrap().contains_key("worker"));
    let approval_id = proposed["approval_id"].as_str().unwrap();
    let approved = owner
        .approval_configuration(&owner.state().unwrap().approvals[approval_id])
        .unwrap()
        .proposed_selection
        .unwrap();
    let mut missing = approved.clone();
    missing.tools.requested_resources.clear();
    assert_eq!(
        owner.approve_governed_dispatch("missing-confirmation", approval_id, true, Some(missing)),
        Err(CollaborationError::ConfigurationChanged)
    );
    owner
        .approve_governed_dispatch("confirm", approval_id, true, Some(approved))
        .unwrap();
    tick(&mut owner, 3);
    let run = owner.application.task(&task).unwrap().task.runs()[0]
        .id
        .as_str()
        .to_owned();
    let grant = owner
        .application
        .run_dispatch_selection(&task, &run)
        .unwrap()
        .unwrap();
    assert_eq!(grant.actor.role, prismlab_application::Role::User);
    assert!(
        harness
            .peer("worker")
            .lock()
            .unwrap()
            .context
            .as_ref()
            .unwrap()
            .frozen_tools
            .is_some()
    );
    owner.shutdown().unwrap();
}

#[test]
fn pinned_user_retry_reuses_the_original_capture_after_the_library_is_deleted() {
    use prismlab_application::{RunSideEffectCheckInput, RunTerminalState, SideEffectConclusion};
    let (_fixture, harness, resources, mut owner) = setup();
    let task = direct(&mut owner);
    let first = owner
        .dispatch_task_by_rule("first", request(&owner, &task))
        .unwrap();
    tick(&mut owner, 4);
    let original = owner
        .application
        .run_dispatch_selection(&task, &first.run_id)
        .unwrap()
        .unwrap()
        .approval
        .selection
        .tools
        .frozen_set
        .unwrap();
    harness.finish("worker", ChannelTurnOutcome::Failed);
    tick(&mut owner, 4);
    owner
        .record_side_effect_check(
            "checked",
            &task,
            owner.application.task(&task).unwrap().version,
            RunSideEffectCheckInput {
                check_id: "effects".into(),
                run_id: first.run_id,
                observed_terminal_state: RunTerminalState::Failed,
                conclusion: SideEffectConclusion::SafeToRetry,
                evidence: vec!["Synthetic process writes inspected".into()],
            },
        )
        .unwrap();
    resources.delete_resource("delete", "review", 1).unwrap();
    let mut retry = request(&owner, &task);
    retry.side_effect_check_id = Some("effects".into());
    assert_eq!(
        retry.expected_selection.tools.frozen_set,
        Some(original.clone())
    );
    let receipt = owner.dispatch_task_by_rule("retry", retry).unwrap();
    tick(&mut owner, 3);
    assert_eq!(
        owner
            .application
            .run_dispatch_selection(&task, &receipt.run_id)
            .unwrap()
            .unwrap()
            .approval
            .selection
            .tools
            .frozen_set,
        Some(original)
    );
    owner.shutdown().unwrap();
}

#[test]
fn pinned_pending_approval_recovers_original_capture_after_authorization_or_decision_failure() {
    for phase in ["dispatch", "decision"] {
        let (fixture, harness, resources, mut owner) = setup();
        let task = direct(&mut owner);
        owner
            .send(
                "start-main",
                owner.state().unwrap().version,
                "Plan the configured task",
            )
            .unwrap();
        tick(&mut owner, 3);
        let proposed = tool(
            &mut owner,
            &harness,
            "main",
            90,
            "lab_dispatch_by_rule",
            json!({"task_id":task.as_str(),"revision":1,"instance_id":"worker","expected_version":"2","reason":"Use captured resources"}),
        );
        let approval_id = proposed["approval_id"].as_str().unwrap().to_owned();
        let selected = owner
            .approval_configuration(&owner.state().unwrap().approvals[&approval_id])
            .unwrap()
            .proposed_selection
            .unwrap();
        let path = if phase == "dispatch" {
            "private/lab.sqlite"
        } else {
            "private/collaboration.sqlite"
        };
        let db = rusqlite::Connection::open(fixture.root.join(path)).unwrap();
        db.execute_batch(if phase == "dispatch" { "CREATE TRIGGER pinned_failure BEFORE INSERT ON commands WHEN NEW.id LIKE '%-dispatch' BEGIN SELECT RAISE(ABORT,'synthetic dispatch failure'); END;" } else { "CREATE TRIGGER pinned_failure BEFORE INSERT ON lab_commands WHEN NEW.id='recover-pinned' BEGIN SELECT RAISE(ABORT,'synthetic decision failure'); END;" }).unwrap();
        assert_eq!(
            owner.approve_governed_dispatch(
                "recover-pinned",
                &approval_id,
                true,
                Some(selected.clone())
            ),
            Err(CollaborationError::Storage)
        );
        db.execute_batch("DROP TRIGGER pinned_failure;").unwrap();
        drop(db);
        let current = owner
            .approval_configuration(&owner.state().unwrap().approvals[&approval_id])
            .unwrap();
        assert_eq!(current.execution_state, Some("authorization_committed"));
        assert_eq!(current.proposed_selection, Some(selected.clone()));
        let original = current
            .dispatch_preview
            .unwrap()
            .selection
            .unwrap()
            .tools
            .frozen_set
            .unwrap();
        resources.delete_resource("delete", "review", 1).unwrap();
        owner.shutdown().unwrap();
        drop(owner);
        let mut owner = fixture.owner_factory(Box::new(PinnedFactory {
            harness: harness.clone(),
            resources: resources.clone(),
        }));
        let current = owner
            .approval_configuration(&owner.state().unwrap().approvals[&approval_id])
            .unwrap();
        assert_eq!(
            current
                .dispatch_preview
                .unwrap()
                .selection
                .unwrap()
                .tools
                .frozen_set,
            Some(original.clone())
        );
        owner
            .control(
                "resume-confirmation",
                owner.state().unwrap().version,
                "resume",
            )
            .unwrap();
        owner
            .approve_governed_dispatch("recover-pinned", &approval_id, true, Some(selected))
            .unwrap();
        assert_eq!(owner.application.task(&task).unwrap().task.runs().len(), 1);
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
                .approval
                .selection
                .tools
                .frozen_set,
            Some(original)
        );
        assert_eq!(
            owner.state().unwrap().approvals[&approval_id].decision,
            Some(true)
        );
        owner.shutdown().unwrap();
    }
}

#[test]
fn pinned_template_pending_grant_uses_original_profile_and_capture_after_live_changes() {
    let (fixture, harness, resources, mut owner) = setup();
    let mut definition = builtin_templates().remove(0).definition;
    definition.steps.truncate(1);
    definition.steps[0].depends_on.clear();
    definition.steps[0].execution.tools = selected();
    let role = definition.roles[0].role_id.clone();
    owner
        .change_plan(
            "plan",
            "pinned-plan",
            0,
            PlanCommand::Create {
                template_ref: None,
                definition,
                role_bindings: BTreeMap::from([(role, "worker".into())]),
            },
        )
        .unwrap();
    let task = owner
        .materialize_plan("tasks", "pinned-plan", 1)
        .unwrap()
        .tasks[0]
        .task_id
        .clone();
    let expected = owner
        .execution_preview(&task, "worker", 1)
        .unwrap()
        .expected_configuration
        .unwrap();
    owner
        .send(
            "start-main",
            owner.state().unwrap().version,
            "Continue the approved plan",
        )
        .unwrap();
    tick(&mut owner, 3);
    let proposed = tool(
        &mut owner,
        &harness,
        "main",
        95,
        "lab_continue_task",
        json!({"task_id":task,"revision":1,"expected_version":"1","instance_id":"worker","reason":"Use the selected resources","expected_configuration":expected}),
    );
    let id = proposed["approval_id"].as_str().unwrap();
    let db = rusqlite::Connection::open(fixture.root.join("private/lab.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER pinned_failure BEFORE INSERT ON commands WHEN NEW.id LIKE '%-dispatch' BEGIN SELECT RAISE(ABORT,'synthetic dispatch failure'); END;").unwrap();
    assert_eq!(
        owner.approve_with_configuration("confirm-template", id, true, Some(expected.clone())),
        Err(CollaborationError::Storage)
    );
    db.execute_batch("DROP TRIGGER pinned_failure;").unwrap();
    drop(db);
    resources.delete_resource("delete", "review", 1).unwrap();
    let mut changed = owner.state().unwrap().instances["worker"].clone();
    let version = changed.version;
    changed.profile = None;
    owner
        .put_instance("change-live-profile", version, changed)
        .unwrap();
    let public = owner
        .approval_configuration(&owner.state().unwrap().approvals[id])
        .unwrap();
    let preview = public.execution_preview.unwrap();
    assert!(preview.available, "{:?}", preview.blockers);
    assert_eq!(preview.expected_configuration, Some(expected.clone()));
    owner
        .approve_with_configuration("confirm-template", id, true, Some(expected))
        .unwrap();
    tick(&mut owner, 3);
    assert!(
        harness
            .peer("worker")
            .lock()
            .unwrap()
            .context
            .as_ref()
            .unwrap()
            .instance
            .profile
            .is_some()
    );
    assert_eq!(
        harness
            .peer("worker")
            .lock()
            .unwrap()
            .context
            .as_ref()
            .unwrap()
            .frozen_tools,
        preview.tools.frozen_set
    );
    owner.shutdown().unwrap();
}
