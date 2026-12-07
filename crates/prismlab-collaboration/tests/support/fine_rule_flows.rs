use super::*;
use prismlab_application::{
    Command, DomainApprovalPolicy, FineTestCommand, FineToolRules, GranularApprovalDomains,
};

fn start(rules: FineToolRules) -> (Fixture, Harness, ProjectController, String) {
    let (fixture, harness, mut owner) = running_fine(AgentRuntime::Claude, AgentRuntime::Claude);
    std::fs::create_dir(fixture.root.join("work/src")).unwrap();
    let mut requirements = requirement();
    requirements["fine_rules"] = json!(rules);
    let proposed = tool(
        &mut owner,
        &harness,
        "main",
        20,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirements}),
    );
    let approval =
        owner.state().unwrap().approvals[proposed["approval_id"].as_str().unwrap()].clone();
    let config = owner.approval_configuration(&approval).unwrap();
    assert!(config.execution_preview.is_none());
    assert_eq!(config.requirements.unwrap().fine_rules, Some(rules));
    let task = proposed["task_id"].as_str().unwrap().to_owned();
    assert!(
        owner
            .application
            .task(&TaskId::new(&task).unwrap())
            .unwrap()
            .task
            .runs()
            .is_empty()
    );
    owner.approve("approve-task", &approval.id, true).unwrap();
    tick(&mut owner, 3);
    (fixture, harness, owner, task)
}

fn scoped_rules() -> FineToolRules {
    FineToolRules::TaskApproved {
        edit_roots: vec!["src".into()],
        test_commands: vec![FineTestCommand {
            directory: ".".into(),
            command: "cargo test --offline".into(),
        }],
    }
}

#[test]
fn fine_rule_scope_and_exact_tests_preapprove_only_the_worker_request() {
    let (fixture, harness, mut owner, _) = start(scoped_rules());
    let workspace = fixture.root.join("work");
    let command = prismlab_host::approved_test_command(
        &workspace,
        &FineTestCommand {
            directory: ".".into(),
            command: "cargo test --offline".into(),
        },
    )
    .unwrap();
    for (id, kind, input) in [
        (
            "read",
            "Read",
            json!({"file_path":workspace.join("input.txt")}),
        ),
        (
            "edit",
            "Edit",
            json!({"file_path":workspace.join("src/new.txt"),"old_string":"","new_string":"const authorization = 'fixture-private-edit-content';","replace_all":false}),
        ),
        ("test", "Bash", json!({"command":command})),
    ] {
        let id = request_claude_permission(&mut owner, &harness, "worker", id, kind, input);
        let approval = owner.state().unwrap().approvals[&id].clone();
        assert_eq!(approval.decision, Some(true));
        assert_eq!(approval.payload["fine_auto_approved"], true);
        assert_eq!(approval.payload["automatic"], false);
        assert_eq!(approval.payload["response_delivery"], "queued");
    }
    let peer = harness.peer("worker");
    assert_eq!(peer.lock().unwrap().permissions.len(), 3);
    assert!(
        !serde_json::to_string(&owner.state().unwrap())
            .unwrap()
            .contains("fixture-private-edit-content")
    );
    assert!(peer.lock().unwrap().turns[0].1.contains(&command));
    for (id, kind, input) in [
        (
            "outside",
            "Edit",
            json!({"file_path":fixture.root.join("outside.txt"),"old_string":"","new_string":"no"}),
        ),
        (
            "append",
            "Bash",
            json!({"command":format!("{command} && echo extra")}),
        ),
        (
            "flag",
            "Bash",
            json!({"command":command,"dangerouslyDisableSandbox":true}),
        ),
        (
            "network",
            "WebFetch",
            json!({"url":"https://example.invalid"}),
        ),
        ("install", "Bash", json!({"command":"npm install example"})),
    ] {
        let id = request_claude_permission(&mut owner, &harness, "worker", id, kind, input);
        assert_eq!(owner.state().unwrap().approvals[&id].decision, None);
        if id.ends_with(":flag") {
            assert!(
                owner.state().unwrap().approvals[&id]
                    .summary
                    .contains("禁用沙箱：true")
            );
        }
    }
    let id = request_claude_permission(
        &mut owner,
        &harness,
        "main",
        "coordinator-read",
        "Read",
        json!({"file_path":workspace.join("input.txt")}),
    );
    assert_eq!(owner.state().unwrap().approvals[&id].decision, None);
    assert_eq!(peer.lock().unwrap().permissions.len(), 3);
    owner.shutdown().unwrap();
}

