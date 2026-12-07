use super::*;
use prismlab_application::{
    ModelSelection, PlanCommand, PlanDefinition, PlanState, TemplateRef, ToolSelection,
};

#[path = "run_admission_flows.rs"]
mod run_admission_flows;

fn direct(owner: &mut ProjectController, mode: ControlMode) {
    configured(owner, AgentRuntime::Claude, AgentRuntime::Claude, mode);
    owner
        .configure_without_coordinator(
            "direct",
            owner.state().unwrap().version,
            vec!["worker".into()],
            mode,
        )
        .unwrap();
    let mut instance = owner.state().unwrap().instances["worker"].clone();
    instance.profile = Some(json!({"synthetic_profile":"first"}));
    instance.model = Some("instance-model".into());
    owner.put_instance("profile-first", 1, instance).unwrap();
}
fn definition(cap: Option<u32>) -> PlanDefinition {
    let mut definition = builtin_templates().remove(0).definition;
    definition.steps.truncate(1);
    definition.steps[0].execution.per_run_max_turns = cap;
    definition.steps[0].execution.model = ModelSelection::Explicit {
        id: "task-model".into(),
    };
    definition.roles[0].instructions =
        "Only inspect the selected experiment; preserve source data.".into();
    definition
}
fn create(owner: &mut ProjectController, definition: PlanDefinition) -> String {
    let role = definition.roles[0].role_id.clone();
    owner
        .change_plan(
            "create-plan",
            "plan",
            0,
            PlanCommand::Create {
                template_ref: None,
                definition,
                role_bindings: BTreeMap::from([(role, "worker".into())]),
            },
        )
        .unwrap();
    let plan = owner.materialize_plan("materialize", "plan", 1).unwrap();
    assert_eq!(plan.state, PlanState::Materialized);
    assert_eq!(
        owner.materialize_plan("materialize", "plan", 1).unwrap(),
        plan
    );
    assert_eq!(
        owner
            .materialize_plan("another-materialize", "plan", 2)
            .unwrap(),
        plan
    );
    plan.tasks[0].task_id.clone()
}
fn request(task: &str) -> TaskDispatchRequest {
    TaskDispatchRequest {
        task_id: task.into(),
        expected_version: 1,
        revision: 1,
        instance_id: "worker".into(),
        reason: "explicit user task authorization".into(),
    }
}

#[test]
fn versioned_templates_are_shared_immutable_and_replay_without_project_data() {
    let fixture = Fixture::new();
    let path = fixture.root.join("registry/templates.sqlite");
    let mut store = TemplateStore::open(&path).unwrap();
    let builtins = store.list().unwrap();
    assert_eq!(builtins.len(), 2);
    let source = &builtins[0];
    let command = TemplateCommand::Copy {
        template_id: source.template_id.clone(),
        expected_version: "1".into(),
        new_template_id: "custom".into(),
        name: "My study".into(),
    };
    let copied = store.execute("copy", command.clone()).unwrap();
    assert_eq!(store.execute("copy", command.clone()).unwrap(), copied);
    assert_eq!(
        copied.copied_from,
        Some(TemplateRef {
            template_id: source.template_id.clone(),
            version: "1".into()
        })
    );
    assert!(!copied.builtin);
    let mut updated = copied.definition.clone();
    updated.description = "updated description".into();
    let result = store
        .execute(
            "update",
            TemplateCommand::Update {
                template_id: "custom".into(),
                expected_version: "1".into(),
                definition: updated.clone(),
            },
        )
        .unwrap();
    assert_eq!(result.version, "2");
    assert_eq!(store.get("custom", Some("1")).unwrap(), copied);
    assert_eq!(
        store.execute(
            "stale",
            TemplateCommand::Update {
                template_id: "custom".into(),
                expected_version: "1".into(),
                definition: updated.clone()
            }
        ),
        Err(CollaborationError::VersionConflict)
    );
    assert_eq!(
        store.execute(
            "builtin-write",
            TemplateCommand::Update {
                template_id: source.template_id.clone(),
                expected_version: "1".into(),
                definition: updated.clone()
            }
        ),
        Err(CollaborationError::Forbidden)
    );
    assert_eq!(
        store.execute(
            "copy",
            TemplateCommand::Create {
                template_id: "other".into(),
                definition: updated.clone(),
                copied_from: None
            }
        ),
        Err(CollaborationError::IdempotencyConflict)
    );
    assert_eq!(
        store.execute("duplicate", command),
        Err(CollaborationError::VersionConflict)
    );
    assert_eq!(
        store.get("missing", None),
        Err(CollaborationError::NotFound)
    );
    assert_eq!(
        store.get("custom", Some("-1")),
        Err(CollaborationError::InvalidInput)
    );
    store
        .execute(
            "create",
            TemplateCommand::Create {
                template_id: "fresh".into(),
                definition: updated,
                copied_from: None,
            },
        )
        .unwrap();
    drop(store);
    let store = TemplateStore::open(&path).unwrap();
    assert_eq!(store.get("custom", None).unwrap(), result);
    assert_eq!(store.list().unwrap().len(), 4);
}

