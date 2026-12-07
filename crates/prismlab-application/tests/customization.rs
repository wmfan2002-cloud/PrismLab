#[path = "support/run_admission.rs"]
mod run_admission;
mod support;

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use prismlab_application::*;
use prismlab_domain::{TaskControl, TaskId, TaskStatus};
use support::{FileDb, TestPolicy, requirements, submission};

#[derive(Debug, Clone, Default)]
struct CustomizationPolicy {
    base: TestPolicy,
    deny_downstream_create: Arc<AtomicBool>,
}

impl Policy for CustomizationPolicy {
    fn authenticate(&self, credential: &str) -> Result<Principal, PolicyDenied> {
        if let Some(binding) = credential.strip_prefix("runtime/") {
            let (task, run) = binding.split_once('/').ok_or(PolicyDenied)?;
            return Ok(Principal {
                project: "project".into(),
                subject: "native-runtime".into(),
                role: Role::Runtime {
                    task: task.into(),
                    run: run.into(),
                    instance: "worker".into(),
                },
            });
        }
        self.base.authenticate(credential)
    }

    fn authorize(
        &self,
        principal: &Principal,
        operation: PolicyOperation<'_>,
    ) -> Result<(), PolicyDenied> {
        if let PolicyOperation::Command {
            task,
            command: Command::Create { .. },
        } = &operation
            && task.id().as_str() == "downstream"
            && self.deny_downstream_create.load(Ordering::SeqCst)
        {
            return Err(PolicyDenied);
        }
        self.base.authorize(principal, operation)
    }
}

type App = Application<CustomizationPolicy>;

fn app(file: &FileDb) -> App {
    Application::new(file.open(), CustomizationPolicy::default())
}

fn tid(task: &str) -> TaskId {
    TaskId::new(task).unwrap()
}

fn definition() -> PlanDefinition {
    PlanDefinition {
        name: "Research and verify".into(),
        description: "An editable DAG, not a mandatory workflow".into(),
        roles: vec![RoleDefinition {
            role_id: "researcher".into(),
            label: "Researcher".into(),
            instructions: "Keep evidence with conclusions".into(),
        }],
        steps: ["upstream", "downstream"]
            .into_iter()
            .map(|id| StepDefinition {
                step_id: id.into(),
                title: id.into(),
                role_id: "researcher".into(),
                requirements: requirements(id),
                depends_on: if id == "downstream" {
                    vec!["upstream".into()]
                } else {
                    vec![]
                },
                review_policy: ReviewPolicy::CoordinatorOrUser,
                execution: ExecutionIntent {
                    model: ModelSelection::Inherit {},
                    tools: ToolSelection::Inherit {},
                    per_run_max_turns: Some(2),
                },
            })
            .collect(),
    }
}

fn single_step() -> PlanDefinition {
    let mut value = definition();
    value.steps.truncate(1);
    value
}

fn bindings() -> BTreeMap<String, String> {
    BTreeMap::from([("researcher".into(), "worker".into())])
}

fn create_plan(definition: PlanDefinition) -> PlanCommand {
    PlanCommand::Create {
        template_ref: Some(TemplateRef {
            template_id: "starting-point".into(),
            version: "3".into(),
        }),
        definition,
        role_bindings: bindings(),
    }
}

fn materialize_command(definition: &PlanDefinition) -> PlanCommand {
    PlanCommand::Materialize {
        coordinator: Some("coordinator".into()),
        tasks: definition
            .steps
            .iter()
            .map(|step| PlanTask {
                step_id: step.step_id.clone(),
                task_id: step.step_id.clone(),
            })
            .collect(),
    }
}

fn materialize(app: &mut App, definition: PlanDefinition) -> PlanView {
    let command = materialize_command(&definition);
    app.change_plan("user", "create-plan", "plan", 0, create_plan(definition))
        .unwrap();
    app.change_plan("user", "materialize", "plan", 1, command)
        .unwrap()
}

fn request(app: &App, task: &str, id: &str, command: Command) -> CommandRequest {
    CommandRequest {
        id: id.into(),
        task_id: tid(task),
        expected_version: (!matches!(command, Command::RecordFact(_)))
            .then(|| app.task(&tid(task)).map_or(0, |view| view.version)),
        command,
    }
}

fn execute(app: &mut App, actor: &str, task: &str, id: &str, command: Command) -> CommandResult {
    let request = request(app, task, id, command);
    app.execute(actor, request).unwrap()
}

fn snapshot() -> ExecutionSnapshot {
    // The host supplies resolved native configuration; the Application must
    // replace provenance, role, cap and dependency evidence from its own store.
    ExecutionSnapshot {
        template_ref: None,
        plan_id: "untrusted-provenance".into(),
        plan_version: "999".into(),
        step_id: "untrusted-step".into(),
        instance: SnapshotInstance {
            reasoning_effort: None,
            service_tier: None,
            fast_mode: None,
            ultracode: None,
            instance_id: "worker".into(),
            version: "7".into(),
            label: "Selected Claude".into(),
            runtime: "claude".into(),
        },
        role: RoleDefinition {
            role_id: "untrusted-role".into(),
            label: "Untrusted".into(),
            instructions: "not the saved instructions".into(),
        },
        mode: "fine".into(),
        model: ResolvedModel {
            kind: "explicit".into(),
            id: Some("selected-model".into()),
            source: "instance".into(),
        },
        tools: ResolvedTools {
            requested_resources: vec![],
            frozen_set: None,
            strategy: "claude_fine_restricted".into(),
            builtin_tools: Some(vec!["Read".into()]),
            external_mcp: "disabled".into(),
            skills: "disabled".into(),
            selection_supported: true,
        },
        per_run_max_turns: Some(999),
        project_max_turns_at_dispatch: 20,
        dependencies: vec![DependencyAcceptance {
            task_id: "invented-dependency".into(),
            revision: 99,
            acceptance_id: "invented-acceptance".into(),
        }],
        native_configuration_source: "owned_instance_profile".into(),
    }
}

fn authorization(task: &str) -> Command {
    Command::Authorize {
        authorization: format!("{task}-grant"),
        revision: 1,
        instance: "worker".into(),
        target: Target::NewRun,
    }
}