#[test]
fn all_ask_and_old_revision_requests_do_not_acquire_automatic_permission() {
    let (fixture, harness, mut owner, _) = start(FineToolRules::default());
    let id = request_claude_permission(
        &mut owner,
        &harness,
        "worker",
        "read",
        "Read",
        json!({"file_path":fixture.root.join("work/input.txt")}),
    );
    assert_eq!(owner.state().unwrap().approvals[&id].decision, None);
    assert!(
        harness
            .peer("worker")
            .lock()
            .unwrap()
            .permissions
            .is_empty()
    );
    owner.shutdown().unwrap();

    let (fixture, harness, mut owner, task) = start(scoped_rules());
    user_task_command(
        &mut owner,
        "new-requirements",
        &task,
        Command::Revise {
            revision: 1,
            requirements: serde_json::from_value(requirement()).unwrap(),
            reason: "new revision must be authorized first".into(),
        },
    );
    let id = request_claude_permission(
        &mut owner,
        &harness,
        "worker",
        "late-read",
        "Read",
        json!({"file_path":fixture.root.join("work/input.txt")}),
    );
    assert_eq!(owner.state().unwrap().approvals[&id].decision, None);
    assert!(
        harness
            .peer("worker")
            .lock()
            .unwrap()
            .permissions
            .is_empty()
    );
    owner.shutdown().unwrap();
}

#[test]
fn fine_reply_retries_not_queued_once_and_stops_on_uncertain_delivery() {
    let (fixture, harness, mut owner, _) = start(scoped_rules());
    let peer = harness.peer("worker");
    peer.lock().unwrap().permission_failures = 2;
    let id = request_claude_permission(
        &mut owner,
        &harness,
        "worker",
        "read",
        "Read",
        json!({"file_path":fixture.root.join("work/input.txt")}),
    );
    assert_eq!(
        owner.state().unwrap().approvals[&id].payload["response_delivery"],
        "not_queued"
    );
    tick(&mut owner, 2);
    assert_eq!(peer.lock().unwrap().permissions.len(), 1);
    let turn = peer.lock().unwrap().turns.last().unwrap().0.clone();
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
    tick(&mut owner, 3);
    assert_eq!(peer.lock().unwrap().permissions.len(), 1);
    assert_eq!(
        owner.state().unwrap().approvals[&id].payload["response_delivery"],
        "reconcile"
    );
    owner.shutdown().unwrap();
}

#[test]
fn pending_fine_rule_cannot_allow_after_a_scoped_stop() {
    let (fixture, harness, mut owner, task) = start(scoped_rules());
    let peer = harness.peer("worker");
    peer.lock().unwrap().permission_failures = 3;
    let id = request_claude_permission(
        &mut owner,
        &harness,
        "worker",
        "read",
        "Read",
        json!({"file_path":fixture.root.join("work/input.txt")}),
    );
    let run_id = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap()
        .task
        .runs()[0]
        .id
        .as_str()
        .to_owned();
    owner
        .control_scoped(
            "stop-worker",
            owner.state().unwrap().version,
            "stop",
            ControlScope::Run {
                task_id: task,
                run_id,
            },
        )
        .unwrap();
    tick(&mut owner, 4);
    assert!(peer.lock().unwrap().permissions.is_empty());
    assert_ne!(
        owner.state().unwrap().approvals[&id].payload["response_delivery"],
        "queued"
    );
    owner.shutdown().unwrap();
}

#[test]
fn changed_edit_path_loses_preapproval_and_never_becomes_an_incomplete_manual_allow() {
    let (fixture, harness, mut owner, _) = start(scoped_rules());
    let file = fixture.root.join("work/src/file.txt");
    std::fs::write(&file, "before").unwrap();
    let peer = harness.peer("worker");
    peer.lock().unwrap().permission_failures = 2;
    let id = request_claude_permission(
        &mut owner,
        &harness,
        "worker",
        "edit-drift",
        "Edit",
        json!({"file_path":file,"old_string":"before","new_string":"private future content"}),
    );
    assert_eq!(
        owner.state().unwrap().approvals[&id].payload["response_delivery"],
        "not_queued"
    );
    std::fs::write(fixture.root.join("outside-file"), "outside").unwrap();
    std::fs::remove_file(&file).unwrap();
    std::fs::hard_link(fixture.root.join("outside-file"), &file).unwrap();
    tick(&mut owner, 2);
    let approval = owner.state().unwrap().approvals[&id].clone();
    assert_eq!(approval.payload["fine_auto_pending"], false);
    assert_eq!(approval.payload["allow_available"], false);
    assert!(peer.lock().unwrap().permissions.is_empty());
    assert_eq!(
        owner.approve("manual-unsafe", &id, true),
        Err(CollaborationError::Forbidden)
    );
    owner.approve("deny-changed", &id, false).unwrap();
    assert_eq!(
        peer.lock().unwrap().permissions[0].1,
        ChannelPermissionDecision::Deny
    );
    owner.shutdown().unwrap();
}