#[test]
fn configured_dispatch_rejects_changed_preview_then_actual_channel_uses_frozen_choices() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    direct(&mut owner, ControlMode::Fine);
    let mut def = definition(Some(1));
    def.steps[0].execution.tools = ToolSelection::Selected {
        builtin_tools: vec!["Read".into()],
        mcp_servers: vec![],
        skills: vec![],
    };
    let task = create(&mut owner, def);
    let id = TaskId::new(&task).unwrap();
    let old = owner.execution_preview(&task, "worker", 1).unwrap();
    assert!(old.available);
    assert_eq!(old.model.source, "task");
    assert_eq!(
        owner.dispatch_task("unconfirmed", request(&task)),
        Err(CollaborationError::ConfigurationConfirmationRequired)
    );
    let mut changed = owner.state().unwrap().instances["worker"].clone();
    changed.label = "Updated before dispatch".into();
    changed.reasoning_effort = Some("high".into());
    owner
        .put_instance("profile-before", 2, changed.clone())
        .unwrap();
    assert_eq!(
        owner.dispatch_task_configured("old-preview", request(&task), old.expected_configuration),
        Err(CollaborationError::ConfigurationChanged)
    );
    let preview = owner.execution_preview(&task, "worker", 1).unwrap();
    assert_eq!(
        preview
            .expected_configuration
            .as_ref()
            .unwrap()
            .reasoning_effort
            .as_deref(),
        Some("high")
    );
    let mut incompatible = preview.expected_configuration.clone();
    incompatible.as_mut().unwrap().reasoning_effort = Some("low".into());
    assert_eq!(
        owner.dispatch_task_configured("wrong-effort", request(&task), incompatible),
        Err(CollaborationError::ConfigurationChanged)
    );
    // Older clients confirm the exact instance version without knowing this display field.
    let mut confirmation = preview.expected_configuration;
    confirmation.as_mut().unwrap().reasoning_effort = None;
    let receipt = owner
        .dispatch_task_configured("dispatch", request(&task), confirmation.clone())
        .unwrap();
    changed.model = Some("changed-after-dispatch".into());
    changed.reasoning_effort = Some("low".into());
    changed.profile = Some(json!({"synthetic_profile":"later"}));
    owner.put_instance("profile-after", 3, changed).unwrap();
    assert_eq!(
        owner
            .dispatch_task_configured("dispatch", request(&task), confirmation)
            .unwrap(),
        receipt
    );
    tick(&mut owner, 3);
    let peer = harness.peer("worker");
    let context = peer.lock().unwrap().context.clone().unwrap();
    assert_eq!(context.instance.version, 3);
    assert_eq!(context.instance.model.as_deref(), Some("task-model"));
    assert_eq!(context.instance.reasoning_effort.as_deref(), Some("high"));
    let snapshot = owner
        .application
        .run_customization(&id, &receipt.run_id)
        .unwrap()
        .execution_snapshot
        .unwrap();
    assert_eq!(snapshot.instance.reasoning_effort.as_deref(), Some("high"));
    assert_eq!(
        context.instance.profile,
        Some(json!({"synthetic_profile":"first"}))
    );
    assert_eq!(context.mode, ControlMode::Fine);
    assert_eq!(context.restricted_builtin_tools, Some(vec!["Read".into()]));
    assert!(
        peer.lock().unwrap().turns[0]
            .1
            .contains("preserve source data")
    );
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    owner
        .send_worker(
            "supplement",
            &task,
            &receipt.run_id,
            "Additional information, same scope",
        )
        .unwrap();
    tick(&mut owner, 2);
    assert_eq!(peer.lock().unwrap().turns.len(), 1);
    let budget = owner
        .application
        .run_customization(&id, &receipt.run_id)
        .unwrap();
    assert!(budget.turn_budget_exhausted);
    assert_eq!(budget.admitted_turns, 1);
    let version = owner.application.task(&id).unwrap().version;
    owner
        .grant_task_run_budget(
            "more",
            &id,
            &receipt.run_id,
            version,
            1,
            2,
            "User grants one more native input",
        )
        .unwrap();
    tick(&mut owner, 2);
    assert_eq!(peer.lock().unwrap().turns.len(), 2);
    let budget = owner
        .application
        .run_customization(&id, &receipt.run_id)
        .unwrap();
    assert_eq!(budget.authorized_turn_limit, Some(2));
    assert_eq!(
        budget.execution_snapshot.unwrap().per_run_max_turns,
        Some(1)
    );
    owner.shutdown().unwrap();
}