fn grant(app: &mut App, task: &str) -> CommandResult {
    let request = request(
        app,
        task,
        &format!("{task}-grant-command"),
        authorization(task),
    );
    app.execute_configured("user", request, Some(snapshot()))
        .unwrap()
}

#[test]
fn pinned_template_snapshot_cannot_be_authorized_by_coordinator_or_drop_requested_resources() {
    let file = FileDb::new();
    let mut app = app(&file);
    let reference = ToolResourceRef {
        resource_id: "review".into(),
        version: "1".into(),
        kind: ToolResourceKind::Skill,
    };
    let mut definition = single_step();
    definition.steps[0].execution.tools = ToolSelection::InheritPlusPinned {
        resources: vec![reference.clone()],
    };
    materialize(&mut app, definition);
    let request = request(
        &app,
        "upstream",
        "pinned-authorization",
        authorization("upstream"),
    );
    assert_eq!(
        app.execute_configured("user", request.clone(), Some(snapshot())),
        Err(ApplicationError::ConfigurationConfirmationRequired)
    );
    let resource = FrozenToolResource {
        reference,
        name: "Review".into(),
        source: ToolResourceOrigin::PrivateUserLibrary,
        requirements: vec![ResourceRequirement::LoadInstructions],
        data_flow: vec![ResourceDataFlow::PackageTextToNativeAndModel],
    };
    let mut frozen = snapshot();
    frozen.tools = ResolvedTools {
        strategy: "inherit_plus_pinned".into(),
        builtin_tools: None,
        external_mcp: "inherited_plus_pinned".into(),
        skills: "inherited_plus_pinned".into(),
        selection_supported: true,
        requested_resources: vec![resource.clone()],
        frozen_set: Some(FrozenToolSet {
            snapshot_id: "snapshot".into(),
            capture_id: "capture".into(),
            scope: ToolResourceScope {
                project_id: "project".into(),
                conversation_id: "conversation".into(),
            },
            resources: vec![resource],
        }),
    };
    assert_eq!(
        app.execute_configured("coordinator", request.clone(), Some(frozen.clone())),
        Err(ApplicationError::Forbidden)
    );
    app.execute_configured("user", request, Some(frozen.clone()))
        .unwrap();
    assert_eq!(
        app.execution_grant(&tid("upstream"), "upstream-grant")
            .unwrap()
            .unwrap()
            .tools,
        frozen.tools
    );
}

fn dispatch_command(task: &str) -> Command {
    Command::Dispatch {
        run: format!("{task}-run"),
        authorization: format!("{task}-grant"),
        retry: None,
    }
}

fn dispatch(app: &mut App, task: &str) -> CommandResult {
    grant(app, task);
    execute(
        app,
        "user",
        task,
        &format!("{task}-dispatch"),
        dispatch_command(task),
    )
}

fn record(app: &mut App, task: &str, id: &str, kind: FactKind) -> CommandResult {
    execute(
        app,
        &format!("runtime/{task}/{task}-run"),
        task,
        &format!("{task}-{id}"),
        Command::RecordFact(Fact {
            run_id: format!("{task}-run"),
            revision: 1,
            instance_id: "worker".into(),
            kind,
        }),
    )
}

fn submit(app: &mut App, task: &str) -> CommandResult {
    record(app, task, "started", FactKind::Started);
    record(
        app,
        task,
        "adopted",
        FactKind::Adoption {
            authorization: format!("{task}-grant"),
        },
    );
    record(
        app,
        task,
        "submitted",
        FactKind::Submitted(submission(&format!("{task}-submission"))),
    )
}

fn review(task: &str, id: &str, outcome: ReviewResult) -> Command {
    Command::Review(Review {
        id: id.into(),
        submission_id: format!("{task}-submission"),
        revision: 1,
        outcome,
        rationale: "Compared the delivered artifact against every criterion".into(),
        assessments: vec![Assessment {
            criterion_index: 0,
            verdict: match outcome {
                ReviewResult::Accepted => Verdict::Satisfied,
                ReviewResult::NeedsEvidence => Verdict::Uncertain,
                ReviewResult::Rework => Verdict::NotSatisfied,
            },
            evidence: vec![(Source::LabObservation, "Recorded criterion evidence".into())],
        }],
    })
}

fn accept_upstream(app: &mut App, id: &str) {
    execute(
        app,
        "user",
        "upstream",
        id,
        review("upstream", id, ReviewResult::Accepted),
    );
}

fn reopen_upstream(app: &mut App, id: &str) {
    execute(
        app,
        "user",
        "upstream",
        id,
        Command::Reopen {
            destination: ReopenTo::Review,
            reason: "Recheck the prerequisite evidence".into(),
        },
    );
}

#[test]
fn definition_rejects_missing_refs_cycles_and_duplicates_but_accepts_arbitrary_order() {
    let mut invalid = Vec::new();
    let mut value = definition();
    value.steps[1].depends_on = vec!["absent".into()];
    invalid.push(value);
    let mut value = definition();
    value.steps[0].depends_on = vec!["upstream".into()];
    invalid.push(value);
    let mut value = definition();
    value.steps[0].depends_on = vec!["downstream".into()];
    invalid.push(value);
    let mut value = definition();
    value.steps[1].depends_on.push("upstream".into());
    invalid.push(value);
    let mut value = definition();
    value.steps[1].step_id = "upstream".into();
    invalid.push(value);
    let mut value = definition();
    value.roles.push(value.roles[0].clone());
    invalid.push(value);
    let mut value = definition();
    value.steps[0].role_id = "absent-role".into();
    invalid.push(value);
    for definition in invalid {
        assert_eq!(definition.validate(), Err(ApplicationError::InvalidPlan));
    }
    let mut reversed = definition();
    reversed.steps.reverse();
    assert_eq!(reversed.validate(), Ok(()));
    let mut branched = definition();
    let mut branch = branched.steps[1].clone();
    branch.step_id = "branch".into();
    branched.steps.push(branch);
    let mut join = branched.steps[1].clone();
    join.step_id = "join".into();
    join.depends_on = vec!["downstream".into(), "branch".into()];
    branched.steps.insert(0, join);
    assert_eq!(branched.validate(), Ok(()));
}

