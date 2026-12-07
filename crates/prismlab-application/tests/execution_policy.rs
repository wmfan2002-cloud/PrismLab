mod support;

use std::{collections::BTreeMap, sync::atomic::Ordering};

use prismlab_application::*;
use prismlab_domain::{TaskError, TaskId, TaskStatus};
use rusqlite::Connection;
use support::{FileDb, TestPolicy, requirements, submission};

#[derive(Debug, Clone, Default)]
struct ExecutionTestPolicy(TestPolicy);

impl Policy for ExecutionTestPolicy {
    fn authenticate(&self, credential: &str) -> Result<Principal, PolicyDenied> {
        if let Some(run) = credential.strip_prefix("runtime/") {
            return Ok(Principal {
                project: "project".into(),
                subject: "native-runtime".into(),
                role: Role::Runtime {
                    task: "task".into(),
                    run: run.into(),
                    instance: "worker".into(),
                },
            });
        }
        self.0.authenticate(credential)
    }

    fn authorize(
        &self,
        actor: &Principal,
        operation: PolicyOperation<'_>,
    ) -> Result<(), PolicyDenied> {
        self.0.authorize(actor, operation)
    }
}

type App = Application<ExecutionTestPolicy>;

fn task() -> TaskId {
    TaskId::new("task").unwrap()
}

fn app(file: &FileDb) -> App {
    Application::new(file.open(), ExecutionTestPolicy::default())
}

fn command_request(app: &App, id: &str, command: Command) -> CommandRequest {
    CommandRequest {
        id: id.into(),
        task_id: task(),
        expected_version: (!matches!(command, Command::RecordFact(_)))
            .then(|| app.task(&task()).map_or(0, |view| view.version)),
        command,
    }
}

fn execute(app: &mut App, actor: &str, id: &str, command: Command) -> CommandResult {
    let request = command_request(app, id, command);
    app.execute(actor, request).unwrap()
}

fn create(app: &mut App) {
    execute(
        app,
        "user",
        "create",
        Command::Create {
            coordinator: Some("coordinator".into()),
            requirements: requirements("verify the result"),
        },
    );
}

fn definition() -> DispatchRuleDefinition {
    DispatchRuleDefinition {
        name: "Evidence checks".into(),
        primary_instance_id: "worker".into(),
        fallback_instance_ids: vec!["fallback".into()],
        allow_pre_start_fallback: true,
    }
}

fn rule_ref() -> DispatchRuleRef {
    DispatchRuleRef {
        rule_id: "checks".into(),
        version: "1".into(),
    }
}

fn configure(app: &mut App, retries: u32, turns: Option<u32>) -> TaskExecutionPolicyReceipt {
    app.change_dispatch_rule("user", "create-rule", "checks", 0, definition())
        .unwrap();
    let version = app.task(&task()).unwrap().version;
    app.set_task_execution_policy(
        "user",
        "policy",
        &task(),
        version,
        0,
        TaskExecutionPolicyInput {
            tools: None,
            rule_ref: Some(rule_ref()),
            authorized_retry_limit: retries,
            per_run_max_turns: turns,
        },
    )
    .unwrap()
}

fn selection(app: &App) -> DispatchSelection {
    let policy = app.task_execution_policy(&task()).unwrap().policy.unwrap();
    DispatchSelection {
        policy_version: policy.version,
        rule_ref: policy.rule_ref,
        instance: SnapshotInstance {
            reasoning_effort: None,
            service_tier: None,
            fast_mode: None,
            ultracode: None,
            instance_id: "worker".into(),
            version: "7".into(),
            label: "Selected instance".into(),
            runtime: "codex".into(),
        },
        mode: "automatic".into(),
        model: ResolvedModel {
            kind: "explicit".into(),
            id: Some("selected-model".into()),
            source: "instance".into(),
        },
        tools: ResolvedTools {
            requested_resources: vec![],
            frozen_set: None,
            strategy: "native".into(),
            builtin_tools: None,
            external_mcp: "inherited".into(),
            skills: "inherited".into(),
            selection_supported: false,
        },
        per_run_max_turns: policy.per_run_max_turns,
        project_max_turns_at_dispatch: 20,
        native_configuration_source: "native_configuration".into(),
        skipped_candidates: vec![],
    }
}

fn approval(app: &App, retry: Option<(&str, &str)>) -> DispatchApproval {
    DispatchApproval {
        selection: selection(app),
        retry: retry.map(|(after, check)| RetryDispatchCheck {
            after: after.into(),
            reason: "Address the recorded failure".into(),
            side_effect_check_id: check.into(),
        }),
    }
}

fn authorization(app: &App, grant: &str) -> CommandRequest {
    command_request(
        app,
        &format!("{grant}-authorize"),
        Command::Authorize {
            authorization: grant.into(),
            revision: app
                .task(&task())
                .unwrap()
                .task
                .current_revision()
                .number
                .get(),
            instance: "worker".into(),
            target: Target::NewRun,
        },
    )
}

fn grant(app: &mut App, actor: &str, id: &str, retry: Option<(&str, &str)>) -> CommandResult {
    let approved = approval(app, retry);
    let request = authorization(app, id);
    app.execute_governed(actor, request, None, None, approved)
        .unwrap()
}

fn dispatch(
    app: &mut App,
    actor: &str,
    run: &str,
    grant: &str,
    after: Option<&str>,
) -> CommandResult {
    execute(
        app,
        actor,
        &format!("{run}-dispatch"),
        Command::Dispatch {
            run: run.into(),
            authorization: grant.into(),
            retry: after.map(|after| (after.into(), "Address the recorded failure".into())),
        },
    )
}

fn initial(app: &mut App) -> CommandResult {
    grant(app, "coordinator", "grant-1", None);
    dispatch(app, "coordinator", "run-1", "grant-1", None)
}