#[test]
fn resume_and_revision_keep_frozen_profile_model_mode_and_tools() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    direct(&mut owner, ControlMode::Fine);
    let mut def = definition(Some(8));
    def.steps[0].execution.tools = ToolSelection::Selected {
        builtin_tools: vec!["Edit".into()],
        mcp_servers: vec![],
        skills: vec![],
    };
    let task = create(&mut owner, def);
    let id = TaskId::new(&task).unwrap();
    let preview = owner.execution_preview(&task, "worker", 1).unwrap();
    let receipt = owner
        .dispatch_task_configured("dispatch", request(&task), preview.expected_configuration)
        .unwrap();
    tick(&mut owner, 3);
    let prior = harness.peer("worker");
    let context = prior.lock().unwrap().context.clone().unwrap();
    prior
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }));
    tick(&mut owner, 2);
    let mut instance = owner.state().unwrap().instances["worker"].clone();
    instance.model = Some("later-model".into());
    instance.profile = Some(json!({"synthetic_profile":"later"}));
    owner
        .put_instance("edited-between-sessions", 2, instance)
        .unwrap();
    owner
        .recover_session(
            "resume",
            owner.state().unwrap().version,
            SessionRecoveryRequest {
                session_id: context.session_id.clone(),
                action: RecoveryAction::ResumeOriginal,
                process_stopped: true,
                effects_checked: true,
                reason: "Verified prior process closure".into(),
            },
        )
        .unwrap();
    tick(&mut owner, 3);
    let resumed = harness.peer("worker");
    let active = resumed.lock().unwrap().context.clone().unwrap();
    assert_eq!(active.instance.version, 2);
    assert_eq!(active.instance.profile, context.instance.profile);
    assert_eq!(active.instance.model, context.instance.model);
    assert_eq!(
        active.restricted_builtin_tools,
        context.restricted_builtin_tools
    );
    assert_eq!(active.mode, context.mode);
    assert!(resumed.lock().unwrap().turns.is_empty());
    user_task_command(
        &mut owner,
        "revise",
        &task,
        prismlab_application::Command::Revise {
            revision: 1,
            requirements: serde_json::from_value(requirement()).unwrap(),
            reason: "Refine deliverable".into(),
        },
    );
    owner
        .deliver_revision(
            "revision",
            TaskRevisionRequest {
                task_id: task.clone(),
                expected_version: owner.application.task(&id).unwrap().version,
                revision: 2,
                run_id: receipt.run_id.clone(),
                reason: "User approved updated requirements".into(),
            },
        )
        .unwrap();
    tick(&mut owner, 3);
    assert!(
        resumed
            .lock()
            .unwrap()
            .turns
            .last()
            .unwrap()
            .1
            .contains("\"revision\":2")
    );
    assert_eq!(owner.application.task(&id).unwrap().task.runs().len(), 1);
    owner.shutdown().unwrap();
}

