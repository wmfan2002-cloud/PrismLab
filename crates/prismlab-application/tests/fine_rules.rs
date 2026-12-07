mod support;

use prismlab_application::*;
use rusqlite::Connection;
use support::*;

type App = Application<TestPolicy>;

fn create_scoped(app: &mut App) {
    let mut selected = requirements("goal");
    selected.fine_rules = Some(FineToolRules::task_default());
    execute(
        app,
        "create",
        Command::Create {
            coordinator: Some("coordinator".into()),
            requirements: selected,
        },
    );
}

fn approval(app: &App, authorization: &str, revision: u32) -> FineRuleGrant {
    let rules = app.task_fine_rules(&task_id(), revision).unwrap();
    FineRuleGrant {
        authorization_id: authorization.into(),
        revision,
        instance_id: "worker".into(),
        workspace: std::env::temp_dir(),
        domains: Some(rules.default_domains()),
        rules,
    }
}

fn approve(
    app: &mut App,
    id: &str,
    target: Target,
    grant: FineRuleGrant,
) -> Result<CommandResult, ApplicationError> {
    let version = app.task(&task_id()).unwrap().version;
    let command = Command::Authorize {
        authorization: grant.authorization_id.clone(),
        revision: grant.revision,
        instance: grant.instance_id.clone(),
        target,
    };
    app.execute_approved(
        "user",
        request(id, version, command),
        None,
        None,
        Some(grant),
    )
}

#[test]
fn rules_are_revisioned_and_frozen_without_a_template() {
    let file = FileDb::new();
    let mut app = file.app();
    create_scoped(&mut app);
    let first = approval(&app, "grant-1", 1);
    assert!(app.task_customization(&task_id()).unwrap().is_none());
    approve(&mut app, "allow-r1", Target::NewRun, first.clone()).unwrap();
    assert_eq!(
        app.fine_rule_grant(&task_id(), "grant-1").unwrap(),
        Some(first.clone())
    );
    assert!(app.task(&task_id()).unwrap().task.runs().is_empty());
    execute(
        &mut app,
        "dispatch",
        Command::Dispatch {
            run: "run-1".into(),
            authorization: "grant-1".into(),
            retry: None,
        },
    );
    started(&mut app);
    let mut changed = requirements("new goal");
    changed.fine_rules = Some(FineToolRules::AllAsk {});
    execute(
        &mut app,
        "revise",
        Command::Revise {
            revision: 1,
            requirements: changed,
            reason: "ask each tool".into(),
        },
    );
    let second = approval(&app, "grant-2", 2);
    assert_eq!(second.rules, FineToolRules::AllAsk {});
    approve(
        &mut app,
        "allow-r2",
        Target::ExistingRun("run-1".into()),
        second.clone(),
    )
    .unwrap();
    drop(app);
    let app = file.app();
    assert_eq!(
        app.fine_rule_grant(&task_id(), "grant-1").unwrap(),
        Some(first)
    );
    assert_eq!(
        app.fine_rule_grant(&task_id(), "grant-2").unwrap(),
        Some(second)
    );
    assert_eq!(app.task(&task_id()).unwrap().task.runs().len(), 1);
}

#[test]
fn missing_rules_keep_legacy_all_ask_and_revision_omission_preserves_selection() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    assert_eq!(
        app.task_fine_rules(&task_id(), 1).unwrap(),
        FineToolRules::AllAsk {}
    );
    assert!(
        app.fine_rule_grant(&task_id(), "grant-1")
            .unwrap()
            .is_none()
    );
    let legacy = serde_json::to_value(requirements("goal")).unwrap();
    assert!(legacy.get("fine_rules").is_none());
    let mut changed = requirements("new goal");
    changed.fine_rules = Some(FineToolRules::task_default());
    execute(
        &mut app,
        "r2",
        Command::Revise {
            revision: 1,
            requirements: changed,
            reason: "explicit rules".into(),
        },
    );
    execute(
        &mut app,
        "r3",
        Command::Revise {
            revision: 2,
            requirements: requirements("third goal"),
            reason: "legacy caller edits content only".into(),
        },
    );
    assert_eq!(
        app.task_fine_rules(&task_id(), 3).unwrap(),
        FineToolRules::task_default()
    );
    assert!(
        app.fine_rule_grant(&task_id(), "grant-1")
            .unwrap()
            .is_none()
    );
    assert_eq!(
        app.task_fine_rules(&task_id(), 9),
        Err(ApplicationError::NotFound)
    );
}