#[test]
fn pinned_direct_authorization_requires_user_and_matching_frozen_metadata() {
    let file = FileDb::new();
    let mut app = app(&file);
    create(&mut app);
    let reference = ToolResourceRef {
        resource_id: "review".into(),
        version: "1".into(),
        kind: ToolResourceKind::Skill,
    };
    app.set_task_execution_policy(
        "user",
        "pinned-policy",
        &task(),
        1,
        0,
        TaskExecutionPolicyInput {
            tools: Some(ToolSelection::InheritPlusPinned {
                resources: vec![reference.clone()],
            }),
            ..Default::default()
        },
    )
    .unwrap();
    let resource = FrozenToolResource {
        reference,
        name: "Review".into(),
        source: ToolResourceOrigin::PrivateUserLibrary,
        requirements: vec![ResourceRequirement::LoadInstructions],
        data_flow: vec![ResourceDataFlow::PackageTextToNativeAndModel],
    };
    let frozen = FrozenToolSet {
        snapshot_id: "snapshot".into(),
        capture_id: "capture".into(),
        scope: ToolResourceScope {
            project_id: "project".into(),
            conversation_id: "conversation".into(),
        },
        resources: vec![resource.clone()],
    };
    let mut approved = approval(&app, None);
    approved.selection.tools = ResolvedTools {
        strategy: "inherit_plus_pinned".into(),
        builtin_tools: None,
        external_mcp: "inherited_plus_pinned".into(),
        skills: "inherited_plus_pinned".into(),
        selection_supported: true,
        requested_resources: vec![resource],
        frozen_set: Some(frozen),
    };
    let request = authorization(&app, "pinned-grant");
    assert_eq!(
        app.execute_governed("coordinator", request.clone(), None, None, approved.clone()),
        Err(ApplicationError::Forbidden)
    );
    let mut missing = approved.clone();
    missing.selection.tools.frozen_set = None;
    assert_eq!(
        app.execute_governed("user", request.clone(), None, None, missing),
        Err(ApplicationError::ConfigurationConfirmationRequired)
    );
    let mut changed = approved.clone();
    changed
        .selection
        .tools
        .frozen_set
        .as_mut()
        .unwrap()
        .resources[0]
        .reference
        .version = "2".into();
    assert_eq!(
        app.execute_governed("user", request.clone(), None, None, changed),
        Err(ApplicationError::BindingMismatch)
    );
    let mut foreign = approved.clone();
    foreign
        .selection
        .tools
        .frozen_set
        .as_mut()
        .unwrap()
        .scope
        .project_id = "other".into();
    assert_eq!(
        app.execute_governed("user", request.clone(), None, None, foreign),
        Err(ApplicationError::BindingMismatch)
    );
    assert!(app.task(&task()).unwrap().task.authorizations().is_empty());
    app.execute_governed("user", request, None, None, approved.clone())
        .unwrap();
    dispatch(&mut app, "coordinator", "pinned-run", "pinned-grant", None);
    assert_eq!(
        app.run_dispatch_selection(&task(), "pinned-run")
            .unwrap()
            .unwrap()
            .approval,
        approved
    );
}

fn fact(app: &mut App, run: &str, id: &str, kind: FactKind) -> CommandResult {
    let revision = app
        .task(&task())
        .unwrap()
        .task
        .runs()
        .iter()
        .find(|record| record.id.as_str() == run)
        .unwrap()
        .dispatched_revision
        .get();
    let result = execute(
        app,
        &format!("runtime/{run}"),
        id,
        Command::RecordFact(Fact {
            run_id: run.into(),
            revision,
            instance_id: "worker".into(),
            kind,
        }),
    );
    assert_eq!(
        result.fact,
        Some(FactDisposition::Applied),
        "fixture fact {id} must be applied"
    );
    result
}

fn failed(app: &mut App, run: &str) {
    fact(app, run, &format!("{run}-started"), FactKind::Started);
    fact(
        app,
        run,
        &format!("{run}-failed"),
        FactKind::Exited(Exit::Failed),
    );
}

fn check_input(id: &str, run: &str, conclusion: SideEffectConclusion) -> RunSideEffectCheckInput {
    RunSideEffectCheckInput {
        check_id: id.into(),
        run_id: run.into(),
        observed_terminal_state: RunTerminalState::Failed,
        conclusion,
        evidence: vec![
            "Inspected the failed run's files and external effects; no conflicting writer remains"
                .into(),
        ],
    }
}

fn check(app: &mut App, id: &str, run: &str) -> RunSideEffectCheckReceipt {
    app.record_run_side_effect_check(
        "user",
        &format!("{id}-record"),
        &task(),
        app.task(&task()).unwrap().version,
        check_input(id, run, SideEffectConclusion::SafeToRetry),
    )
    .unwrap()
}

#[test]
fn policy_and_rule_validators_reject_invalid_or_duplicate_candidates() {
    assert_eq!(
        TaskExecutionPolicyInput::default().authorized_retry_limit,
        0
    );
    assert_eq!(TaskExecutionPolicyInput::default().validate(), Ok(()));
    let mut invalid = definition();
    invalid.fallback_instance_ids.push("worker".into());
    assert_eq!(invalid.validate(), Err(ApplicationError::InvalidInput));
    invalid = definition();
    invalid.name.clear();
    assert_eq!(invalid.validate(), Err(ApplicationError::InvalidInput));
    assert_eq!(
        DispatchRuleRef {
            rule_id: "rule".into(),
            version: "0".into()
        }
        .validate(),
        Err(ApplicationError::InvalidInput)
    );
    for value in [0, 10001] {
        assert_eq!(
            TaskExecutionPolicyInput {
                tools: None,
                per_run_max_turns: Some(value),
                ..Default::default()
            }
            .validate(),
            Err(ApplicationError::InvalidInput)
        );
    }
    assert_eq!(
        TaskExecutionPolicyInput {
            tools: None,
            authorized_retry_limit: 10001,
            ..Default::default()
        }
        .validate(),
        Err(ApplicationError::InvalidInput)
    );
    let mut input = check_input("check", "run", SideEffectConclusion::NeedsReconciliation);
    input.evidence.clear();
    assert_eq!(input.validate(), Err(ApplicationError::InvalidInput));
    assert!(
        serde_json::from_str::<DispatchCandidateSkip>(
            r#"{"instance_id":"worker","kind":"unknown","reason":"discovery failed"}"#
        )
        .is_err()
    );
}