#[test]
fn selections_are_explicit_and_unsupported_choices_cannot_dispatch() {
    for (mode, tools) in [
        (
            ControlMode::Automatic,
            ToolSelection::Selected {
                builtin_tools: vec!["Read".into()],
                mcp_servers: vec![],
                skills: vec![],
            },
        ),
        (
            ControlMode::Fine,
            ToolSelection::Selected {
                builtin_tools: vec![],
                mcp_servers: vec!["external".into()],
                skills: vec![],
            },
        ),
        (
            ControlMode::Fine,
            ToolSelection::Selected {
                builtin_tools: vec![],
                mcp_servers: vec![],
                skills: vec!["unmapped".into()],
            },
        ),
    ] {
        let fixture = Fixture::new();
        let mut owner = fixture.owner(Harness::default());
        direct(&mut owner, mode);
        let mut def = definition(None);
        def.steps[0].execution.tools = tools;
        let task = create(&mut owner, def);
        let preview = owner.execution_preview(&task, "worker", 1).unwrap();
        assert!(!preview.available);
        assert_eq!(preview.blockers[0].code, "unsupported_configuration");
        assert_eq!(
            owner.dispatch_task_configured(
                "unsupported",
                request(&task),
                preview.expected_configuration
            ),
            Err(CollaborationError::UnsupportedConfiguration)
        );
        assert!(
            owner
                .application
                .task(&TaskId::new(task).unwrap())
                .unwrap()
                .task
                .authorizations()
                .is_empty()
        );
    }
}

#[test]
fn upstream_reopening_does_not_pause_started_run_communication_or_original_session_recovery() {
    use prismlab_application::{Assessment, Command, ReopenTo, ReviewResult, Source, Verdict};
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    direct(&mut owner, ControlMode::Automatic);
    let upstream = create(&mut owner, builtin_templates().remove(0).definition);
    let downstream = owner.application.plan("plan").unwrap().tasks[1]
        .task_id
        .clone();
    let first = owner.execution_preview(&upstream, "worker", 1).unwrap();
    owner
        .dispatch_task_configured("upstream", request(&upstream), first.expected_configuration)
        .unwrap();
    tick(&mut owner, 3);
    let submitted = tool(
        &mut owner,
        &harness,
        "worker",
        1,
        "lab_submit",
        json!({"adopted_revision":1,"summary":"Evidence collected","artifacts":["notes.md"],"checks":["sources checked"],"remaining_work":[]}),
    );
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    let up = TaskId::new(&upstream).unwrap();
    owner
        .review_task(
            "accepted",
            &TaskReviewRequest {
                task_id: upstream.clone(),
                expected_version: owner.application.task(&up).unwrap().version,
                revision: 1,
                submission_id: submitted["submission_id"].as_str().unwrap().into(),
                outcome: ReviewResult::Accepted,
                rationale: "User checked source evidence".into(),
                assessments: vec![Assessment {
                    criterion_index: 0,
                    verdict: Verdict::Satisfied,
                    evidence: vec![(Source::UserConfirmation, "verified".into())],
                }],
            },
        )
        .unwrap();
    let preview = owner.execution_preview(&downstream, "worker", 1).unwrap();
    assert!(preview.available);
    let receipt = owner
        .dispatch_task_configured(
            "downstream",
            request(&downstream),
            preview.expected_configuration,
        )
        .unwrap();
    tick(&mut owner, 3);
    let question = tool(
        &mut owner,
        &harness,
        "worker",
        2,
        "lab_question",
        json!({"question":"Which label should the existing report use?"}),
    );
    user_task_command(
        &mut owner,
        "reopen-upstream",
        &upstream,
        Command::Reopen {
            destination: ReopenTo::Rework,
            reason: "Check a new source".into(),
        },
    );
    let down = TaskId::new(&downstream).unwrap();
    let before = owner
        .application
        .run_customization(&down, &receipt.run_id)
        .unwrap();
    assert!(before.dependency_premise_changed);
    owner
        .send_worker(
            "supplement-old-run",
            &downstream,
            &receipt.run_id,
            "Preserve the existing report draft.",
        )
        .unwrap();
    owner
        .answer(
            "answer-old-run",
            question["question_id"]
                .as_str()
                .or_else(|| question["id"].as_str())
                .unwrap(),
            "Use the original label.",
            None,
        )
        .unwrap();
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    let peer = harness.peer("worker");
    assert_eq!(peer.lock().unwrap().turns.len(), 2);
    let text = peer.lock().unwrap().turns.last().unwrap().1.clone();
    assert!(text.contains("Preserve the existing report draft."));
    assert!(text.contains("Use the original label."));
    let context = peer.lock().unwrap().context.clone().unwrap();
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }));
    tick(&mut owner, 2);
    owner
        .recover_session(
            "recover-original",
            owner.state().unwrap().version,
            SessionRecoveryRequest {
                session_id: context.session_id.clone(),
                action: RecoveryAction::ResumeOriginal,
                process_stopped: true,
                effects_checked: true,
                reason: "Checked old process and report".into(),
            },
        )
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(
        harness
            .peer("worker")
            .lock()
            .unwrap()
            .context
            .as_ref()
            .unwrap()
            .session_id,
        context.session_id
    );
    assert_eq!(
        owner
            .application
            .run_customization(&down, &receipt.run_id)
            .unwrap()
            .execution_snapshot,
        before.execution_snapshot
    );
    user_task_command(
        &mut owner,
        "new-requirement",
        &downstream,
        Command::Revise {
            revision: 1,
            requirements: serde_json::from_value(requirement()).unwrap(),
            reason: "New work needs fresh prerequisite".into(),
        },
    );
    assert_eq!(
        owner.deliver_revision(
            "new-work",
            TaskRevisionRequest {
                task_id: downstream.clone(),
                expected_version: owner.application.task(&down).unwrap().version,
                revision: 2,
                run_id: receipt.run_id,
                reason: "Request new work".into()
            }
        ),
        Err(CollaborationError::DependencyUnsatisfied)
    );
    owner.shutdown().unwrap();
}