#[test]
fn ordinary_task_approval_during_pause_is_retryable_without_an_early_grant() {
    let (_fixture, harness, mut owner) = running_fine(AgentRuntime::Claude, AgentRuntime::Claude);
    let proposed = tool(
        &mut owner,
        &harness,
        "main",
        20,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    let id = proposed["approval_id"].as_str().unwrap();
    let displayed = owner
        .approval_configuration(&owner.state().unwrap().approvals[id])
        .unwrap();
    assert_eq!(
        displayed.requirements.unwrap().fine_rules,
        Some(FineToolRules::task_default())
    );
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    assert_eq!(
        owner.approve("allow-paused", id, true),
        Err(CollaborationError::InvalidTransition)
    );
    let task = owner
        .application
        .task(&TaskId::new(proposed["task_id"].as_str().unwrap()).unwrap())
        .unwrap();
    assert!(task.task.authorizations().is_empty());
    assert_eq!(owner.state().unwrap().approvals[id].decision, None);
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    owner.approve("allow-paused", id, true).unwrap();
    assert_eq!(owner.state().unwrap().approvals[id].decision, Some(true));
    owner.shutdown().unwrap();
}

#[test]
fn same_run_revision_switches_to_its_own_frozen_rules_at_the_turn_boundary() {
    let (fixture, harness, mut owner, task) = start(scoped_rules());
    std::fs::create_dir(fixture.root.join("work/reports")).unwrap();
    let id = TaskId::new(&task).unwrap();
    let original = owner.application.task(&id).unwrap().task.runs()[0].clone();
    let mut requirements: prismlab_application::Requirements =
        serde_json::from_value(requirement()).unwrap();
    requirements.fine_rules = Some(FineToolRules::TaskApproved {
        edit_roots: vec!["reports".into()],
        test_commands: vec![],
    });
    user_task_command(
        &mut owner,
        "revise-rules",
        &task,
        Command::Revise {
            revision: 1,
            requirements,
            reason: "new scope".into(),
        },
    );
    let version = owner.application.task(&id).unwrap().version;
    let proposed = tool(
        &mut owner,
        &harness,
        "main",
        30,
        "lab_deliver_revision",
        json!({"task_id":task,"run_id":original.id.as_str(),"revision":2,"expected_version":version.to_string(),"reason":"authorize revised scope"}),
    );
    let approval_id = proposed["approval_id"].as_str().unwrap();
    let config = owner
        .approval_configuration(&owner.state().unwrap().approvals[approval_id])
        .unwrap();
    assert!(
        matches!(config.requirements.unwrap().fine_rules, Some(FineToolRules::TaskApproved { edit_roots, .. }) if edit_roots == ["reports"])
    );
    owner.approve("allow-r2", approval_id, true).unwrap();
    assert_eq!(harness.peer("worker").lock().unwrap().turns.len(), 1);
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 4);
    assert_eq!(harness.peer("worker").lock().unwrap().turns.len(), 2);
    let outside = request_claude_permission(
        &mut owner,
        &harness,
        "worker",
        "old-root",
        "Edit",
        json!({"file_path":fixture.root.join("work/src/new.txt"),"old_string":"","new_string":"r2"}),
    );
    assert_eq!(owner.state().unwrap().approvals[&outside].decision, None);
    let inside = request_claude_permission(
        &mut owner,
        &harness,
        "worker",
        "new-root",
        "Edit",
        json!({"file_path":fixture.root.join("work/reports/new.txt"),"old_string":"","new_string":"r2"}),
    );
    let approval = owner.state().unwrap().approvals[&inside].clone();
    assert_eq!(approval.decision, Some(true));
    assert_eq!(approval.payload["fine_rule"]["revision"], 2);
    let task = owner.application.task(&id).unwrap().task;
    assert_eq!(task.runs().len(), 1);
    let first = task
        .authorizations()
        .iter()
        .find(|grant| grant.revision.get() == 1)
        .unwrap();
    assert_eq!(
        owner
            .application
            .fine_rule_grant(&id, first.id.as_str())
            .unwrap()
            .unwrap()
            .rules,
        scoped_rules()
    );
    owner.shutdown().unwrap();
}