#[test]
fn definition_validates_requirements_configuration_and_decimal_versions() {
    for cap in [0, 10_001] {
        let mut value = definition();
        value.steps[0].execution.per_run_max_turns = Some(cap);
        assert_eq!(value.validate(), Err(ApplicationError::InvalidPlan));
    }
    for tools in [vec!["Write"], vec!["Read", "Read"]] {
        let mut value = definition();
        value.steps[0].execution.tools = ToolSelection::Selected {
            builtin_tools: tools.into_iter().map(str::to_owned).collect(),
            mcp_servers: vec![],
            skills: vec![],
        };
        assert_eq!(value.validate(), Err(ApplicationError::InvalidPlan));
    }
    let mut value = definition();
    value.steps[0].execution.tools = ToolSelection::Selected {
        builtin_tools: vec![],
        mcp_servers: vec!["same".into(), "same".into()],
        skills: vec![],
    };
    assert_eq!(value.validate(), Err(ApplicationError::InvalidPlan));
    value.steps[0].execution.tools = ToolSelection::Selected {
        builtin_tools: vec![
            "Read".into(),
            "Edit".into(),
            "Bash".into(),
            "PowerShell".into(),
        ],
        mcp_servers: vec![],
        skills: vec![],
    };
    value.steps[0].execution.model = ModelSelection::Explicit { id: "model".into() };
    value.steps[0].execution.per_run_max_turns = None;
    assert_eq!(value.validate(), Ok(()));
    value.steps[0].execution.model = ModelSelection::Explicit { id: " ".into() };
    assert_eq!(value.validate(), Err(ApplicationError::InvalidPlan));
    let mut value = definition();
    value.steps[0].requirements.goal.clear();
    assert_eq!(value.validate(), Err(ApplicationError::InvalidPlan));
    for version in [
        "",
        "0",
        "-1",
        " 1",
        "1.0",
        "9223372036854775807",
        "18446744073709551616",
    ] {
        assert_eq!(
            customization_version(version),
            Err(ApplicationError::InvalidInput)
        );
    }
    assert_eq!(customization_version("12"), Ok(12));
    assert!(
        TemplateRef {
            template_id: "template".into(),
            version: "2".into()
        }
        .validate()
        .is_ok()
    );
}

#[test]
fn template_based_plan_commands_require_user_and_are_cas_checked_idempotent_and_durable() {
    let file = FileDb::new();
    let mut app = app(&file);
    let create = create_plan(definition());
    for actor in ["coordinator", "worker", "dispatch", "unknown"] {
        assert_eq!(
            app.change_plan(actor, "create", "plan", 0, create.clone()),
            Err(ApplicationError::Forbidden)
        );
    }
    assert_eq!(
        app.change_plan("wrong-project", "create", "plan", 0, create.clone()),
        Err(ApplicationError::ProjectMismatch)
    );
    assert!(app.plans().unwrap().is_empty());
    let first = app
        .change_plan("user", "create", "plan", 0, create.clone())
        .unwrap();
    assert_eq!(first.version, "1");
    assert_eq!(first.state, PlanState::Draft);
    assert!(first.tasks.is_empty());
    assert_eq!(
        app.change_plan("user", "create", "plan", 0, create.clone())
            .unwrap(),
        first
    );
    assert_eq!(
        app.change_plan("user", "duplicate-create", "plan", 0, create.clone()),
        Err(ApplicationError::VersionConflict)
    );
    let mut changed = definition();
    changed.name = "Revised plan".into();
    assert_eq!(
        app.change_plan("user", "create", "plan", 0, create_plan(changed.clone())),
        Err(ApplicationError::IdempotencyConflict)
    );
    let update = PlanCommand::Update {
        definition: changed,
        role_bindings: bindings(),
    };
    assert_eq!(
        app.change_plan("user", "update", "plan", 0, update.clone()),
        Err(ApplicationError::VersionConflict)
    );
    let second = app
        .change_plan("user", "update", "plan", 1, update.clone())
        .unwrap();
    assert_eq!(second.version, "2");
    assert_eq!(
        app.change_plan("user", "update", "plan", 1, update)
            .unwrap(),
        second
    );
    assert_eq!(
        app.change_plan("user", "create", "plan", 0, create)
            .unwrap(),
        first
    );
    drop(app);
    let app = self::app(&file);
    assert_eq!(app.plan("plan").unwrap(), second);
    assert_eq!(app.plans().unwrap(), [second]);
    assert_eq!(app.task(&tid("upstream")), Err(ApplicationError::NotFound));
}

#[test]
fn coordinator_plan_origin_and_exact_command_recovery_preserve_user_and_runtime_boundaries() {
    let file = FileDb::new();
    let mut app = app(&file);
    let create = PlanCommand::Create {
        template_ref: None,
        definition: definition(),
        role_bindings: bindings(),
    };
    for actor in ["worker", "runtime", "dispatch"] {
        assert_eq!(
            app.change_plan(actor, "forbidden", "plan", 0, create.clone()),
            Err(ApplicationError::Forbidden)
        );
        assert_eq!(
            app.plan_command_result(actor, "forbidden", "plan", 0, &create),
            Err(ApplicationError::Forbidden)
        );
    }
    let saved = app
        .change_plan("coordinator", "record", "plan", 0, create.clone())
        .unwrap();
    assert_eq!(saved.created_by.as_deref(), Some("coordinator"));
    assert_eq!(
        app.plan_command_result("coordinator", "record", "plan", 0, &create)
            .unwrap(),
        Some(saved)
    );
    assert_eq!(
        app.plan_command_result("user", "record", "plan", 0, &create),
        Err(ApplicationError::IdempotencyConflict)
    );
    let command = materialize_command(&definition());
    let mut forged = command.clone();
    if let PlanCommand::Materialize { coordinator, .. } = &mut forged {
        *coordinator = Some("other".into());
    }
    assert_eq!(
        app.change_plan("coordinator", "forged", "plan", 1, forged),
        Err(ApplicationError::Forbidden)
    );
    let generated = app
        .change_plan("coordinator", "fix", "plan", 1, command.clone())
        .unwrap();
    assert_eq!(
        app.plan_command_result("coordinator", "fix", "plan", 1, &command)
            .unwrap(),
        Some(generated.clone())
    );
    assert_eq!(
        app.change_plan("coordinator", "fix", "plan", 1, command.clone())
            .unwrap(),
        generated
    );
    assert_eq!(
        app.change_plan("coordinator", "fresh", "plan", 1, command),
        Err(ApplicationError::InvalidTransition)
    );
    assert!(app.task(&tid("upstream")).unwrap().task.runs().is_empty());
    drop(app);
    let restored = self::app(&file);
    assert_eq!(restored.plan("plan").unwrap(), generated);
}