#[test]
fn interrupted_configured_dispatch_replays_its_authorized_instance_version_after_an_edit() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    direct(&mut owner, ControlMode::Automatic);
    let task = create(&mut owner, definition(Some(4)));
    let id = TaskId::new(&task).unwrap();
    let preview = owner.execution_preview(&task, "worker", 1).unwrap();
    let db = rusqlite::Connection::open(owner.lease.database_path()).unwrap();
    db.execute_batch("CREATE TRIGGER fail_configured_dispatch BEFORE INSERT ON commands WHEN NEW.id='user-dispatch-failed-write-dispatch' BEGIN SELECT RAISE(ABORT,'fixture dispatch failure'); END;").unwrap();
    assert_eq!(
        owner.dispatch_task_configured(
            "failed-write",
            request(&task),
            preview.expected_configuration.clone()
        ),
        Err(CollaborationError::Storage)
    );
    let task_view = owner.application.task(&id).unwrap();
    assert_eq!(task_view.task.authorizations().len(), 1);
    assert!(task_view.task.runs().is_empty());
    db.execute_batch("DROP TRIGGER fail_configured_dispatch")
        .unwrap();
    drop(db);
    let mut instance = owner.state().unwrap().instances["worker"].clone();
    instance.profile = Some(json!({"synthetic_profile":"not approved"}));
    instance.model = Some("later-model".into());
    owner.put_instance("after-grant", 2, instance).unwrap();
    user_task_command(
        &mut owner,
        "pause-after-grant",
        &task,
        prismlab_application::Command::Pause {
            reason: "Check storage failure".into(),
        },
    );
    user_task_command(
        &mut owner,
        "resume-after-grant",
        &task,
        prismlab_application::Command::Resume,
    );
    let receipt = owner
        .dispatch_task_configured(
            "failed-write",
            request(&task),
            preview.expected_configuration.clone(),
        )
        .unwrap();
    assert_eq!(
        owner
            .dispatch_task_configured(
                "failed-write",
                request(&task),
                preview.expected_configuration
            )
            .unwrap(),
        receipt
    );
    tick(&mut owner, 3);
    let context = harness
        .peer("worker")
        .lock()
        .unwrap()
        .context
        .clone()
        .unwrap();
    assert_eq!(context.instance.version, 2);
    assert_eq!(context.instance.model.as_deref(), Some("task-model"));
    assert_eq!(
        context.instance.profile,
        Some(json!({"synthetic_profile":"first"}))
    );
    let task = owner.application.task(&id).unwrap().task;
    assert_eq!(task.runs().len(), 1);
    assert_eq!(task.authorizations().len(), 1);
    owner.shutdown().unwrap();
}