#[test]
fn native_dispatch_schema_and_permission_preview_include_the_rule_proposal() {
    let (_fixture, harness, mut owner) = running_fine(AgentRuntime::Claude, AgentRuntime::Claude);
    let tools = tool_descriptions(MessageAuthor::Coordinator);
    for name in ["lab_dispatch", "lab_revise_task"] {
        let tool = tools.iter().find(|tool| tool["name"] == name).unwrap();
        assert!(
            tool["inputSchema"]["properties"]["requirements"]["properties"]["fine_rules"]["oneOf"]
                .is_array()
        );
    }
    let mut requirements = requirement();
    requirements["fine_rules"] = json!(scoped_rules());
    let id = request_claude_permission(
        &mut owner,
        &harness,
        "main",
        "propose-rules",
        "mcp__prismlab__lab_dispatch",
        json!({"instance_id":"worker","requirements":requirements}),
    );
    let approval = owner.state().unwrap().approvals[&id].clone();
    assert_eq!(approval.payload["allow_available"], true);
    assert!(
        approval.summary.contains("cargo test --offline")
            && approval.summary.contains("精细工具规则")
    );
    assert_eq!(approval.decision, Some(true));
    assert_eq!(approval.payload["lab_bridge_auto"], true);
    assert_eq!(approval.payload["auto_approved"], true);
    owner.shutdown().unwrap();
}

#[test]
fn automatic_coordinator_rule_changes_require_user_confirmation_and_status_reports_them() {
    let (_fixture, harness, mut owner) = running(AgentRuntime::Claude, AgentRuntime::Claude);
    let created = tool(
        &mut owner,
        &harness,
        "main",
        10,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    let task = created["task_id"].as_str().unwrap();
    let status = tool(
        &mut owner,
        &harness,
        "main",
        11,
        "lab_task_status",
        json!({"task_id":task}),
    );
    assert_eq!(
        status["requirements"]["fine_rules"],
        json!(FineToolRules::task_default())
    );
    let mut requirements = status["requirements"].clone();
    requirements["fine_rules"] = json!(scoped_rules());
    let proposed = tool(
        &mut owner,
        &harness,
        "main",
        12,
        "lab_revise_task",
        json!({"task_id":task,"expected_version":status["version"],"expected_revision":1,"reason":"scope and specified tests","requirements":requirements}),
    );
    assert_eq!(proposed["state"], "awaiting_approval");
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(task).unwrap())
            .unwrap()
            .task
            .current_revision()
            .number
            .get(),
        1
    );
    owner
        .approve(
            "allow-rule-change",
            proposed["approval_id"].as_str().unwrap(),
            true,
        )
        .unwrap();
    assert_eq!(
        owner
            .application
            .task_fine_rules(&TaskId::new(task).unwrap(), 2)
            .unwrap(),
        scoped_rules()
    );
    owner.shutdown().unwrap();
}