#[test]
fn materialize_rolls_back_all_tasks_and_metadata_then_retries_without_duplicate_work() {
    let file = FileDb::new();
    let policy = CustomizationPolicy::default();
    let denied = policy.deny_downstream_create.clone();
    let mut app = Application::new(file.open(), policy);
    let original = app
        .change_plan("user", "create", "plan", 0, create_plan(definition()))
        .unwrap();
    let command = materialize_command(&definition());
    denied.store(true, Ordering::SeqCst);
    assert_eq!(
        app.change_plan("user", "materialize", "plan", 1, command.clone()),
        Err(ApplicationError::PolicyDenied)
    );
    assert_eq!(app.plan("plan").unwrap(), original);
    for task in ["upstream", "downstream"] {
        assert_eq!(app.task(&tid(task)), Err(ApplicationError::NotFound));
        assert_eq!(app.task_customization(&tid(task)).unwrap(), None);
    }
    denied.store(false, Ordering::SeqCst);
    let materialized = app
        .change_plan("user", "materialize", "plan", 1, command.clone())
        .unwrap();
    assert_eq!(materialized.version, "2");
    assert_eq!(materialized.state, PlanState::Materialized);
    assert_eq!(materialized.tasks.len(), 2);
    let views: Vec<_> = materialized
        .tasks
        .iter()
        .map(|mapping| app.task(&tid(&mapping.task_id)).unwrap())
        .collect();
    for view in &views {
        assert_eq!(view.task.status(), TaskStatus::AwaitingAuthorization);
        assert!(view.task.runs().is_empty());
        assert!(view.task.authorizations().is_empty());
    }
    let config = app.task_customization(&tid("downstream")).unwrap().unwrap();
    assert_eq!(config.plan_version, "2");
    assert_eq!(config.default_instance_id, "worker");
    assert_eq!(config.template_ref, materialized.template_ref);
    assert_eq!(
        config.dependencies,
        [DependencyView {
            task_id: "upstream".into(),
            step_id: "upstream".into(),
            title: "upstream".into(),
            current_revision: 1,
            satisfied: false,
            acceptance_id: None,
        }]
    );
    assert_eq!(
        app.change_plan("user", "materialize", "plan", 1, command.clone())
            .unwrap(),
        materialized
    );
    assert_eq!(
        app.change_plan("user", "repeat-materialize", "plan", 1, command)
            .unwrap(),
        materialized
    );
    assert_eq!(
        app.change_plan(
            "user",
            "edit-generated",
            "plan",
            2,
            PlanCommand::Update {
                definition: definition(),
                role_bindings: bindings(),
            }
        ),
        Err(ApplicationError::InvalidTransition)
    );
    drop(app);
    let app = self::app(&file);
    assert_eq!(app.plan("plan").unwrap(), materialized);
    assert_eq!(
        app.task_customization(&tid("downstream")).unwrap(),
        Some(config)
    );
    for view in views {
        assert_eq!(app.task(view.task.id()).unwrap(), view);
    }
}

#[test]
fn incomplete_bindings_and_invalid_task_mappings_create_no_partial_tasks() {
    let file = FileDb::new();
    let mut app = app(&file);
    let mut create = create_plan(definition());
    if let PlanCommand::Create { role_bindings, .. } = &mut create {
        role_bindings.clear();
    }
    app.change_plan("user", "create", "plan", 0, create)
        .unwrap();
    assert_eq!(
        app.change_plan(
            "user",
            "missing-binding",
            "plan",
            1,
            materialize_command(&definition())
        ),
        Err(ApplicationError::InvalidPlan)
    );
    app.change_plan(
        "user",
        "bind",
        "plan",
        1,
        PlanCommand::Update {
            definition: definition(),
            role_bindings: bindings(),
        },
    )
    .unwrap();
    for (id, tasks) in [
        (
            "missing-step",
            vec![PlanTask {
                step_id: "upstream".into(),
                task_id: "upstream".into(),
            }],
        ),
        (
            "duplicate-task",
            vec![
                PlanTask {
                    step_id: "upstream".into(),
                    task_id: "same".into(),
                },
                PlanTask {
                    step_id: "downstream".into(),
                    task_id: "same".into(),
                },
            ],
        ),
        (
            "duplicate-step",
            vec![
                PlanTask {
                    step_id: "upstream".into(),
                    task_id: "first".into(),
                },
                PlanTask {
                    step_id: "upstream".into(),
                    task_id: "second".into(),
                },
            ],
        ),
        (
            "unknown-step",
            vec![
                PlanTask {
                    step_id: "upstream".into(),
                    task_id: "upstream".into(),
                },
                PlanTask {
                    step_id: "missing".into(),
                    task_id: "downstream".into(),
                },
            ],
        ),
    ] {
        assert_eq!(
            app.change_plan(
                "user",
                id,
                "plan",
                2,
                PlanCommand::Materialize {
                    coordinator: None,
                    tasks
                }
            ),
            Err(ApplicationError::InvalidPlan)
        );
        assert_eq!(app.task(&tid("upstream")), Err(ApplicationError::NotFound));
        assert_eq!(app.plan("plan").unwrap().version, "2");
    }
    execute(
        &mut app,
        "user",
        "downstream",
        "existing",
        Command::Create {
            coordinator: None,
            requirements: requirements("existing ordinary task"),
        },
    );
    assert_eq!(
        app.change_plan(
            "user",
            "collision",
            "plan",
            2,
            materialize_command(&definition())
        ),
        Err(ApplicationError::InvalidPlan)
    );
    assert_eq!(app.task(&tid("upstream")), Err(ApplicationError::NotFound));
    assert_eq!(app.task_customization(&tid("downstream")).unwrap(), None);
}