#[test]
fn rules_are_user_owned_versioned_and_exactly_replayed() {
    let file = FileDb::new();
    let mut app = app(&file);
    let first = app
        .change_dispatch_rule("user", "rule-1", "checks", 0, definition())
        .unwrap();
    let mut revised = definition();
    revised.primary_instance_id = "other".into();
    let second = app
        .change_dispatch_rule("user", "rule-2", "checks", 1, revised.clone())
        .unwrap();
    assert_eq!(second.version, "2");
    assert_eq!(app.dispatch_rules().unwrap(), vec![second]);
    assert_eq!(app.dispatch_rule(&rule_ref()).unwrap(), first);
    assert_eq!(
        app.change_dispatch_rule("user", "rule-1", "checks", 0, definition())
            .unwrap(),
        first
    );
    assert_eq!(
        app.change_dispatch_rule("user", "rule-1", "checks", 0, revised.clone()),
        Err(ApplicationError::IdempotencyConflict)
    );
    assert_eq!(
        app.change_dispatch_rule("user", "stale", "checks", 1, revised.clone()),
        Err(ApplicationError::VersionConflict)
    );
    assert_eq!(
        app.change_dispatch_rule("coordinator", "agent-rule", "checks", 2, revised.clone()),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(
        app.change_dispatch_rule("wrong-project", "wrong-rule", "checks", 2, revised),
        Err(ApplicationError::ProjectMismatch)
    );
    assert_eq!(
        app.dispatch_rule(&DispatchRuleRef {
            rule_id: "checks".into(),
            version: "3".into()
        }),
        Err(ApplicationError::NotFound)
    );
}

#[test]
fn optional_task_policy_uses_task_and_policy_cas_and_only_user_can_raise_limits() {
    let file = FileDb::new();
    let mut app = app(&file);
    create(&mut app);
    assert_eq!(
        app.task_execution_policy(&task()).unwrap(),
        TaskExecutionPolicyView {
            policy: None,
            used_retries: 0,
            remaining_retries: 0
        }
    );
    let version = app.task(&task()).unwrap().version;
    let input = TaskExecutionPolicyInput {
        tools: None,
        authorized_retry_limit: 1,
        ..Default::default()
    };
    assert_eq!(
        app.set_task_execution_policy("coordinator", "bad", &task(), version, 0, input.clone()),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(
        app.set_task_execution_policy("user", "stale-task", &task(), version + 1, 0, input.clone()),
        Err(ApplicationError::VersionConflict)
    );
    assert_eq!(
        app.set_task_execution_policy("user", "stale-policy", &task(), version, 1, input.clone()),
        Err(ApplicationError::VersionConflict)
    );
    let receipt = app
        .set_task_execution_policy("user", "set", &task(), version, 0, input.clone())
        .unwrap();
    assert_eq!(
        app.set_task_execution_policy("user", "set", &task(), version, 0, input)
            .unwrap(),
        receipt
    );
    assert_eq!(receipt.version, version + 1);
    assert_eq!(receipt.policy.version, "1");
    let approved = approval(&app, None);
    let request = authorization(&app, "grant");
    app.execute_governed("user", request, None, None, approved)
        .unwrap();
    let version = app.task(&task()).unwrap().version;
    assert_eq!(
        app.set_task_execution_policy(
            "user",
            "replace-pending",
            &task(),
            version,
            1,
            TaskExecutionPolicyInput::default()
        ),
        Err(ApplicationError::InvalidTransition)
    );
}

#[test]
fn legacy_explicit_dispatch_without_policy_remains_unchanged() {
    let file = FileDb::new();
    let mut app = app(&file);
    create(&mut app);
    let first = authorization(&app, "legacy-1");
    app.execute("coordinator", first).unwrap();
    dispatch(&mut app, "coordinator", "run-1", "legacy-1", None);
    failed(&mut app, "run-1");
    let retry = authorization(&app, "legacy-2");
    app.execute("coordinator", retry).unwrap();
    dispatch(&mut app, "coordinator", "run-2", "legacy-2", Some("run-1"));
    let view = app.task_execution_policy(&task()).unwrap();
    assert_eq!(view.policy, None);
    assert_eq!(view.used_retries, 1);
    assert!(
        app.run_dispatch_selection(&task(), "run-2")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        app.run_customization(&task(), "run-2")
            .unwrap()
            .authorized_turn_limit,
        None
    );
}

#[test]
fn ordinary_task_selection_needs_no_template_and_cannot_bypass_legacy_dispatch_entry() {
    let file = FileDb::new();
    let mut app = app(&file);
    create(&mut app);
    configure(&mut app, 0, Some(2));
    let request = authorization(&app, "grant-1");
    assert_eq!(
        app.execute("user", request.clone()),
        Err(ApplicationError::ExecutionPolicyRequired)
    );
    let approved = approval(&app, None);
    let saved = app
        .execute_governed("user", request.clone(), None, None, approved.clone())
        .unwrap();
    assert_eq!(
        app.execute_governed("user", request.clone(), None, None, approved.clone())
            .unwrap(),
        saved
    );
    let mut changed = approved.clone();
    changed.selection.model.id = Some("another-model".into());
    assert_eq!(
        app.execute_governed("user", request, None, None, changed),
        Err(ApplicationError::IdempotencyConflict)
    );
    dispatch(&mut app, "user", "run-1", "grant-1", None);
    let frozen = app
        .run_dispatch_selection(&task(), "run-1")
        .unwrap()
        .unwrap();
    assert_eq!(frozen.approval, approved);
    assert_eq!(frozen.actor.role, Role::User);
    assert_eq!(
        app.dispatch_selection_grant(&task(), "grant-1").unwrap(),
        Some(frozen)
    );
    assert_eq!(app.task_customization(&task()).unwrap(), None);
    assert_eq!(
        app.run_customization(&task(), "run-1")
            .unwrap()
            .execution_snapshot,
        None
    );
}

#[test]
fn expired_legacy_grant_does_not_permanently_block_policy_opt_in() {
    for run_after_revision in [false, true] {
        let file = FileDb::new();
        let mut app = app(&file);
        create(&mut app);
        let stale = authorization(&app, "legacy-r1");
        app.execute("coordinator", stale).unwrap();
        execute(
            &mut app,
            "user",
            "revision",
            Command::Revise {
                revision: 1,
                requirements: requirements("check the revised result"),
                reason: "new evidence".into(),
            },
        );
        if run_after_revision {
            let current = authorization(&app, "legacy-r2");
            app.execute("coordinator", current).unwrap();
            dispatch(&mut app, "coordinator", "run-r2", "legacy-r2", None);
            failed(&mut app, "run-r2");
        }
        configure(&mut app, 0, Some(3));
        let view = app.task(&task()).unwrap();
        let historical = view
            .task
            .authorizations()
            .iter()
            .find(|grant| grant.id.as_str() == "legacy-r1")
            .unwrap();
        assert!(historical.used_by.is_none());
        assert!(historical.revoked.is_none());
        assert_eq!(historical.revision.get(), 1);
        assert_eq!(
            app.task_execution_policy(&task())
                .unwrap()
                .policy
                .unwrap()
                .rule_ref,
            Some(rule_ref())
        );
    }
}

#[test]
fn task_classification_is_atomic_replayable_and_cannot_grant_retries() {
    let file = FileDb::new();
    let mut app = app(&file);
    app.change_dispatch_rule("user", "rule", "checks", 0, definition())
        .unwrap();
    let request = command_request(
        &app,
        "classified-create",
        Command::Create {
            coordinator: Some("coordinator".into()),
            requirements: requirements("verify classified work"),
        },
    );
    let db = Connection::open(&file.0).unwrap();
    db.execute_batch("CREATE TRIGGER fail_policy BEFORE INSERT ON task_execution_policies BEGIN SELECT RAISE(ABORT,'simulated failure'); END;").unwrap();
    assert_eq!(
        app.create_task_with_dispatch_rule("coordinator", request.clone(), rule_ref()),
        Err(ApplicationError::Storage)
    );
    assert_eq!(app.task(&task()), Err(ApplicationError::NotFound));
    db.execute_batch("DROP TRIGGER fail_policy;").unwrap();
    let receipt = app
        .create_task_with_dispatch_rule("coordinator", request.clone(), rule_ref())
        .unwrap();
    assert_eq!(
        app.create_task_with_dispatch_rule("coordinator", request.clone(), rule_ref())
            .unwrap(),
        receipt
    );
    let policy = app.task_execution_policy(&task()).unwrap().policy.unwrap();
    assert_eq!(policy.authorized_retry_limit, 0);
    assert_eq!(policy.per_run_max_turns, None);
    assert_eq!(policy.rule_ref, Some(rule_ref()));
    assert!(app.task(&task()).unwrap().task.runs().is_empty());
    app.change_dispatch_rule("user", "rule-update", "checks", 1, definition())
        .unwrap();
    assert_eq!(
        app.create_task_with_dispatch_rule(
            "coordinator",
            request,
            DispatchRuleRef {
                rule_id: "checks".into(),
                version: "2".into()
            }
        ),
        Err(ApplicationError::IdempotencyConflict)
    );
}

#[test]
fn fallback_selection_requires_the_exact_ordered_approved_candidate_prefix() {
    let file = FileDb::new();
    let mut app = app(&file);
    create(&mut app);
    configure(&mut app, 0, None);
    let mut approved = approval(&app, None);
    approved.selection.instance.instance_id = "fallback".into();
    let mut request = authorization(&app, "fallback-grant");
    if let Command::Authorize { instance, .. } = &mut request.command {
        *instance = "fallback".into();
    }
    assert_eq!(
        app.execute_governed("coordinator", request.clone(), None, None, approved.clone()),
        Err(ApplicationError::Forbidden)
    );
    approved
        .selection
        .skipped_candidates
        .push(DispatchCandidateSkip {
            instance_id: "worker".into(),
            kind: DispatchCandidateSkipKind::ConfirmedUnavailable,
            reason: "Executable was positively reported absent".into(),
        });
    let mut unknown = approved.clone();
    unknown.selection.instance.instance_id = "not-approved".into();
    let mut unknown_request = request.clone();
    if let Command::Authorize { instance, .. } = &mut unknown_request.command {
        *instance = "not-approved".into();
    }
    assert_eq!(
        app.execute_governed("coordinator", unknown_request, None, None, unknown),
        Err(ApplicationError::Forbidden)
    );
    let mut wrong_order = approved.clone();
    wrong_order.selection.skipped_candidates[0].instance_id = "other".into();
    assert_eq!(
        app.execute_governed("coordinator", request.clone(), None, None, wrong_order),
        Err(ApplicationError::Forbidden)
    );
    app.execute_governed("coordinator", request, None, None, approved.clone())
        .unwrap();
    dispatch(&mut app, "coordinator", "run-1", "fallback-grant", None);
    assert_eq!(
        app.run_dispatch_selection(&task(), "run-1")
            .unwrap()
            .unwrap()
            .approval,
        approved
    );
}

#[test]
fn fine_selection_requires_a_user_authorizer_and_rule_updates_do_not_repick() {
    let file = FileDb::new();
    let mut app = app(&file);
    create(&mut app);
    configure(&mut app, 0, None);
    let mut approved = approval(&app, None);
    approved.selection.mode = "fine".into();
    let request = authorization(&app, "grant-1");
    assert_eq!(
        app.execute_governed("coordinator", request.clone(), None, None, approved.clone()),
        Err(ApplicationError::Forbidden)
    );
    let receipt = app
        .execute_governed("user", request.clone(), None, None, approved.clone())
        .unwrap();
    let mut newer = definition();
    newer.primary_instance_id = "replacement".into();
    app.change_dispatch_rule("user", "rule-change", "checks", 1, newer)
        .unwrap();
    assert_eq!(
        app.execute_governed("user", request, None, None, approved.clone())
            .unwrap(),
        receipt
    );
    dispatch(&mut app, "user", "run-1", "grant-1", None);
    assert_eq!(
        app.run_dispatch_selection(&task(), "run-1")
            .unwrap()
            .unwrap()
            .approval,
        approved
    );
}

#[test]
fn default_zero_blocks_automatic_retries_but_keeps_explicit_user_confirmation() {
    let file = FileDb::new();
    let mut app = app(&file);
    create(&mut app);
    configure(&mut app, 0, None);
    initial(&mut app);
    failed(&mut app, "run-1");
    check(&mut app, "check-1", "run-1");
    let approved = approval(&app, Some(("run-1", "check-1")));
    let request = authorization(&app, "grant-2");
    assert_eq!(
        app.execute_governed("coordinator", request.clone(), None, None, approved.clone()),
        Err(ApplicationError::RetryLimitExhausted)
    );
    assert_eq!(app.task_execution_policy(&task()).unwrap().used_retries, 0);
    app.execute_governed("user", request, None, None, approved)
        .unwrap();
    dispatch(&mut app, "coordinator", "run-2", "grant-2", Some("run-1"));
    let status = app.task_execution_policy(&task()).unwrap();
    assert_eq!((status.used_retries, status.remaining_retries), (1, 0));
    assert_eq!(
        app.run_dispatch_selection(&task(), "run-2")
            .unwrap()
            .unwrap()
            .actor
            .role,
        Role::User
    );
}

#[test]
fn retries_are_counted_only_when_run_selection_and_dispatch_commit_together() {
    let file = FileDb::new();
    let mut app = app(&file);
    create(&mut app);
    configure(&mut app, 1, None);
    initial(&mut app);
    failed(&mut app, "run-1");
    check(&mut app, "check-1", "run-1");
    grant(
        &mut app,
        "coordinator",
        "grant-2",
        Some(("run-1", "check-1")),
    );
    let before = app.task(&task()).unwrap();
    let request = command_request(
        &app,
        "retry-dispatch",
        Command::Dispatch {
            run: "run-2".into(),
            authorization: "grant-2".into(),
            retry: Some(("run-1".into(), "Address the recorded failure".into())),
        },
    );
    let db = Connection::open(&file.0).unwrap();
    db.execute_batch("CREATE TRIGGER fail_selection BEFORE INSERT ON run_dispatch_selections BEGIN SELECT RAISE(ABORT,'simulated storage failure'); END;").unwrap();
    assert_eq!(
        app.execute("coordinator", request.clone()),
        Err(ApplicationError::Storage)
    );
    assert_eq!(app.task(&task()).unwrap(), before);
    assert_eq!(app.task_execution_policy(&task()).unwrap().used_retries, 0);
    assert_eq!(
        app.run_dispatch_selection(&task(), "run-2"),
        Err(ApplicationError::NotFound)
    );
    db.execute_batch("DROP TRIGGER fail_selection;").unwrap();
    let result = app.execute("coordinator", request.clone()).unwrap();
    assert_eq!(app.execute("coordinator", request).unwrap(), result);
    assert_eq!(app.task_execution_policy(&task()).unwrap().used_retries, 1);
    assert_eq!(app.task(&task()).unwrap().task.runs().len(), 2);
    failed(&mut app, "run-2");
    check(&mut app, "check-2", "run-2");
    let request = authorization(&app, "grant-3");
    let approved = approval(&app, Some(("run-2", "check-2")));
    assert_eq!(
        app.execute_governed("coordinator", request, None, None, approved),
        Err(ApplicationError::RetryLimitExhausted)
    );
}

#[test]
fn retry_requires_the_latest_safe_check_matching_the_actual_terminal_run() {
    let file = FileDb::new();
    let mut app = app(&file);
    create(&mut app);
    configure(&mut app, 2, None);
    initial(&mut app);
    let version = app.task(&task()).unwrap().version;
    assert_eq!(
        app.record_run_side_effect_check(
            "user",
            "live-check",
            &task(),
            version,
            check_input("live", "run-1", SideEffectConclusion::SafeToRetry)
        ),
        Err(ApplicationError::SideEffectCheckRequired)
    );
    failed(&mut app, "run-1");
    let version = app.task(&task()).unwrap().version;
    let mut mismatch = check_input("wrong-exit", "run-1", SideEffectConclusion::SafeToRetry);
    mismatch.observed_terminal_state = RunTerminalState::Succeeded;
    assert_eq!(
        app.record_run_side_effect_check("user", "wrong-exit-record", &task(), version, mismatch),
        Err(ApplicationError::BindingMismatch)
    );
    assert_eq!(
        app.record_run_side_effect_check(
            "worker",
            "worker-check",
            &task(),
            version,
            check_input("worker", "run-1", SideEffectConclusion::SafeToRetry)
        ),
        Err(ApplicationError::Forbidden)
    );
    check(&mut app, "safe", "run-1");
    app.record_run_side_effect_check(
        "coordinator",
        "uncertain-record",
        &task(),
        app.task(&task()).unwrap().version,
        check_input(
            "uncertain",
            "run-1",
            SideEffectConclusion::NeedsReconciliation,
        ),
    )
    .unwrap();
    let request = authorization(&app, "grant-2");
    for selected in ["safe", "uncertain", "not-in-this-conversation"] {
        let approved = approval(&app, Some(("run-1", selected)));
        assert_eq!(
            app.execute_governed("coordinator", request.clone(), None, None, approved),
            Err(ApplicationError::SideEffectCheckRequired)
        );
    }
    assert_eq!(
        app.run_side_effect_checks(&task(), "run-1").unwrap().len(),
        2
    );
    check(&mut app, "resolved", "run-1");
    grant(
        &mut app,
        "coordinator",
        "grant-2",
        Some(("run-1", "resolved")),
    );
    let wrong = command_request(
        &app,
        "wrong-retry",
        Command::Dispatch {
            run: "run-2".into(),
            authorization: "grant-2".into(),
            retry: Some(("run-1".into(), "Changed reason after approval".into())),
        },
    );
    assert_eq!(
        app.execute("coordinator", wrong),
        Err(ApplicationError::BindingMismatch)
    );
}

#[test]
fn late_execution_facts_invalidate_the_old_check_without_erasing_its_history() {
    let file = FileDb::new();
    let mut app = app(&file);
    create(&mut app);
    configure(&mut app, 1, None);
    initial(&mut app);
    fact(
        &mut app,
        "run-1",
        "early-exit",
        FactKind::Exited(Exit::Failed),
    );
    check(&mut app, "before-start-evidence", "run-1");
    grant(
        &mut app,
        "coordinator",
        "grant-2",
        Some(("run-1", "before-start-evidence")),
    );
    fact(&mut app, "run-1", "late-start", FactKind::Started);
    let request = command_request(
        &app,
        "retry-after-late-start",
        Command::Dispatch {
            run: "run-2".into(),
            authorization: "grant-2".into(),
            retry: Some(("run-1".into(), "Address the recorded failure".into())),
        },
    );
    assert_eq!(
        app.execute("coordinator", request),
        Err(ApplicationError::SideEffectCheckRequired)
    );
    assert_eq!(app.task_execution_policy(&task()).unwrap().used_retries, 0);
    assert!(
        !app.run_side_effect_checks(&task(), "run-1").unwrap()[0]
            .observed_state
            .started
    );
    let requirements = app.task(&task()).unwrap().task.current_revision().clone();
    app.revoke_governed_authorization(
        "coordinator",
        "withdraw-stale",
        &task(),
        app.task(&task()).unwrap().version,
        "grant-2",
        "Late start evidence requires a fresh check",
    )
    .unwrap();
    check(&mut app, "after-late-start", "run-1");
    grant(
        &mut app,
        "coordinator",
        "replacement",
        Some(("run-1", "after-late-start")),
    );
    dispatch(
        &mut app,
        "coordinator",
        "run-2",
        "replacement",
        Some("run-1"),
    );
    assert_eq!(app.task_execution_policy(&task()).unwrap().used_retries, 1);
    assert_eq!(
        app.task(&task()).unwrap().task.current_revision(),
        &requirements
    );
    assert_eq!(
        app.run_side_effect_checks(&task(), "run-1").unwrap().len(),
        2
    );
}

#[test]
fn explicit_withdrawal_is_cas_checked_idempotent_and_keeps_user_authorization_ownership() {
    let file = FileDb::new();
    let mut app = app(&file);
    create(&mut app);
    configure(&mut app, 0, None);
    grant(&mut app, "user", "grant-1", None);
    let before = app.task(&task()).unwrap();
    assert_eq!(
        app.revoke_governed_authorization(
            "coordinator",
            "withdraw",
            &task(),
            before.version,
            "grant-1",
            "Refresh confirmation"
        ),
        Err(ApplicationError::Forbidden)
    );
    assert_eq!(
        app.revoke_governed_authorization(
            "user",
            "withdraw",
            &task(),
            before.version + 1,
            "grant-1",
            "Refresh confirmation"
        ),
        Err(ApplicationError::VersionConflict)
    );
    let result = app
        .revoke_governed_authorization(
            "user",
            "withdraw",
            &task(),
            before.version,
            "grant-1",
            "Refresh confirmation",
        )
        .unwrap();
    assert!(result.outbox_ids.is_empty());
    assert_eq!(
        app.revoke_governed_authorization(
            "user",
            "withdraw",
            &task(),
            before.version,
            "grant-1",
            "Refresh confirmation"
        )
        .unwrap(),
        result
    );
    assert_eq!(
        app.revoke_governed_authorization(
            "user",
            "withdraw",
            &task(),
            before.version,
            "grant-1",
            "Different reason"
        ),
        Err(ApplicationError::IdempotencyConflict)
    );
    let after = app.task(&task()).unwrap();
    assert_eq!(
        after.task.current_revision(),
        before.task.current_revision()
    );
    assert_eq!(after.task.authorizations().len(), 1);
    assert!(after.task.authorizations()[0].revoked.is_some());
    let version = after.version;
    app.set_task_execution_policy(
        "user",
        "changed-policy",
        &task(),
        version,
        1,
        TaskExecutionPolicyInput {
            tools: None,
            authorized_retry_limit: 1,
            ..Default::default()
        },
    )
    .unwrap();
    grant(&mut app, "user", "replacement", None);
    dispatch(&mut app, "user", "run-1", "replacement", None);
    assert_eq!(
        app.revoke_governed_authorization(
            "user",
            "too-late",
            &task(),
            app.task(&task()).unwrap().version,
            "replacement",
            "Already dispatched"
        ),
        Err(ApplicationError::InvalidTransition)
    );
}

#[test]
fn new_withdrawal_entry_cannot_change_legacy_grants_or_forge_a_command_identity() {
    let file = FileDb::new();
    let mut app = app(&file);
    create(&mut app);
    let request = authorization(&app, "legacy");
    app.execute("user", request).unwrap();
    let before = app.task(&task()).unwrap();
    assert_eq!(
        app.revoke_governed_authorization(
            "user",
            "withdraw",
            &task(),
            before.version,
            "legacy",
            "No opt-in governance"
        ),
        Err(ApplicationError::ExecutionPolicyRequired)
    );
    let request = command_request(
        &app,
        "request-id",
        Command::RevokeAuthorization {
            authorization: "legacy".into(),
            command_id: "different-record-id".into(),
            reason: "mismatch".into(),
        },
    );
    assert_eq!(
        app.execute("user", request),
        Err(ApplicationError::InvalidInput)
    );
    assert_eq!(app.task(&task()).unwrap(), before);
}

#[test]
fn active_native_attempts_and_pending_admissions_block_safe_checks() {
    let file = FileDb::new();
    let mut app = app(&file);
    create(&mut app);
    configure(&mut app, 1, Some(3));
    initial(&mut app);
    app.execute_session(
        "dispatch",
        SessionCommandRequest {
            id: "prepare".into(),
            session_id: "session".into(),
            expected_version: Some(0),
            command: SessionCommand::Prepare(SessionIntent {
                project: "project".into(),
                instance: "worker".into(),
                runtime: "codex".into(),
                runtime_version: "test".into(),
                private_state_dir: file.0.parent().unwrap().join("owned-test-state"),
                creation_attempt: "attempt".into(),
                run_binding: Some(SessionRunBinding {
                    task: "task".into(),
                    run: "run-1".into(),
                    revision: 1,
                }),
            }),
        },
    )
    .unwrap();
    app.execute_session(
        "dispatch",
        SessionCommandRequest {
            id: "begin".into(),
            session_id: "session".into(),
            expected_version: Some(1),
            command: SessionCommand::BeginCreation,
        },
    )
    .unwrap();
    app.admit_pending_run_turn(&task(), "run-1", "pending-input", "conversation-A")
        .unwrap();
    failed(&mut app, "run-1");
    let version = app.task(&task()).unwrap().version;
    let input = check_input("safe", "run-1", SideEffectConclusion::SafeToRetry);
    assert_eq!(
        app.record_run_side_effect_check("user", "safe-record", &task(), version, input.clone()),
        Err(ApplicationError::SideEffectCheckRequired)
    );
    app.execute_session(
        "dispatch",
        SessionCommandRequest {
            id: "close".into(),
            session_id: "session".into(),
            expected_version: None,
            command: SessionCommand::CloseAttempt {
                attempt: "attempt".into(),
                evidence: "Owned process is closed".into(),
            },
        },
    )
    .unwrap();
    assert_eq!(
        app.record_run_side_effect_check("user", "safe-record", &task(), version, input.clone()),
        Err(ApplicationError::SideEffectCheckRequired)
    );
    let pending = app.pending_run_turn_admissions().unwrap().remove(0);
    app.resolve_run_turn_admission(&pending, RunTurnAdmissionResolution::ConversationAbsent)
        .unwrap();
    app.record_run_side_effect_check("user", "safe-record", &task(), version, input)
        .unwrap();
}

#[test]
fn zero_byte_indeterminate_write_requires_explicit_effect_evidence_not_implicit_absence() {
    let file = FileDb::new();
    let mut app = app(&file);
    create(&mut app);
    configure(&mut app, 1, None);
    let message = initial(&mut app).outbox_ids[0];
    let claim = app
        .claim_message("dispatch", message, "write-attempt".into(), 0, 20)
        .unwrap();
    let ticket = app.begin_delivery("dispatch", &claim, 1).unwrap();
    failed(&mut app, "run-1");
    let version = app.task(&task()).unwrap().version;
    let input = check_input("checked", "run-1", SideEffectConclusion::SafeToRetry);
    assert_eq!(
        app.record_run_side_effect_check("user", "check-writing", &task(), version, input.clone()),
        Err(ApplicationError::SideEffectCheckRequired)
    );
    app.finish_write(&ticket, WriteReceipt::Indeterminate { bytes_confirmed: 0 })
        .unwrap();
    let request = authorization(&app, "grant-2");
    let approved = approval(&app, Some(("run-1", "checked")));
    assert_eq!(
        app.execute_governed("coordinator", request, None, None, approved),
        Err(ApplicationError::SideEffectCheckRequired)
    );
    let recorded = app
        .record_run_side_effect_check("user", "check-writing", &task(), version, input)
        .unwrap();
    assert_eq!(
        recorded.check.observed_state.unconfirmed_inputs,
        vec![RunSideEffectInput {
            message_id: message,
            attempt: 1,
            state: "reconcile".into()
        }]
    );
    grant(
        &mut app,
        "coordinator",
        "grant-2",
        Some(("run-1", "checked")),
    );
    dispatch(&mut app, "coordinator", "run-2", "grant-2", Some("run-1"));
    assert_eq!(app.outbox(message).unwrap().state, DeliveryState::Reconcile);
}

#[test]
fn per_run_caps_reuse_turn_admission_and_do_not_copy_extra_budget_to_a_retry() {
    let file = FileDb::new();
    let mut app = app(&file);
    create(&mut app);
    configure(&mut app, 1, Some(1));
    initial(&mut app);
    app.admit_run_turn(&task(), "run-1", "turn-1").unwrap();
    app.admit_run_turn(&task(), "run-1", "turn-1").unwrap();
    assert_eq!(
        app.admit_run_turn(&task(), "run-1", "turn-2"),
        Err(ApplicationError::BudgetExhausted)
    );
    let version = app.task(&task()).unwrap().version;
    app.grant_run_budget(
        "user",
        "extra",
        &task(),
        "run-1",
        version,
        1,
        2,
        "one more input",
    )
    .unwrap();
    app.admit_run_turn(&task(), "run-1", "turn-2").unwrap();
    failed(&mut app, "run-1");
    check(&mut app, "check-1", "run-1");
    grant(
        &mut app,
        "coordinator",
        "grant-2",
        Some(("run-1", "check-1")),
    );
    dispatch(&mut app, "coordinator", "run-2", "grant-2", Some("run-1"));
    let old = app.run_customization(&task(), "run-1").unwrap();
    let new = app.run_customization(&task(), "run-2").unwrap();
    assert_eq!(
        (old.admitted_turns, old.authorized_turn_limit),
        (2, Some(2))
    );
    assert_eq!(
        (new.admitted_turns, new.authorized_turn_limit),
        (0, Some(1))
    );
    assert!(new.budget_grants.is_empty());
    assert_eq!(app.task_execution_policy(&task()).unwrap().used_retries, 1);
}

#[test]
fn policy_and_template_snapshots_agree_and_the_stricter_run_cap_wins() {
    let file = FileDb::new();
    let mut app = app(&file);
    let role = RoleDefinition {
        role_id: "checker".into(),
        label: "Checker".into(),
        instructions: "Inspect evidence".into(),
    };
    let definition = PlanDefinition {
        name: "Editable activities".into(),
        description: "One optional starting activity".into(),
        roles: vec![role.clone()],
        steps: vec![StepDefinition {
            step_id: "check".into(),
            title: "Check".into(),
            role_id: "checker".into(),
            requirements: requirements("check"),
            depends_on: vec![],
            review_policy: ReviewPolicy::CoordinatorOrUser,
            execution: ExecutionIntent {
                model: ModelSelection::Inherit {},
                tools: ToolSelection::Inherit {},
                per_run_max_turns: Some(4),
            },
        }],
    };
    app.change_plan(
        "user",
        "plan-create",
        "plan",
        0,
        PlanCommand::Create {
            template_ref: None,
            definition,
            role_bindings: BTreeMap::from([("checker".into(), "worker".into())]),
        },
    )
    .unwrap();
    app.change_plan(
        "user",
        "materialize",
        "plan",
        1,
        PlanCommand::Materialize {
            coordinator: Some("coordinator".into()),
            tasks: vec![PlanTask {
                step_id: "check".into(),
                task_id: "task".into(),
            }],
        },
    )
    .unwrap();
    configure(&mut app, 0, Some(2));
    let approved = approval(&app, None);
    let s = &approved.selection;
    let mut snapshot = ExecutionSnapshot {
        template_ref: None,
        plan_id: "plan".into(),
        plan_version: "2".into(),
        step_id: "check".into(),
        role,
        instance: s.instance.clone(),
        mode: s.mode.clone(),
        model: s.model.clone(),
        tools: s.tools.clone(),
        per_run_max_turns: Some(4),
        project_max_turns_at_dispatch: s.project_max_turns_at_dispatch,
        dependencies: vec![],
        native_configuration_source: s.native_configuration_source.clone(),
    };
    let request = authorization(&app, "grant-1");
    snapshot.model.id = Some("unexpected-model".into());
    assert_eq!(
        app.execute_governed(
            "user",
            request.clone(),
            Some(snapshot.clone()),
            None,
            approved.clone()
        ),
        Err(ApplicationError::BindingMismatch)
    );
    snapshot.model = approved.selection.model.clone();
    app.execute_governed("user", request, Some(snapshot), None, approved)
        .unwrap();
    dispatch(&mut app, "user", "run-1", "grant-1", None);
    let config = app.run_customization(&task(), "run-1").unwrap();
    assert!(config.execution_snapshot.is_some());
    assert_eq!(config.authorized_turn_limit, Some(2));
}

#[test]
fn revisions_reopens_and_rule_changes_never_reset_retry_history() {
    let file = FileDb::new();
    let mut app = app(&file);
    create(&mut app);
    configure(&mut app, 1, None);
    initial(&mut app);
    failed(&mut app, "run-1");
    check(&mut app, "check-1", "run-1");
    grant(
        &mut app,
        "coordinator",
        "grant-2",
        Some(("run-1", "check-1")),
    );
    dispatch(&mut app, "coordinator", "run-2", "grant-2", Some("run-1"));
    fact(&mut app, "run-2", "run-2-started", FactKind::Started);
    fact(
        &mut app,
        "run-2",
        "adoption",
        FactKind::Adoption {
            authorization: "grant-2".into(),
        },
    );
    fact(
        &mut app,
        "run-2",
        "submission",
        FactKind::Submitted(submission("submitted")),
    );
    execute(
        &mut app,
        "user",
        "accepted",
        Command::Review(Review {
            id: "accepted".into(),
            submission_id: "submitted".into(),
            revision: 1,
            outcome: ReviewResult::Accepted,
            rationale: "Checked the requested artifact".into(),
            assessments: vec![Assessment {
                criterion_index: 0,
                verdict: Verdict::Satisfied,
                evidence: vec![(Source::UserConfirmation, "Inspected artifact".into())],
            }],
        }),
    );
    fact(
        &mut app,
        "run-2",
        "success",
        FactKind::Exited(Exit::Succeeded),
    );
    execute(
        &mut app,
        "user",
        "reopen",
        Command::Reopen {
            destination: ReopenTo::Rework,
            reason: "Additional concern".into(),
        },
    );
    execute(
        &mut app,
        "user",
        "revision",
        Command::Revise {
            revision: 1,
            requirements: requirements("recheck"),
            reason: "New question".into(),
        },
    );
    assert_eq!(
        app.task(&task())
            .unwrap()
            .task
            .current_revision()
            .number
            .get(),
        2
    );
    let mut new_rule = definition();
    new_rule.name = "Extended checks".into();
    app.change_dispatch_rule("user", "rule-v2", "checks", 1, new_rule)
        .unwrap();
    app.set_task_execution_policy(
        "user",
        "policy-v2",
        &task(),
        app.task(&task()).unwrap().version,
        1,
        TaskExecutionPolicyInput {
            tools: None,
            rule_ref: Some(DispatchRuleRef {
                rule_id: "checks".into(),
                version: "2".into(),
            }),
            authorized_retry_limit: 1,
            per_run_max_turns: None,
        },
    )
    .unwrap();
    let status = app.task_execution_policy(&task()).unwrap();
    assert_eq!((status.used_retries, status.remaining_retries), (1, 0));
    assert_eq!(app.task(&task()).unwrap().task.submissions().len(), 1);
    let request = authorization(&app, "grant-3");
    let approved = approval(&app, Some(("run-2", "missing-check")));
    assert_eq!(
        app.execute_governed("coordinator", request, None, None, approved),
        Err(ApplicationError::RetryLimitExhausted)
    );
    drop(app);
    let reopened = self::app(&file);
    assert_eq!(reopened.task_execution_policy(&task()).unwrap(), status);
}

#[test]
fn review_and_pause_do_not_become_an_implicit_retry_or_override_current_policy() {
    let file = FileDb::new();
    let policy = ExecutionTestPolicy::default();
    let mut app = Application::new(file.open(), policy.clone());
    create(&mut app);
    configure(&mut app, 1, None);
    initial(&mut app);
    fact(&mut app, "run-1", "started-for-review", FactKind::Started);
    fact(
        &mut app,
        "run-1",
        "adopted",
        FactKind::Adoption {
            authorization: "grant-1".into(),
        },
    );
    fact(
        &mut app,
        "run-1",
        "submitted",
        FactKind::Submitted(submission("submission")),
    );
    execute(
        &mut app,
        "coordinator",
        "needs-evidence",
        Command::Review(Review {
            id: "needs-evidence".into(),
            submission_id: "submission".into(),
            revision: 1,
            outcome: ReviewResult::NeedsEvidence,
            rationale: "Need the recorded measurement".into(),
            assessments: vec![Assessment {
                criterion_index: 0,
                verdict: Verdict::Uncertain,
                evidence: vec![(Source::ExecutorReport, "Missing measurement".into())],
            }],
        }),
    );
    assert_eq!(
        app.task(&task()).unwrap().task.status(),
        TaskStatus::AwaitingReview
    );
    assert_eq!(app.task(&task()).unwrap().task.runs().len(), 1);
    execute(
        &mut app,
        "coordinator",
        "rework",
        Command::Review(Review {
            id: "rework".into(),
            submission_id: "submission".into(),
            revision: 1,
            outcome: ReviewResult::Rework,
            rationale: "Repair the missing measurement".into(),
            assessments: vec![],
        }),
    );
    let request = authorization(&app, "retry");
    let approved = approval(&app, Some(("run-1", "none")));
    assert_eq!(
        app.execute_governed("coordinator", request, None, None, approved),
        Err(ApplicationError::SideEffectCheckRequired)
    );
    failed(&mut app, "run-1");
    check(&mut app, "check", "run-1");
    grant(&mut app, "coordinator", "grant-2", Some(("run-1", "check")));
    execute(
        &mut app,
        "user",
        "pause",
        Command::Pause {
            reason: "Review scope first".into(),
        },
    );
    let request = command_request(
        &app,
        "paused-dispatch",
        Command::Dispatch {
            run: "run-2".into(),
            authorization: "grant-2".into(),
            retry: Some(("run-1".into(), "Address the recorded failure".into())),
        },
    );
    assert_eq!(
        app.execute("coordinator", request),
        Err(ApplicationError::Domain(TaskError::Paused))
    );
    execute(&mut app, "user", "resume", Command::Resume);
    policy.0.deny.store(true, Ordering::SeqCst);
    let request = command_request(
        &app,
        "denied-dispatch",
        Command::Dispatch {
            run: "run-2".into(),
            authorization: "grant-2".into(),
            retry: Some(("run-1".into(), "Address the recorded failure".into())),
        },
    );
    assert_eq!(
        app.execute("coordinator", request),
        Err(ApplicationError::PolicyDenied)
    );
    assert_eq!(app.task_execution_policy(&task()).unwrap().used_retries, 0);
}

#[test]
fn same_project_private_stores_do_not_share_rules_checks_or_command_receipts() {
    let file_a = FileDb::new();
    let file_b = FileDb::new();
    let mut a = app(&file_a);
    let mut b = app(&file_b);
    create(&mut a);
    create(&mut b);
    configure(&mut a, 2, None);
    assert_eq!(
        b.dispatch_rule(&rule_ref()),
        Err(ApplicationError::NotFound)
    );
    assert_eq!(b.task_execution_policy(&task()).unwrap().policy, None);
    configure(&mut b, 0, Some(2));
    initial(&mut a);
    initial(&mut b);
    failed(&mut a, "run-1");
    failed(&mut b, "run-1");
    check(&mut a, "shared-id", "run-1");
    assert!(
        b.run_side_effect_checks(&task(), "run-1")
            .unwrap()
            .is_empty()
    );
    let request = authorization(&b, "grant-2");
    let approved = approval(&b, Some(("run-1", "shared-id")));
    assert_eq!(
        b.execute_governed("user", request, None, None, approved),
        Err(ApplicationError::SideEffectCheckRequired)
    );
    assert_eq!(
        a.run_dispatch_selection(&task(), "run-1")
            .unwrap()
            .unwrap()
            .approval
            .selection
            .per_run_max_turns,
        None
    );
    assert_eq!(
        b.run_dispatch_selection(&task(), "run-1")
            .unwrap()
            .unwrap()
            .approval
            .selection
            .per_run_max_turns,
        Some(2)
    );
    check(&mut b, "shared-id", "run-1");
    assert_eq!(a.run_side_effect_checks(&task(), "run-1").unwrap().len(), 1);
}