fn denial_proposal(kind: &str) -> (Fixture, Harness, ProjectController, String, String) {
    if kind == "configured" {
        let fixture = Fixture::new();
        let harness = Harness::default();
        let mut owner = fixture.owner(harness.clone());
        let (task, approval, _) = super::customization_flows::fine_proposal(&mut owner, &harness);
        return (fixture, harness, owner, task, approval);
    }
    if kind == "revision" {
        let (fixture, harness, mut owner, task) = start(scoped_rules());
        let task_id = TaskId::new(&task).unwrap();
        let run = owner.application.task(&task_id).unwrap().task.runs()[0]
            .id
            .as_str()
            .to_owned();
        user_task_command(
            &mut owner,
            "prepare-revision",
            &task,
            Command::Revise {
                revision: 1,
                requirements: serde_json::from_value(requirement()).unwrap(),
                reason: "revised content needs a new approval".into(),
            },
        );
        let version = owner.application.task(&task_id).unwrap().version;
        let proposal = tool(
            &mut owner,
            &harness,
            "main",
            30,
            "lab_deliver_revision",
            json!({"task_id":task,"run_id":run,"revision":2,"expected_version":version.to_string(),"reason":"deliver revised content"}),
        );
        return (
            fixture,
            harness,
            owner,
            task,
            proposal["approval_id"].as_str().unwrap().into(),
        );
    }
    let (fixture, harness, mut owner) = running_fine(AgentRuntime::Claude, AgentRuntime::Claude);
    let proposal = tool(
        &mut owner,
        &harness,
        "main",
        20,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    (
        fixture,
        harness,
        owner,
        proposal["task_id"].as_str().unwrap().into(),
        proposal["approval_id"].as_str().unwrap().into(),
    )
}

#[test]
fn task_denials_keep_the_original_notification_across_reload_and_receipt_failures() {
    for (kind, fail_receipt) in [
        ("dispatch", false),
        ("revision", false),
        ("configured", false),
        ("configured", true),
    ] {
        let (fixture, _harness, mut owner, task, id) = denial_proposal(kind);
        let task_id = TaskId::new(&task).unwrap();
        let before = owner.application.task(&task_id).unwrap();
        let db =
            rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
        db.execute_batch(if fail_receipt {
            "CREATE TRIGGER fail_denial BEFORE UPDATE ON tool_calls WHEN OLD.id='configured-approval-denial-command' BEGIN SELECT RAISE(ABORT,'receipt failure'); END;"
        } else {
            "CREATE TRIGGER fail_denial BEFORE INSERT ON messages WHEN NEW.id='denial-command-decision' BEGIN SELECT RAISE(ABORT,'notification failure'); END;"
        }).unwrap();
        assert_eq!(
            owner.approve("denial-command", &id, false),
            Err(CollaborationError::Storage),
            "{kind}"
        );
        let denied = owner.state().unwrap().approvals[&id].clone();
        assert_eq!(denied.decision, Some(false));
        assert_eq!(denied.payload["decision_command"], "denial-command");
        assert_eq!(
            denied.payload["decision_message_id"],
            "denial-command-decision"
        );
        assert_eq!(
            denied.payload["response_delivery"],
            if fail_receipt { "queued" } else { "not_queued" }
        );
        assert!(
            owner
                .approval_configuration(&denied)
                .unwrap()
                .deny_available
        );
        assert_eq!(
            owner.approve("cannot-flip-denial", &id, true),
            Err(CollaborationError::InvalidTransition)
        );
        db.execute_batch("DROP TRIGGER fail_denial;").unwrap();
        owner
            .control(
                "pause-after-denial",
                owner.state().unwrap().version,
                "pause",
            )
            .unwrap();
        // A refreshed page sends a new command. All receipts refer to the
        // original notification, including when append succeeded before error.
        owner.approve("reload-denial", &id, false).unwrap();
        owner.approve("reload-denial", &id, false).unwrap();
        owner.approve("denial-command", &id, false).unwrap();
        owner.approve("second-reload", &id, false).unwrap();
        assert_eq!(owner.application.task(&task_id).unwrap(), before);
        let saved = owner.state().unwrap().approvals[&id].clone();
        assert_eq!(saved.decision, Some(false));
        assert_eq!(saved.payload["decision_command"], "denial-command");
        assert_eq!(saved.payload["response_delivery"], "queued");
        assert_eq!(
            owner
                .conversation
                .messages(None, Some(&task), 256)
                .unwrap()
                .items
                .iter()
                .filter(|message| message.id.ends_with("-decision"))
                .map(|message| (&*message.id, message.recipient.as_deref()))
                .collect::<Vec<_>>(),
            [("denial-command-decision", Some("main"))]
        );
        owner.shutdown().unwrap();
    }
}

#[test]
fn partial_dispatch_replays_its_defaults_but_legacy_tasks_and_grants_stay_all_ask() {
    for stage in ["new", "legacy_pending", "legacy_authorized"] {
        let (fixture, harness, mut owner) =
            running_fine(AgentRuntime::Claude, AgentRuntime::Claude);
        let turn = harness.peer("main").lock().unwrap().turns[0].0.clone();
        // tools/call integer ID 20 is encoded as the UTF-8 bytes 32 30.
        let call = format!("call-{turn}-3230");
        let task = TaskId::new(format!("task-{call}")).unwrap();
        let grant = format!("grant-{call}");
        let db = rusqlite::Connection::open(owner.lease.database_path()).unwrap();
        let conversation =
            rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
        let legacy = stage != "new";
        if legacy {
            db.execute_batch("CREATE TRIGGER fail_create BEFORE INSERT ON commands WHEN NEW.id LIKE '%-create' BEGIN SELECT RAISE(ABORT,'old Create fixture'); END;").unwrap();
        } else {
            conversation.execute_batch("CREATE TRIGGER fail_proposal BEFORE INSERT ON lab_commands WHEN NEW.id LIKE '%-approval' BEGIN SELECT RAISE(ABORT,'proposal failure after Create'); END;").unwrap();
        }
        let args = json!({"instance_id":"worker","requirements":requirement()});
        let response = owner.bridge(&harness.token("main"),json!({"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":"lab_dispatch","arguments":args}})).unwrap().unwrap();
        assert_eq!(response["result"]["isError"], true);
        if legacy {
            db.execute_batch("DROP TRIGGER fail_create;").unwrap();
            // Historical dispatches predate the default-selection intent. Seed
            // their Create through the real application command with no rules.
            assert_eq!(
                conversation
                    .execute(
                        "DELETE FROM tool_calls WHERE id=?1",
                        [format!("{call}-dispatch-intent")]
                    )
                    .unwrap(),
                1
            );
            owner
                .application
                .execute(
                    "coordinator-main",
                    prismlab_application::CommandRequest {
                        id: format!("{call}-create"),
                        task_id: task.clone(),
                        expected_version: Some(0),
                        command: Command::Create {
                            coordinator: Some("main".into()),
                            requirements: serde_json::from_value(requirement()).unwrap(),
                        },
                    },
                )
                .unwrap();
        } else {
            conversation
                .execute_batch("DROP TRIGGER fail_proposal;")
                .unwrap();
        }
        let proposed = tool(&mut owner, &harness, "main", 20, "lab_dispatch", args);
        let approval = &owner.state().unwrap().approvals[proposed["approval_id"].as_str().unwrap()];
        let rules = if legacy {
            FineToolRules::default()
        } else {
            FineToolRules::task_default()
        };
        assert_eq!(owner.application.task_fine_rules(&task, 1).unwrap(), rules);
        assert_eq!(
            owner
                .approval_configuration(approval)
                .unwrap()
                .requirements
                .unwrap()
                .fine_rules,
            Some(rules)
        );
        if stage == "legacy_authorized" {
            owner
                .application
                .execute(
                    "coordinator-main",
                    prismlab_application::CommandRequest {
                        id: format!("{call}-authorize"),
                        task_id: task.clone(),
                        expected_version: Some(1),
                        command: Command::Authorize {
                            authorization: grant.clone(),
                            revision: 1,
                            instance: "worker".into(),
                            target: prismlab_application::Target::NewRun,
                        },
                    },
                )
                .unwrap();
        }
        owner.approve("approve-original", &call, true).unwrap();
        tick(&mut owner, 3);
        let saved = owner.application.fine_rule_grant(&task, &grant).unwrap();
        if stage == "legacy_authorized" {
            assert!(saved.is_none());
        } else {
            assert_eq!(
                saved.unwrap().rules,
                if legacy {
                    FineToolRules::default()
                } else {
                    FineToolRules::task_default()
                }
            );
        }
        let read = request_claude_permission(
            &mut owner,
            &harness,
            "worker",
            "local-read",
            "Read",
            json!({"file_path":fixture.root.join("work/input.txt")}),
        );
        assert_eq!(
            owner.state().unwrap().approvals[&read].decision,
            (!legacy).then_some(true)
        );
        assert_eq!(owner.application.task(&task).unwrap().task.runs().len(), 1);
        owner.shutdown().unwrap();
    }
}