#[test]
fn legacy_authorization_remains_usable_while_plan_runs_require_and_keep_a_frozen_snapshot() {
    let file = FileDb::new();
    let mut app = app(&file);
    execute(
        &mut app,
        "user",
        "ordinary",
        "ordinary-create",
        Command::Create {
            coordinator: None,
            requirements: requirements("ordinary"),
        },
    );
    execute(
        &mut app,
        "user",
        "ordinary",
        "ordinary-grant-command",
        authorization("ordinary"),
    );
    execute(
        &mut app,
        "user",
        "ordinary",
        "ordinary-dispatch",
        dispatch_command("ordinary"),
    );
    let legacy = app
        .run_customization(&tid("ordinary"), "ordinary-run")
        .unwrap();
    assert_eq!(legacy.execution_snapshot, None);
    assert_eq!(legacy.authorized_turn_limit, None);
    assert!(legacy.budget_grants.is_empty());
    materialize(&mut app, single_step());
    let bare_dispatch = request(
        &app,
        "upstream",
        "bare-dispatch",
        dispatch_command("upstream"),
    );
    assert_eq!(
        app.execute("user", bare_dispatch),
        Err(ApplicationError::ConfigurationConfirmationRequired)
    );
    let authorize = request(
        &app,
        "upstream",
        "configured-grant",
        authorization("upstream"),
    );
    assert_eq!(
        app.execute("user", authorize.clone()),
        Err(ApplicationError::ConfigurationConfirmationRequired)
    );
    let mut wrong = snapshot();
    wrong.instance.instance_id = "different-worker".into();
    assert_eq!(
        app.execute_configured("user", authorize.clone(), Some(wrong)),
        Err(ApplicationError::BindingMismatch)
    );
    let result = app
        .execute_configured("user", authorize.clone(), Some(snapshot()))
        .unwrap();
    let frozen = app
        .execution_grant(&tid("upstream"), "upstream-grant")
        .unwrap()
        .unwrap();
    assert_eq!(frozen.plan_id, "plan");
    assert_eq!(frozen.plan_version, "2");
    assert_eq!(frozen.step_id, "upstream");
    assert_eq!(frozen.role, definition().roles[0]);
    assert_eq!(frozen.per_run_max_turns, Some(2));
    assert!(frozen.dependencies.is_empty());
    assert_eq!(frozen.instance.version, "7");
    let mut changed = snapshot();
    changed.instance.version = "8".into();
    changed.model.id = Some("new-instance-model".into());
    assert_eq!(
        app.execute_configured("user", authorize, Some(changed))
            .unwrap(),
        result
    );
    execute(
        &mut app,
        "user",
        "upstream",
        "dispatch",
        dispatch_command("upstream"),
    );
    assert_eq!(
        app.run_customization(&tid("upstream"), "upstream-run")
            .unwrap()
            .execution_snapshot,
        Some(frozen.clone())
    );
    drop(app);
    let app = self::app(&file);
    assert_eq!(
        app.run_customization(&tid("upstream"), "upstream-run")
            .unwrap()
            .execution_snapshot,
        Some(frozen)
    );
}

#[test]
fn dependencies_require_current_acceptance_and_are_consumed_again_at_dispatch() {
    let file = FileDb::new();
    let mut app = app(&file);
    materialize(&mut app, definition());
    let blocked = request(
        &app,
        "downstream",
        "downstream-grant-command",
        authorization("downstream"),
    );
    assert_eq!(
        app.execute_configured("user", blocked.clone(), Some(snapshot())),
        Err(ApplicationError::DependencyUnsatisfied)
    );
    assert!(
        app.execution_grant(&tid("downstream"), "downstream-grant")
            .unwrap()
            .is_none()
    );
    dispatch(&mut app, "upstream");
    submit(&mut app, "upstream");
    record(
        &mut app,
        "upstream",
        "exited",
        FactKind::Exited(Exit::Succeeded),
    );
    assert_eq!(
        app.execute_configured("user", blocked.clone(), Some(snapshot())),
        Err(ApplicationError::DependencyUnsatisfied)
    );
    accept_upstream(&mut app, "first-acceptance");
    app.execute_configured("user", blocked, Some(snapshot()))
        .unwrap();
    let grant = app
        .execution_grant(&tid("downstream"), "downstream-grant")
        .unwrap()
        .unwrap();
    assert_eq!(grant.dependencies[0].acceptance_id, "first-acceptance");
    reopen_upstream(&mut app, "reopen-before-dispatch");
    let dispatch = request(
        &app,
        "downstream",
        "downstream-dispatch",
        dispatch_command("downstream"),
    );
    assert_eq!(
        app.execute("user", dispatch.clone()),
        Err(ApplicationError::DependencyUnsatisfied)
    );
    assert!(app.task(&tid("downstream")).unwrap().task.runs().is_empty());
    accept_upstream(&mut app, "second-acceptance");
    app.execute("user", dispatch).unwrap();
    let run = app
        .run_customization(&tid("downstream"), "downstream-run")
        .unwrap();
    assert_eq!(
        run.execution_snapshot.unwrap().dependencies,
        [DependencyAcceptance {
            task_id: "upstream".into(),
            revision: 1,
            acceptance_id: "second-acceptance".into()
        }]
    );
    assert!(!run.dependency_premise_changed);
    let dep = &app
        .task_customization(&tid("downstream"))
        .unwrap()
        .unwrap()
        .dependencies[0];
    assert!(dep.satisfied);
    assert_eq!(dep.acceptance_id.as_deref(), Some("second-acceptance"));
}