#[test]
fn stale_rules_and_cas_never_partially_authorize() {
    let file = FileDb::new();
    let mut app = file.app();
    create_scoped(&mut app);
    let mut grant = approval(&app, "grant-1", 1);
    grant.rules = FineToolRules::AllAsk {};
    assert_eq!(
        approve(&mut app, "mismatch", Target::NewRun, grant),
        Err(ApplicationError::VersionConflict)
    );
    let view = app.task(&task_id()).unwrap();
    assert_eq!(view.version, 1);
    assert!(view.task.authorizations().is_empty());
    assert!(
        app.outbox_page(DeliveryState::Queued, None, 256)
            .unwrap()
            .items
            .is_empty()
    );
    let grant = approval(&app, "grant-1", 1);
    let req = request(
        "stale",
        0,
        Command::Authorize {
            authorization: "grant-1".into(),
            revision: 1,
            instance: "worker".into(),
            target: Target::NewRun,
        },
    );
    assert_eq!(
        app.execute_approved("user", req, None, None, Some(grant)),
        Err(ApplicationError::VersionConflict)
    );
    assert!(
        app.fine_rule_grant(&task_id(), "grant-1")
            .unwrap()
            .is_none()
    );
}

#[test]
fn exact_retry_keeps_original_rule_grant_and_changed_binding_conflicts() {
    let file = FileDb::new();
    let mut app = file.app();
    create_scoped(&mut app);
    let grant = approval(&app, "grant-1", 1);
    let req = request(
        "allow",
        1,
        Command::Authorize {
            authorization: "grant-1".into(),
            revision: 1,
            instance: "worker".into(),
            target: Target::NewRun,
        },
    );
    let first = app
        .execute_approved("user", req.clone(), None, None, Some(grant.clone()))
        .unwrap();
    assert_eq!(
        app.execute_approved("user", req.clone(), None, None, Some(grant.clone()))
            .unwrap(),
        first
    );
    let mut changed = grant;
    changed.workspace.push("different-workspace");
    assert_eq!(
        app.execute_approved("user", req, None, None, Some(changed)),
        Err(ApplicationError::IdempotencyConflict)
    );
    assert_eq!(app.task(&task_id()).unwrap().version, first.version);
}

#[test]
fn grant_storage_failure_rolls_back_task_authorization_and_journal() {
    let file = FileDb::new();
    let mut app = file.app();
    create_scoped(&mut app);
    let db = Connection::open(&file.0).unwrap();
    db.execute_batch("CREATE TRIGGER fail_fine BEFORE INSERT ON fine_rule_grants BEGIN SELECT RAISE(ABORT,'synthetic'); END;").unwrap();
    let grant = approval(&app, "grant-1", 1);
    assert_eq!(
        approve(&mut app, "allow", Target::NewRun, grant.clone()),
        Err(ApplicationError::Storage)
    );
    assert_eq!(app.task(&task_id()).unwrap().version, 1);
    assert!(
        app.task(&task_id())
            .unwrap()
            .task
            .authorizations()
            .is_empty()
    );
    assert_eq!(app.audit(&task_id()).unwrap().len(), 1);
    db.execute_batch("DROP TRIGGER fail_fine;").unwrap();
    approve(&mut app, "allow", Target::NewRun, grant).unwrap();
}