fn start_with_domains(
    rules: FineToolRules,
    domains: Option<GranularApprovalDomains>,
) -> (Fixture, Harness, ProjectController, String) {
    let (fixture, harness, mut owner) = running_fine(AgentRuntime::Claude, AgentRuntime::Claude);
    std::fs::create_dir(fixture.root.join("work/src")).unwrap();
    let mut requirements = requirement();
    requirements["fine_rules"] = json!(rules);
    let proposed = tool(
        &mut owner,
        &harness,
        "main",
        20,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirements}),
    );
    let approval_id = proposed["approval_id"].as_str().unwrap().to_owned();
    let approval = owner.state().unwrap().approvals[&approval_id].clone();
    assert_eq!(
        owner.approval_fine_domains(&approval).unwrap(),
        matches!(rules, FineToolRules::TaskApproved { .. })
            .then_some((GranularApprovalDomains::task_approved_default(), true))
    );
    if let Some(chosen) = domains {
        owner
            .choose_fine_domains("approve-task", &approval_id, chosen)
            .unwrap();
        let updated = owner.state().unwrap().approvals[&approval_id].clone();
        assert_eq!(
            owner.approval_fine_domains(&updated).unwrap(),
            Some((chosen, true))
        );
    }
    let task = proposed["task_id"].as_str().unwrap().to_owned();
    owner.approve("approve-task", &approval_id, true).unwrap();
    tick(&mut owner, 3);
    (fixture, harness, owner, task)
}