#[test]
fn all_user_required_review_outcomes_block_coordinator_without_blocking_feedback() {
    for outcome in [
        ReviewResult::Accepted,
        ReviewResult::NeedsEvidence,
        ReviewResult::Rework,
    ] {
        let file = FileDb::new();
        let mut app = app(&file);
        let mut definition = single_step();
        definition.steps[0].review_policy = ReviewPolicy::UserRequired;
        materialize(&mut app, definition);
        dispatch(&mut app, "upstream");
        let submission = submit(&mut app, "upstream");
        let before = app.task(&tid("upstream")).unwrap();
        let review = request(
            &app,
            "upstream",
            "review",
            review("upstream", "decision", outcome),
        );
        assert_eq!(
            app.execute("coordinator", review.clone()),
            Err(ApplicationError::HumanReviewRequired)
        );
        assert_eq!(app.task(&tid("upstream")).unwrap(), before);
        let feedback = app
            .claim_message(
                "dispatch",
                submission.outbox_ids[0],
                "feedback".into(),
                0,
                10,
            )
            .unwrap();
        let ticket = app.begin_delivery("dispatch", &feedback, 1).unwrap();
        assert_eq!(ticket.message().kind, MessageKind::Feedback);
        assert_eq!(
            ticket.message().recipient,
            Recipient::Instance("coordinator".into())
        );
        app.finish_write(&ticket, WriteReceipt::Written { bytes: 1 })
            .unwrap();
        app.execute("user", review).unwrap();
        let reviewed = app.task(&tid("upstream")).unwrap();
        assert_eq!(reviewed.task.reviews().len(), 1);
        assert_eq!(
            reviewed.task.status(),
            match outcome {
                ReviewResult::Accepted => TaskStatus::Completed,
                ReviewResult::NeedsEvidence => TaskStatus::AwaitingReview,
                ReviewResult::Rework => TaskStatus::AwaitingAuthorization,
            }
        );
    }
    let file = FileDb::new();
    let mut app = app(&file);
    materialize(&mut app, single_step());
    dispatch(&mut app, "upstream");
    submit(&mut app, "upstream");
    execute(
        &mut app,
        "coordinator",
        "upstream",
        "normal-review",
        review("upstream", "normal-review", ReviewResult::Accepted),
    );
    assert_eq!(
        app.task(&tid("upstream")).unwrap().task.status(),
        TaskStatus::Completed
    );
}

#[test]
fn reopening_upstream_keeps_downstream_facts_but_blocks_new_work_delivery_and_start() {
    let file = FileDb::new();
    let mut app = app(&file);
    materialize(&mut app, definition());
    dispatch(&mut app, "upstream");
    submit(&mut app, "upstream");
    accept_upstream(&mut app, "accepted");
    let message = dispatch(&mut app, "downstream").outbox_ids[0];
    let claim = app
        .claim_message("dispatch", message, "claimed-before-reopen".into(), 0, 10)
        .unwrap();
    let prepared = app
        .execute_session(
            "dispatch",
            SessionCommandRequest {
                id: "prepare-downstream".into(),
                session_id: "downstream-session".into(),
                expected_version: Some(0),
                command: SessionCommand::Prepare(SessionIntent {
                    project: "project".into(),
                    instance: "worker".into(),
                    runtime: "fixture".into(),
                    runtime_version: "1.0-test".into(),
                    private_state_dir: file.0.with_extension("owned-native-state"),
                    creation_attempt: "create-attempt".into(),
                    run_binding: Some(SessionRunBinding {
                        task: "downstream".into(),
                        run: "downstream-run".into(),
                        revision: 1,
                    }),
                }),
            },
        )
        .unwrap();
    let before = app.task(&tid("downstream")).unwrap();
    let frozen = app
        .run_customization(&tid("downstream"), "downstream-run")
        .unwrap()
        .execution_snapshot;
    reopen_upstream(&mut app, "reopened");
    assert_eq!(app.task(&tid("downstream")).unwrap(), before);
    let after = app
        .run_customization(&tid("downstream"), "downstream-run")
        .unwrap();
    assert_eq!(after.execution_snapshot, frozen);
    assert!(after.dependency_premise_changed);
    assert_eq!(
        app.check_work_dependencies(&tid("downstream")),
        Err(ApplicationError::DependencyUnsatisfied)
    );
    assert_eq!(
        app.admit_run_turn(&tid("downstream"), "downstream-run", "new-input"),
        Err(ApplicationError::DependencyUnsatisfied)
    );
    let authorize = request(
        &app,
        "downstream",
        "blocked-new-grant",
        Command::Authorize {
            authorization: "next-grant".into(),
            revision: 1,
            instance: "worker".into(),
            target: Target::NewRun,
        },
    );
    assert_eq!(
        app.execute_configured("user", authorize, Some(snapshot())),
        Err(ApplicationError::DependencyUnsatisfied)
    );
    assert_eq!(
        app.begin_delivery("dispatch", &claim, 1).unwrap_err(),
        ApplicationError::DependencyUnsatisfied
    );
    assert_eq!(app.outbox(message).unwrap().state, DeliveryState::Claimed);
    assert_eq!(
        app.execute_session(
            "dispatch",
            SessionCommandRequest {
                id: "begin-downstream".into(),
                session_id: "downstream-session".into(),
                expected_version: Some(prepared.record.version),
                command: SessionCommand::BeginCreation,
            }
        )
        .unwrap_err(),
        ApplicationError::DependencyUnsatisfied
    );
    assert_eq!(
        app.session("downstream-session")
            .unwrap()
            .current_attempt()
            .state,
        SessionAttemptState::Planned
    );
    app.recover_expired("dispatch", 10).unwrap();
    assert_eq!(
        app.claim_message("dispatch", message, "claim-after-reopen".into(), 11, 10),
        Err(ApplicationError::DependencyUnsatisfied)
    );
    assert_eq!(app.outbox(message).unwrap().state, DeliveryState::Queued);
    // Actual observations still return after a prerequisite changes. They are
    // not permission to launch or replay work, and must not be discarded.
    submit(&mut app, "downstream");
    assert_eq!(
        app.task(&tid("downstream")).unwrap().task.status(),
        TaskStatus::AwaitingReview
    );
    assert_eq!(
        app.run_customization(&tid("downstream"), "downstream-run")
            .unwrap()
            .execution_snapshot,
        frozen
    );
}