pub(super) fn fine_proposal(
    owner: &mut ProjectController,
    harness: &Harness,
) -> (String, String, ConfigurationExpectation) {
    configured(
        owner,
        AgentRuntime::Claude,
        AgentRuntime::Claude,
        ControlMode::Fine,
    );
    let mut worker = owner.state().unwrap().instances["worker"].clone();
    worker.profile = Some(json!({"fixture":"original"}));
    owner.put_instance("original-profile", 1, worker).unwrap();
    let mut def = definition(Some(3));
    def.steps[0].execution.tools = ToolSelection::Selected {
        builtin_tools: vec!["Read".into()],
        mcp_servers: vec![],
        skills: vec![],
    };
    let task = create(owner, def);
    let expected = owner
        .execution_preview(&task, "worker", 1)
        .unwrap()
        .expected_configuration
        .unwrap();
    owner
        .send(
            "start-main",
            owner.state().unwrap().version,
            "Consider the existing plan",
        )
        .unwrap();
    tick(owner, 3);
    let result = tool(
        owner,
        harness,
        "main",
        101,
        "lab_continue_task",
        json!({"task_id":task,"expected_version":"1","revision":1,"instance_id":"worker","reason":"Use selected plan settings","expected_configuration":expected}),
    );
    (
        task,
        result["approval_id"].as_str().unwrap().into(),
        expected,
    )
}

#[test]
fn reasoning_fine_approval_accepts_legacy_confirmation_and_freezes_actual_effort() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    let (task, id, _) = fine_proposal(&mut owner, &harness);
    let mut worker = owner.state().unwrap().instances["worker"].clone();
    worker.reasoning_effort = Some("high".into());
    owner
        .put_instance("worker-effort", worker.version, worker)
        .unwrap();
    let approval = owner.state().unwrap().approvals[&id].clone();
    let mut expected = owner
        .approval_configuration(&approval)
        .unwrap()
        .execution_preview
        .unwrap()
        .expected_configuration
        .unwrap();
    assert_eq!(expected.reasoning_effort.as_deref(), Some("high"));
    expected.reasoning_effort = Some("low".into());
    assert_eq!(
        owner.approve_with_configuration("wrong-effort", &id, true, Some(expected.clone())),
        Err(CollaborationError::ConfigurationChanged)
    );
    expected.reasoning_effort = None;
    owner
        .approve_with_configuration(
            "legacy-effort-confirmation",
            &id,
            true,
            Some(expected.clone()),
        )
        .unwrap();
    owner
        .approve_with_configuration("legacy-effort-confirmation", &id, true, Some(expected))
        .unwrap();
    let task = TaskId::new(task).unwrap();
    let run = owner.application.task(&task).unwrap().task.runs()[0]
        .id
        .clone();
    let snapshot = owner
        .application
        .run_customization(&task, run.as_str())
        .unwrap()
        .execution_snapshot
        .unwrap();
    assert_eq!(snapshot.instance.reasoning_effort.as_deref(), Some("high"));
}