#[test]
fn granular_domains_enforce_rules_and_sandbox_independently_and_update_worker_context() {
    let rules_only = GranularApprovalDomains {
        rules: DomainApprovalPolicy::AllowInScope,
        sandbox: DomainApprovalPolicy::Ask,
        ..GranularApprovalDomains::all_ask()
    };
    let (fixture, harness, mut owner, _) = start_with_domains(scoped_rules(), Some(rules_only));
    let workspace = fixture.root.join("work");
    let command = prismlab_host::approved_test_command(
        &workspace,
        &FineTestCommand {
            directory: ".".into(),
            command: "cargo test --offline".into(),
        },
    )
    .unwrap();
    let prompt = harness.peer("worker").lock().unwrap().turns[0].1.clone();
    assert!(prompt.contains(&command));
    assert!(prompt.contains("sandbox domain is set to ask"));

    let read = request_claude_permission(
        &mut owner,
        &harness,
        "worker",
        "read",
        "Read",
        json!({"file_path":workspace.join("input.txt")}),
    );
    assert_eq!(owner.state().unwrap().approvals[&read].decision, Some(true));
    let edit = request_claude_permission(
        &mut owner,
        &harness,
        "worker",
        "edit",
        "Edit",
        json!({"file_path":workspace.join("src/a.txt"),"old_string":"","new_string":"ok","replace_all":false}),
    );
    assert_eq!(owner.state().unwrap().approvals[&edit].decision, Some(true));
    let test = request_claude_permission(
        &mut owner,
        &harness,
        "worker",
        "test",
        "Bash",
        json!({"command":command}),
    );
    assert_eq!(owner.state().unwrap().approvals[&test].decision, None);
    assert_eq!(harness.peer("worker").lock().unwrap().permissions.len(), 2);
    owner.shutdown().unwrap();

    // Flip: rules = ask, sandbox = allow_in_scope.
    let sandbox_only = GranularApprovalDomains {
        rules: DomainApprovalPolicy::Ask,
        sandbox: DomainApprovalPolicy::AllowInScope,
        ..GranularApprovalDomains::all_ask()
    };
    let (fixture, harness, mut owner, _) = start_with_domains(scoped_rules(), Some(sandbox_only));
    let workspace = fixture.root.join("work");
    let command = prismlab_host::approved_test_command(
        &workspace,
        &FineTestCommand {
            directory: ".".into(),
            command: "cargo test --offline".into(),
        },
    )
    .unwrap();
    let prompt = harness.peer("worker").lock().unwrap().turns[0].1.clone();
    assert!(prompt.contains("rules domain is set to ask"));
    assert!(prompt.contains(&command));

    let read = request_claude_permission(
        &mut owner,
        &harness,
        "worker",
        "read",
        "Read",
        json!({"file_path":workspace.join("input.txt")}),
    );
    assert_eq!(owner.state().unwrap().approvals[&read].decision, None);
    let edit = request_claude_permission(
        &mut owner,
        &harness,
        "worker",
        "edit",
        "Edit",
        json!({"file_path":workspace.join("src/a.txt"),"old_string":"","new_string":"ok","replace_all":false}),
    );
    assert_eq!(owner.state().unwrap().approvals[&edit].decision, None);
    let test = request_claude_permission(
        &mut owner,
        &harness,
        "worker",
        "test",
        "Bash",
        json!({"command":command}),
    );
    assert_eq!(owner.state().unwrap().approvals[&test].decision, Some(true));
    assert_eq!(harness.peer("worker").lock().unwrap().permissions.len(), 1);
    owner.shutdown().unwrap();

    // Both ask under TaskApproved rules.
    let (fixture, harness, mut owner, _) =
        start_with_domains(scoped_rules(), Some(GranularApprovalDomains::all_ask()));
    let workspace = fixture.root.join("work");
    let command = prismlab_host::approved_test_command(
        &workspace,
        &FineTestCommand {
            directory: ".".into(),
            command: "cargo test --offline".into(),
        },
    )
    .unwrap();
    for (id, kind, input) in [
        (
            "read",
            "Read",
            json!({"file_path":workspace.join("input.txt")}),
        ),
        (
            "edit",
            "Edit",
            json!({"file_path":workspace.join("src/a.txt"),"old_string":"","new_string":"ok","replace_all":false}),
        ),
        ("test", "Bash", json!({"command":command})),
    ] {
        let approval_id =
            request_claude_permission(&mut owner, &harness, "worker", id, kind, input);
        assert_eq!(
            owner.state().unwrap().approvals[&approval_id].decision,
            None
        );
    }
    assert!(
        harness
            .peer("worker")
            .lock()
            .unwrap()
            .permissions
            .is_empty()
    );
    owner.shutdown().unwrap();
}