#[test]
fn run_turn_admission_is_idempotent_and_user_budget_grants_restore_the_same_run() {
    let file = FileDb::new();
    let mut app = app(&file);
    materialize(&mut app, single_step());
    dispatch(&mut app, "upstream");
    let task = tid("upstream");
    let original = app
        .run_customization(&task, "upstream-run")
        .unwrap()
        .execution_snapshot;
    app.admit_run_turn(&task, "upstream-run", "turn-1").unwrap();
    app.admit_run_turn(&task, "upstream-run", "turn-1").unwrap();
    assert_eq!(
        app.run_customization(&task, "upstream-run")
            .unwrap()
            .admitted_turns,
        1
    );
    assert_eq!(
        app.admit_run_turn(&task, "different-run", "turn-1"),
        Err(ApplicationError::IdempotencyConflict)
    );
    assert_eq!(
        app.admit_run_turn(&task, "missing-run", "fresh-turn"),
        Err(ApplicationError::NotFound)
    );
    app.admit_run_turn(&task, "upstream-run", "turn-2").unwrap();
    assert_eq!(
        app.admit_run_turn(&task, "upstream-run", "turn-3"),
        Err(ApplicationError::BudgetExhausted)
    );
    let exhausted = app.run_customization(&task, "upstream-run").unwrap();
    assert_eq!(exhausted.admitted_turns, 2);
    assert!(exhausted.turn_budget_exhausted);
    let version = app.task(&task).unwrap().version;
    for actor in ["coordinator", "worker", "dispatch"] {
        assert_eq!(
            app.grant_run_budget(
                actor,
                "extend",
                &task,
                "upstream-run",
                version,
                2,
                3,
                "One additional answer"
            ),
            Err(ApplicationError::Forbidden)
        );
    }
    assert_eq!(
        app.grant_run_budget(
            "user",
            "extend",
            &task,
            "upstream-run",
            version - 1,
            2,
            3,
            "One additional answer"
        ),
        Err(ApplicationError::VersionConflict)
    );
    assert_eq!(
        app.grant_run_budget(
            "user",
            "extend",
            &task,
            "upstream-run",
            version,
            1,
            3,
            "One additional answer"
        ),
        Err(ApplicationError::VersionConflict)
    );
    for new_limit in [2, 10_001] {
        assert_eq!(
            app.grant_run_budget(
                "user",
                "invalid-limit",
                &task,
                "upstream-run",
                version,
                2,
                new_limit,
                "One additional answer"
            ),
            Err(ApplicationError::InvalidInput)
        );
    }
    let granted = app
        .grant_run_budget(
            "user",
            "extend",
            &task,
            "upstream-run",
            version,
            2,
            3,
            "One additional answer",
        )
        .unwrap();
    assert_eq!(granted.version, version + 1);
    assert_eq!(
        app.grant_run_budget(
            "user",
            "extend",
            &task,
            "upstream-run",
            version,
            2,
            3,
            "One additional answer"
        )
        .unwrap(),
        granted
    );
    assert_eq!(
        app.grant_run_budget(
            "user",
            "extend",
            &task,
            "upstream-run",
            version,
            2,
            4,
            "Changed request"
        ),
        Err(ApplicationError::IdempotencyConflict)
    );
    let restored = app.run_customization(&task, "upstream-run").unwrap();
    assert_eq!(restored.execution_snapshot, original);
    assert_eq!(restored.authorized_turn_limit, Some(3));
    assert!(!restored.turn_budget_exhausted);
    assert_eq!(
        restored.budget_grants,
        [RunBudgetGrant {
            command_id: "extend".into(),
            previous_limit: 2,
            new_limit: 3,
            reason: "One additional answer".into()
        }]
    );
    app.admit_run_turn(&task, "upstream-run", "turn-3").unwrap();
    app.admit_run_turn(&task, "upstream-run", "turn-3").unwrap();
    assert_eq!(
        app.admit_run_turn(&task, "upstream-run", "turn-4"),
        Err(ApplicationError::BudgetExhausted)
    );
    let saved = app.run_customization(&task, "upstream-run").unwrap();
    assert_eq!(saved.admitted_turns, 3);
    assert_eq!(app.task(&task).unwrap().task.runs().len(), 1);
    drop(app);
    let app = self::app(&file);
    assert_eq!(app.run_customization(&task, "upstream-run").unwrap(), saved);
}

#[test]
fn budget_grants_do_not_resume_paused_work_or_apply_to_ended_cancelled_or_legacy_runs() {
    for end in ["exit", "cancel", "review"] {
        let file = FileDb::new();
        let mut app = app(&file);
        materialize(&mut app, single_step());
        dispatch(&mut app, "upstream");
        match end {
            "exit" => {
                record(
                    &mut app,
                    "upstream",
                    "exit",
                    FactKind::Exited(Exit::Succeeded),
                );
            }
            "cancel" => {
                execute(
                    &mut app,
                    "user",
                    "upstream",
                    "cancel",
                    Command::Cancel {
                        reason: "User ended task".into(),
                    },
                );
            }
            _ => {
                submit(&mut app, "upstream");
                execute(
                    &mut app,
                    "user",
                    "upstream",
                    "rework",
                    review("upstream", "rework", ReviewResult::Rework),
                );
            }
        }
        let version = app.task(&tid("upstream")).unwrap().version;
        assert_eq!(
            app.grant_run_budget(
                "user",
                "extend-ended",
                &tid("upstream"),
                "upstream-run",
                version,
                2,
                3,
                "No new authorization"
            ),
            Err(ApplicationError::InvalidTransition)
        );
    }
    let file = FileDb::new();
    let mut app = app(&file);
    materialize(&mut app, single_step());
    dispatch(&mut app, "upstream");
    execute(
        &mut app,
        "user",
        "upstream",
        "pause",
        Command::Pause {
            reason: "User pause".into(),
        },
    );
    let version = app.task(&tid("upstream")).unwrap().version;
    app.grant_run_budget(
        "user",
        "extend-paused",
        &tid("upstream"),
        "upstream-run",
        version,
        2,
        3,
        "Ready when resumed",
    )
    .unwrap();
    assert_eq!(
        app.task(&tid("upstream")).unwrap().task.control(),
        TaskControl::Paused
    );
    execute(
        &mut app,
        "user",
        "ordinary",
        "ordinary-create",
        Command::Create {
            coordinator: None,
            requirements: requirements("ordinary"),
        },
    );
    execute(
        &mut app,
        "user",
        "ordinary",
        "ordinary-authorize",
        authorization("ordinary"),
    );
    execute(
        &mut app,
        "user",
        "ordinary",
        "ordinary-dispatch",
        dispatch_command("ordinary"),
    );
    for n in 0..4 {
        app.admit_run_turn(
            &tid("ordinary"),
            "ordinary-run",
            &format!("ordinary-turn-{n}"),
        )
        .unwrap();
    }
    let version = app.task(&tid("ordinary")).unwrap().version;
    assert_eq!(
        app.grant_run_budget(
            "user",
            "limit-legacy",
            &tid("ordinary"),
            "ordinary-run",
            version,
            0,
            2,
            "Cannot add a retrospective cap"
        ),
        Err(ApplicationError::VersionConflict)
    );
    assert_eq!(
        app.run_customization(&tid("ordinary"), "ordinary-run")
            .unwrap()
            .authorized_turn_limit,
        None
    );
}