#[test]
fn paths_and_tests_are_bounded_structured_values() {
    for path in [
        "..",
        "src/../outside",
        "/absolute",
        "C:/absolute",
        "src\\child",
        "",
        "src//child",
    ] {
        assert_eq!(
            FineToolRules::TaskApproved {
                edit_roots: vec![path.into()],
                test_commands: vec![]
            }
            .validate(),
            Err(ApplicationError::InvalidInput)
        );
    }
    for command in ["", " \t", "first\nsecond"] {
        assert_eq!(
            FineToolRules::TaskApproved {
                edit_roots: vec![],
                test_commands: vec![FineTestCommand {
                    directory: ".".into(),
                    command: command.into()
                }]
            }
            .validate(),
            Err(ApplicationError::InvalidInput)
        );
    }
    assert!(
        FineToolRules::TaskApproved {
            edit_roots: vec!["src".into(), "test suite".into()],
            test_commands: vec![FineTestCommand {
                directory: "tests".into(),
                command: "cargo test --locked --offline".into()
            }]
        }
        .validate()
        .is_ok()
    );
    assert!(
        serde_json::from_value::<FineToolRules>(
            serde_json::json!({"mode":"all_ask","edit_roots":["."]})
        )
        .is_err()
    );
}

#[test]
fn v8_upgrade_preserves_old_tasks_and_does_not_backfill_grants() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    drop(app);
    let db = Connection::open(&file.0).unwrap();
    db.execute_batch(REMOVE_PENDING_RUN_ADMISSIONS).unwrap();
    db.execute_batch("DROP TABLE fine_rule_grants; DROP TABLE task_fine_rules; DELETE FROM schema_migrations WHERE version=9; PRAGMA user_version=8;").unwrap();
    drop(db);
    let database = file.open();
    let backup = database.migration_backup_path().unwrap().to_path_buf();
    let app = Application::new(database, TestPolicy::default());
    assert_eq!(app.task(&task_id()).unwrap().task.runs().len(), 1);
    assert_eq!(
        app.task_fine_rules(&task_id(), 1).unwrap(),
        FineToolRules::AllAsk {}
    );
    assert!(
        app.fine_rule_grant(&task_id(), "grant-1")
            .unwrap()
            .is_none()
    );
    let old = Connection::open(&backup).unwrap();
    assert_eq!(
        old.query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))
            .unwrap(),
        8
    );
    drop(old);
    std::fs::remove_file(backup).unwrap();
}