#[test]
fn d1_default_preserves_narrowing_across_revisions_and_retries_without_rewidening() {
    let rules_only = GranularApprovalDomains {
        rules: DomainApprovalPolicy::AllowInScope,
        sandbox: DomainApprovalPolicy::Ask,
        ..GranularApprovalDomains::all_ask()
    };
    let (fixture, harness, mut owner, task) = start_with_domains(scoped_rules(), Some(rules_only));
    let workspace = fixture.root.join("work");
    let command = prismlab_host::approved_test_command(
        &workspace,
        &FineTestCommand {
            directory: ".".into(),
            command: "cargo test --offline".into(),
        },
    )
    .unwrap();
    let task_id = TaskId::new(&task).unwrap();
    let run_1 = owner.application.task(&task_id).unwrap().task.runs()[0].clone();

    // Revise to r2 (still TaskApproved) and deliver revision WITHOUT calling choose_fine_domains.
    let mut revised_req: prismlab_application::Requirements =
        serde_json::from_value(requirement()).unwrap();
    revised_req.fine_rules = Some(scoped_rules());
    user_task_command(
        &mut owner,
        "revise-r2",
        &task,
        Command::Revise {
            revision: 1,
            requirements: revised_req,
            reason: "r2 keeps scope".into(),
        },
    );
    let version = owner.application.task(&task_id).unwrap().version;
    let proposed = tool(
        &mut owner,
        &harness,
        "main",
        30,
        "lab_deliver_revision",
        json!({"task_id":task,"run_id":run_1.id.as_str(),"revision":2,"expected_version":version.to_string(),"reason":"deliver r2"}),
    );
    let rev_approval_id = proposed["approval_id"].as_str().unwrap().to_owned();
    let rev_approval = owner.state().unwrap().approvals[&rev_approval_id].clone();
    // D1 default: revision approval inherits r1's narrowed domains (never re-widens).
    assert_eq!(
        owner.approval_fine_domains(&rev_approval).unwrap(),
        Some((rules_only, true))
    );
    owner.approve("allow-r2", &rev_approval_id, true).unwrap();
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(&mut owner, 4);

    // On r2's turn, Read auto-approves while Bash test remains ask-first.
    let read_r2 = request_claude_permission(
        &mut owner,
        &harness,
        "worker",
        "read-r2",
        "Read",
        json!({"file_path":workspace.join("input.txt")}),
    );
    assert_eq!(
        owner.state().unwrap().approvals[&read_r2].decision,
        Some(true)
    );
    let test_r2 = request_claude_permission(
        &mut owner,
        &harness,
        "worker",
        "test-r2",
        "Bash",
        json!({"command":command}),
    );
    assert_eq!(owner.state().unwrap().approvals[&test_r2].decision, None);

    // End run_1 with failure, then retry via lab_continue_task.
    harness.finish("worker", ChannelTurnOutcome::Failed);
    tick(&mut owner, 4);
    let version = owner.application.task(&task_id).unwrap().version;
    let retry = tool(
        &mut owner,
        &harness,
        "main",
        31,
        "lab_continue_task",
        json!({"task_id":task,"expected_version":version.to_string(),"revision":2,"instance_id":"worker","reason":"retry after failure"}),
    );
    let retry_approval_id = retry["approval_id"].as_str().unwrap().to_owned();
    let retry_approval = owner.state().unwrap().approvals[&retry_approval_id].clone();
    // D1 default: retry approval also inherits the narrowed choice.
    assert_eq!(
        owner.approval_fine_domains(&retry_approval).unwrap(),
        Some((rules_only, true))
    );

    // Explicitly re-widening on the retry approval succeeds and enforces both domains on run 2.
    let widened = GranularApprovalDomains::task_approved_default();
    owner
        .choose_fine_domains("allow-retry", &retry_approval_id, widened)
        .unwrap();
    owner
        .approve("allow-retry", &retry_approval_id, true)
        .unwrap();
    tick(&mut owner, 3);

    // Cannot alter the committed grant's domains after approval.
    assert_eq!(
        owner.choose_fine_domains("late-change", &retry_approval_id, rules_only),
        Err(CollaborationError::InvalidTransition)
    );
    owner
        .choose_fine_domains("confirm-same", &retry_approval_id, widened)
        .unwrap();

    let test_retry = request_claude_permission(
        &mut owner,
        &harness,
        "worker",
        "test-retry",
        "Bash",
        json!({"command":command}),
    );
    assert_eq!(
        owner.state().unwrap().approvals[&test_retry].decision,
        Some(true)
    );
    owner.shutdown().unwrap();
}