#[test]
fn a_plan_without_a_coordinator_routes_results_to_the_user() {
    let file = FileDb::new();
    let mut app = app(&file);
    app.change_plan("user", "create", "plan", 0, create_plan(single_step()))
        .unwrap();
    app.change_plan(
        "user",
        "materialize",
        "plan",
        1,
        PlanCommand::Materialize {
            coordinator: None,
            tasks: vec![PlanTask {
                step_id: "upstream".into(),
                task_id: "upstream".into(),
            }],
        },
    )
    .unwrap();
    assert!(
        app.task(&tid("upstream"))
            .unwrap()
            .task
            .coordinator()
            .is_none()
    );
    dispatch(&mut app, "upstream");
    let result = submit(&mut app, "upstream");
    let message = app.outbox(result.outbox_ids[0]).unwrap().message;
    assert_eq!(message.recipient, Recipient::User);
    assert_eq!(message.reply_to, Recipient::User);
    accept_upstream(&mut app, "accepted");
    assert_eq!(
        app.task(&tid("upstream")).unwrap().task.status(),
        TaskStatus::Completed
    );
}

#[test]
fn same_run_revision_keeps_the_original_execution_configuration() {
    let file = FileDb::new();
    let mut app = app(&file);
    materialize(&mut app, single_step());
    dispatch(&mut app, "upstream");
    record(&mut app, "upstream", "started", FactKind::Started);
    let original = app
        .run_customization(&tid("upstream"), "upstream-run")
        .unwrap()
        .execution_snapshot;
    execute(
        &mut app,
        "user",
        "upstream",
        "revise",
        Command::Revise {
            revision: 1,
            requirements: requirements("Updated requirements, same Run"),
            reason: "Authorized task refinement".into(),
        },
    );
    let input = execute(
        &mut app,
        "user",
        "upstream",
        "authorize-revision",
        Command::Authorize {
            authorization: "revision-grant".into(),
            revision: 2,
            instance: "worker".into(),
            target: Target::ExistingRun("upstream-run".into()),
        },
    );
    assert_eq!(input.outbox_ids.len(), 1);
    let message = app.outbox(input.outbox_ids[0]).unwrap().message;
    assert_eq!(message.kind, MessageKind::AdoptRevision);
    assert_eq!(message.revision, 2);
    assert_eq!(
        app.run_customization(&tid("upstream"), "upstream-run")
            .unwrap()
            .execution_snapshot,
        original
    );
    assert_eq!(app.task(&tid("upstream")).unwrap().task.runs().len(), 1);
}

#[test]
fn upstream_revision_preserves_started_and_submitted_downstream_runs() {
    for submitted in [false, true] {
        let file = FileDb::new();
        let mut app = app(&file);
        materialize(&mut app, definition());
        dispatch(&mut app, "upstream");
        submit(&mut app, "upstream");
        accept_upstream(&mut app, "accepted");
        dispatch(&mut app, "downstream");
        if submitted {
            submit(&mut app, "downstream");
        } else {
            record(&mut app, "downstream", "started", FactKind::Started);
        }
        let before = app.task(&tid("downstream")).unwrap();
        let frozen = app
            .run_customization(&tid("downstream"), "downstream-run")
            .unwrap()
            .execution_snapshot;
        reopen_upstream(&mut app, "reopened");
        execute(
            &mut app,
            "user",
            "upstream",
            "revise-prerequisite",
            Command::Revise {
                revision: 1,
                requirements: requirements("Revalidate a changed premise"),
                reason: "The original requirement was incomplete".into(),
            },
        );
        assert_eq!(app.task(&tid("downstream")).unwrap(), before);
        let dependency = &app
            .task_customization(&tid("downstream"))
            .unwrap()
            .unwrap()
            .dependencies[0];
        assert_eq!(dependency.current_revision, 2);
        assert!(!dependency.satisfied);
        assert_eq!(dependency.acceptance_id, None);
        let run = app
            .run_customization(&tid("downstream"), "downstream-run")
            .unwrap();
        assert!(run.dependency_premise_changed);
        assert_eq!(run.execution_snapshot, frozen);
        execute(
            &mut app,
            "user",
            "downstream",
            "revise-downstream",
            Command::Revise {
                revision: 1,
                requirements: requirements("Check the changed prerequisite"),
                reason: "User requested adjustment".into(),
            },
        );
        let new_work = request(
            &app,
            "downstream",
            "new-revision-grant",
            Command::Authorize {
                authorization: "revision-grant".into(),
                revision: 2,
                instance: "worker".into(),
                target: Target::ExistingRun("downstream-run".into()),
            },
        );
        assert_eq!(
            app.execute("user", new_work),
            Err(ApplicationError::DependencyUnsatisfied)
        );
        assert_eq!(
            app.run_customization(&tid("downstream"), "downstream-run")
                .unwrap()
                .execution_snapshot,
            frozen
        );
    }
}

#[test]
fn inherit_selection_does_not_silently_discard_an_explicit_override() {
    assert!(
        serde_json::from_str::<ModelSelection>(r#"{"kind":"inherit","id":"ignored-model"}"#)
            .is_err()
    );
    assert!(
        serde_json::from_str::<ToolSelection>(r#"{"kind":"inherit","builtin_tools":["Read"]}"#)
            .is_err()
    );
    assert_eq!(
        serde_json::from_str::<ModelSelection>(r#"{"kind":"inherit"}"#).unwrap(),
        ModelSelection::Inherit {}
    );
    assert_eq!(
        serde_json::from_str::<ToolSelection>(r#"{"kind":"inherit"}"#).unwrap(),
        ToolSelection::Inherit {}
    );
}