#[test]
fn store_boundary_validates_and_persists_fine_grant_domains() {
    let file = FileDb::new();
    let mut app = file.app();
    create_scoped(&mut app);

    for invalid in [
        GranularApprovalDomains {
            skill: DomainApprovalPolicy::AllowInScope,
            ..GranularApprovalDomains::task_approved_default()
        },
        GranularApprovalDomains {
            request_permissions: DomainApprovalPolicy::AllowInScope,
            ..GranularApprovalDomains::task_approved_default()
        },
        GranularApprovalDomains {
            mcp_elicitations: DomainApprovalPolicy::AllowInScope,
            ..GranularApprovalDomains::task_approved_default()
        },
    ] {
        let mut grant = approval(&app, "grant-invalid", 1);
        grant.domains = Some(invalid);
        assert_eq!(
            approve(&mut app, "reject-fixed-domain", Target::NewRun, grant),
            Err(ApplicationError::InvalidInput)
        );
    }
    let view = app.task(&task_id()).unwrap();
    assert_eq!(view.version, 1);
    assert!(view.task.authorizations().is_empty());

    let narrowed = GranularApprovalDomains {
        rules: DomainApprovalPolicy::AllowInScope,
        sandbox: DomainApprovalPolicy::Ask,
        ..GranularApprovalDomains::all_ask()
    };
    let mut grant = approval(&app, "grant-1", 1);
    grant.domains = Some(narrowed);
    let req = request(
        "allow-narrowed",
        1,
        Command::Authorize {
            authorization: "grant-1".into(),
            revision: 1,
            instance: "worker".into(),
            target: Target::NewRun,
        },
    );
    let first = app
        .execute_approved("user", req.clone(), None, None, Some(grant.clone()))
        .unwrap();
    // Exact replay succeeds; changing domains on the same command conflicts.
    assert_eq!(
        app.execute_approved("user", req.clone(), None, None, Some(grant.clone()))
            .unwrap(),
        first
    );
    let mut widened = grant.clone();
    widened.domains = Some(GranularApprovalDomains::task_approved_default());
    assert_eq!(
        app.execute_approved("user", req, None, None, Some(widened)),
        Err(ApplicationError::IdempotencyConflict)
    );

    // Persists across database reopen.
    drop(app);
    let mut app = file.app();
    let stored = app.fine_rule_grant(&task_id(), "grant-1").unwrap().unwrap();
    assert_eq!(stored, grant);
    assert_eq!(stored.effective_domains(), narrowed);

    // AllAsk revision rejects any allow_in_scope domain at the store boundary.
    execute(
        &mut app,
        "dispatch-r1",
        Command::Dispatch {
            run: "run-1".into(),
            authorization: "grant-1".into(),
            retry: None,
        },
    );
    started(&mut app);
    let mut all_ask_req = requirements("strict goal");
    all_ask_req.fine_rules = Some(FineToolRules::AllAsk {});
    execute(
        &mut app,
        "revise-all-ask",
        Command::Revise {
            revision: 1,
            requirements: all_ask_req,
            reason: "strict".into(),
        },
    );
    let mut invalid_all_ask = approval(&app, "grant-2", 2);
    invalid_all_ask.domains = Some(GranularApprovalDomains {
        rules: DomainApprovalPolicy::AllowInScope,
        ..GranularApprovalDomains::all_ask()
    });
    assert_eq!(
        approve(
            &mut app,
            "reject-all-ask-widening",
            Target::ExistingRun("run-1".into()),
            invalid_all_ask,
        ),
        Err(ApplicationError::InvalidInput)
    );
    assert!(
        app.fine_rule_grant(&task_id(), "grant-2")
            .unwrap()
            .is_none()
    );

    let valid_all_ask = approval(&app, "grant-2", 2);
    assert_eq!(
        valid_all_ask.domains,
        Some(GranularApprovalDomains::all_ask())
    );
    approve(
        &mut app,
        "allow-all-ask",
        Target::ExistingRun("run-1".into()),
        valid_all_ask.clone(),
    )
    .unwrap();
    assert_eq!(
        app.fine_rule_grant(&task_id(), "grant-2").unwrap(),
        Some(valid_all_ask)
    );
}

#[test]
fn legacy_fine_grant_row_without_domains_decodes_and_derives_defaults() {
    let file = FileDb::new();
    let mut app = file.app();
    create_scoped(&mut app);
    let mut legacy = approval(&app, "grant-legacy", 1);
    legacy.domains = None;
    approve(&mut app, "allow-legacy", Target::NewRun, legacy.clone()).unwrap();
    drop(app);

    let db = Connection::open(&file.0).unwrap();
    let raw: String = db
        .query_row(
            "SELECT record FROM fine_rule_grants WHERE task_id=?1 AND authorization=?2",
            rusqlite::params![task_id().as_str(), "grant-legacy"],
            |row| row.get(0),
        )
        .unwrap();
    let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert!(value.get("domains").is_none());
    drop(db);

    let app = file.app();
    let loaded = app
        .fine_rule_grant(&task_id(), "grant-legacy")
        .unwrap()
        .unwrap();
    assert_eq!(loaded, legacy);
    assert_eq!(loaded.domains, None);
    assert_eq!(
        loaded.effective_domains(),
        GranularApprovalDomains::task_approved_default()
    );
}