#[test]
fn fine_approval_requires_human_seen_configuration_and_conflicts_remain_reconfirmable_or_deniable()
{
    for accept in [true, false] {
        let fixture = Fixture::new();
        let harness = Harness::default();
        let mut owner = fixture.owner(harness.clone());
        let (task, id, original) = fine_proposal(&mut owner, &harness);
        assert_eq!(
            owner.approve("missing-confirmation", &id, true),
            Err(CollaborationError::ConfigurationConfirmationRequired)
        );
        let mut instance = owner.state().unwrap().instances["worker"].clone();
        instance.profile = Some(json!({"fixture":"updated"}));
        owner.put_instance("new-profile", 2, instance).unwrap();
        assert_eq!(
            owner.approve_with_configuration(
                "stale-confirmation",
                &id,
                true,
                Some(original.clone())
            ),
            Err(CollaborationError::ConfigurationChanged)
        );
        let proposal = owner.state().unwrap().approvals[&id].clone();
        assert_eq!(proposal.decision, None);
        assert_eq!(proposal.payload["expected_configuration"], json!(original));
        let public = owner.approval_configuration(&proposal).unwrap();
        assert!(public.deny_available);
        assert_eq!(public.execution_state, Some("awaiting_confirmation"));
        let preview = public.execution_preview.unwrap();
        assert_eq!(
            preview
                .expected_configuration
                .as_ref()
                .unwrap()
                .instance_version,
            "3"
        );
        assert_eq!(preview.tools.builtin_tools, Some(vec!["Read".into()]));
        assert_eq!(preview.per_run_max_turns, Some(3));
        assert!(public.requirements.is_some());
        if accept {
            owner
                .approve_with_configuration(
                    "fresh-confirmation",
                    &id,
                    true,
                    preview.expected_configuration.clone(),
                )
                .unwrap();
            owner
                .approve_with_configuration(
                    "fresh-confirmation",
                    &id,
                    true,
                    preview.expected_configuration,
                )
                .unwrap();
            let run = owner
                .application
                .task(&TaskId::new(&task).unwrap())
                .unwrap()
                .task
                .runs()[0]
                .id
                .clone();
            let frozen = owner
                .application
                .run_customization(&TaskId::new(&task).unwrap(), run.as_str())
                .unwrap()
                .execution_snapshot
                .unwrap();
            assert_eq!(frozen.instance.version, "3");
            let saved = owner.state().unwrap().approvals[&id].clone();
            assert_eq!(saved.payload["expected_configuration"], json!(original));
            assert_eq!(
                saved.payload["human_confirmations"][0]["expected_configuration"]["instance_version"],
                "3"
            );
        } else {
            owner.approve("reject-stale", &id, false).unwrap();
            assert_eq!(owner.state().unwrap().approvals[&id].decision, Some(false));
            assert!(
                owner
                    .application
                    .task(&TaskId::new(&task).unwrap())
                    .unwrap()
                    .task
                    .authorizations()
                    .is_empty()
            );
        }
        assert!(
            owner
                .conversation
                .messages(None, None, 256)
                .unwrap()
                .items
                .iter()
                .any(|m| m.text.contains("尚未完成"))
        );
        owner.shutdown().unwrap();
    }
}

#[test]
fn fine_approval_storage_recovery_preserves_actual_grant_and_distinct_human_confirmations() {
    for fail_dispatch in [true, false] {
        let fixture = Fixture::new();
        let harness = Harness::default();
        let mut owner = fixture.owner(harness.clone());
        let (task, id, expected) = fine_proposal(&mut owner, &harness);
        let db = rusqlite::Connection::open(owner.lease.database_path()).unwrap();
        db.execute_batch(if fail_dispatch {"CREATE TRIGGER fail_approval BEFORE INSERT ON commands WHEN NEW.id LIKE '%-dispatch' BEGIN SELECT RAISE(ABORT,'fixture failure'); END;"}else{"CREATE TRIGGER fail_approval BEFORE INSERT ON commands WHEN NEW.id LIKE '%-authorize' BEGIN SELECT RAISE(ABORT,'fixture failure'); END;"}).unwrap();
        assert_eq!(
            owner.approve_with_configuration("human-confirm", &id, true, Some(expected.clone())),
            Err(CollaborationError::Storage)
        );
        db.execute_batch("DROP TRIGGER fail_approval").unwrap();
        drop(db);
        let proposal = owner.state().unwrap().approvals[&id].clone();
        assert_eq!(proposal.decision, None);
        let mut instance = owner.state().unwrap().instances["worker"].clone();
        instance.profile = if fail_dispatch {
            None
        } else {
            Some(json!({"fixture":"new choice"}))
        };
        owner
            .put_instance("edited-after-error", 2, instance)
            .unwrap();
        let public = owner
            .approval_configuration(&owner.state().unwrap().approvals[&id])
            .unwrap();
        assert_eq!(public.deny_available, !fail_dispatch);
        if fail_dispatch {
            assert_eq!(public.execution_state, Some("authorization_committed"));
            assert_eq!(
                public.execution_preview.unwrap().expected_configuration,
                Some(expected.clone())
            );
            assert_eq!(
                owner.approve("cannot-ungrant", &id, false),
                Err(CollaborationError::InvalidTransition)
            );
            owner
                .approve_with_configuration("human-confirm", &id, true, Some(expected))
                .unwrap();
        } else {
            let preview = public.execution_preview.unwrap();
            assert_eq!(
                preview
                    .expected_configuration
                    .as_ref()
                    .unwrap()
                    .instance_version,
                "3"
            );
            owner
                .approve_with_configuration(
                    "human-reconfirm",
                    &id,
                    true,
                    preview.expected_configuration,
                )
                .unwrap();
        }
        let task = owner
            .application
            .task(&TaskId::new(task).unwrap())
            .unwrap()
            .task;
        assert_eq!(task.runs().len(), 1);
        assert_eq!(task.authorizations().len(), 1);
        let snapshot = owner
            .application
            .run_customization(task.id(), task.runs()[0].id.as_str())
            .unwrap()
            .execution_snapshot
            .unwrap();
        assert_eq!(
            snapshot.instance.version,
            if fail_dispatch { "2" } else { "3" }
        );
        assert_eq!(
            owner.state().unwrap().approvals[&id].payload["human_confirmations"]
                .as_array()
                .unwrap()
                .len(),
            if fail_dispatch { 1 } else { 2 }
        );
        owner.shutdown().unwrap();
    }
}

#[test]
fn committed_fine_decision_repairs_only_its_receipt_or_notification_after_pause() {
    for allow in [true, false] {
        let fixture = Fixture::new();
        let harness = Harness::default();
        let mut owner = fixture.owner(harness.clone());
        let (task, id, expected) = fine_proposal(&mut owner, &harness);
        let db = rusqlite::Connection::open(
            owner
                .registration
                .private_state
                .join("collaboration.sqlite"),
        )
        .unwrap();
        db.execute_batch(if allow {"CREATE TRIGGER fail_completed_reply BEFORE UPDATE ON tool_calls WHEN OLD.id='configured-approval-completed-human' BEGIN SELECT RAISE(ABORT,'reply write failure'); END;"}else{"CREATE TRIGGER fail_completed_reply BEFORE INSERT ON messages WHEN NEW.id='completed-human-decision' BEGIN SELECT RAISE(ABORT,'notification write failure'); END;"}).unwrap();
        let confirmation = allow.then_some(expected);
        assert_eq!(
            owner.approve_with_configuration("completed-human", &id, allow, confirmation.clone()),
            Err(CollaborationError::Storage)
        );
        assert_eq!(owner.state().unwrap().approvals[&id].decision, Some(allow));
        let task_id = TaskId::new(task).unwrap();
        let before = owner.application.task(&task_id).unwrap();
        assert_eq!(before.task.runs().len(), usize::from(allow));
        db.execute_batch("DROP TRIGGER fail_completed_reply")
            .unwrap();
        drop(db);
        owner
            .control(
                "paused-after-commit",
                owner.state().unwrap().version,
                "pause",
            )
            .unwrap();
        owner
            .approve_with_configuration("completed-human", &id, allow, confirmation.clone())
            .unwrap();
        owner
            .approve_with_configuration("completed-human", &id, allow, confirmation)
            .unwrap();
        assert_eq!(owner.application.task(&task_id).unwrap(), before);
        assert_eq!(owner.state().unwrap().control, LabControl::Paused);
        if !allow {
            assert_eq!(
                owner
                    .conversation
                    .messages(None, None, 256)
                    .unwrap()
                    .items
                    .iter()
                    .filter(|message| message.id == "completed-human-decision")
                    .count(),
                1
            );
        }
        owner.shutdown().unwrap();
    }
}
