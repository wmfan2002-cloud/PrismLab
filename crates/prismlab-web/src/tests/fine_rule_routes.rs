use super::*;
use prismlab_collaboration::{
    AgentInstance, AgentRuntime, Approval, ControlMode, Coordinator, LabState,
};

const PROJECT: &str = "/api/v1/projects/test-project";

fn fine_rules(mode: &str) -> Value {
    if mode == "all_ask" {
        json!({"mode":"all_ask"})
    } else {
        json!({"mode":"task_approved","edit_roots":["src"],"test_commands":[{"directory":".","command":"cargo test --offline"}]})
    }
}

fn dispatch_approval_for(instance: &str, id: &str, task: &str, rule_set: Value) -> Approval {
    let mut task_requirements = requirements(task);
    task_requirements["fine_rules"] = rule_set;
    Approval {
        id: id.into(),
        task_id: Some(task.into()),
        instance_id: instance.into(),
        kind: "dispatch".into(),
        summary: format!("Approve {task}"),
        payload: json!({"task":task,"run":format!("run-{task}"),"grant":format!("grant-{task}"),"revision":1,"instance":instance,"coordinator":"main","requirements":task_requirements,"call":id}),
        decision: None,
    }
}

fn change_lab(server: &LocalServer, command: &str, change: impl FnOnce(&mut LabState)) {
    server
        .state
        .owned
        .lock()
        .unwrap()
        .conversation
        .decide(command, None, &command, |state| {
            change(state);
            Ok(())
        })
        .unwrap();
}

fn fine_route_instances(state: &mut LabState) {
    for (id, runtime) in [
        ("main", AgentRuntime::Claude),
        ("worker", AgentRuntime::Claude),
        ("codex", AgentRuntime::Codex),
    ] {
        state.instances.insert(
            id.into(),
            AgentInstance {
                instance_id: id.into(),
                version: 1,
                label: id.into(),
                runtime,
                model: None,
                role_description: None,
                reasoning_effort: None,
                service_tier: None,
                fast_mode: None,
                ultracode: None,
                reasoning_native_reset: false,
                profile: None,
            },
        );
    }
    state.coordinator = Some(Coordinator {
        instance_id: "main".into(),
        session_id: None,
    });
    state.executor_ids = vec!["worker".into()];
    state.mode = ControlMode::Fine;
    state.authorization.native_config = true;
    state.authorization.model_calls = true;
    state.authorization.max_turns = 4;
}

fn seeded_fine_task(fixture: &Fixture, task: &str, rules: Value) {
    let mut app = Application::new(fixture.database(), SeedPolicy);
    let mut task_requirements = requirements(task);
    task_requirements["fine_rules"] = rules;
    seed_command(
        &mut app,
        task,
        Command::Create {
            coordinator: Some("main".into()),
            requirements: serde_json::from_value(task_requirements).unwrap(),
        },
    );
}

async fn assert_error(
    server: &LocalServer,
    method: &str,
    path: &str,
    body: Value,
    status: StatusCode,
    code: &str,
) {
    let (actual, response) = request(server, method, path, body).await;
    assert_eq!(actual, status, "{method} {path}: {response}");
    assert_eq!(response["error"]["code"], code, "{response}");
}

#[tokio::test]
async fn task_rule_choices_round_trip_and_are_revisioned_without_execution() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let mut requirements = requirements("scoped work");
    let rules = json!({"mode":"task_approved","edit_roots":["src"],"test_commands":[{"directory":".","command":"cargo test --offline"}]});
    requirements["fine_rules"] = rules.clone();
    let body =
        json!({"command_id":"create-fine","task_id":"fine-task","requirements":requirements});
    let (status, created) = request(&server, "POST", "/api/v1/tasks", body).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(
        created["task"]["current_revision"]["requirements"]["fine_rules"],
        rules
    );
    assert_eq!(created["task"]["runs"], json!([]));
    requirements["fine_rules"] = json!({"mode":"all_ask"});
    let (status, revised) = request(&server, "POST", "/api/v1/tasks/fine-task/commands", json!({"command_id":"revise-fine","expected_version":"1","action":{"type":"revise","expected_revision":1,"reason":"ask each tool","requirements":requirements}})).await;
    assert_eq!(status, StatusCode::OK, "{revised}");
    assert_eq!(
        revised["task"]["current_revision"]["requirements"]["fine_rules"],
        json!({"mode":"all_ask"})
    );
    assert_eq!(
        revised["task"]["revisions"][0]["requirements"]["fine_rules"],
        rules
    );
    assert_eq!(revised["task"]["runs"], json!([]));
}

#[tokio::test]
async fn rule_inputs_reject_ambiguous_fields_and_keep_old_api_usable() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let mut value = requirements("unknown rule fields");
    value["fine_rules"] = json!({"mode":"all_ask","edit_roots":["."]});
    let (status, _) = request(
        &server,
        "POST",
        "/api/v1/tasks",
        json!({"command_id":"bad-fine","task_id":"fine-task","requirements":value}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let created = create_task(&server, "legacy", "old API").await;
    assert_eq!(
        created["task"]["current_revision"]["requirements"]["fine_rules"],
        json!({"mode":"all_ask"})
    );
}

#[tokio::test]
async fn ordinary_run_exposes_its_actual_frozen_rule_authorization() {
    let fixture = Fixture::new();
    let mut app = Application::new(fixture.database(), SeedPolicy);
    let rules = FineToolRules::task_default();
    let mut input: Requirements = serde_json::from_value(requirements("rules")).unwrap();
    input.fine_rules = Some(rules.clone());
    seed_command(
        &mut app,
        "fine-task",
        Command::Create {
            coordinator: None,
            requirements: input,
        },
    );
    let grant = FineRuleGrant {
        authorization_id: "fine-grant".into(),
        revision: 1,
        instance_id: "worker".into(),
        workspace: fixture.root.join("workspace"),
        rules,
        domains: None,
    };
    app.execute_approved(
        "user",
        CommandRequest {
            id: "allow-fine".into(),
            task_id: TaskId::new("fine-task").unwrap(),
            expected_version: Some(1),
            command: Command::Authorize {
                authorization: "fine-grant".into(),
                revision: 1,
                instance: "worker".into(),
                target: Target::NewRun,
            },
        },
        None,
        None,
        Some(grant.clone()),
    )
    .unwrap();
    seed_command(
        &mut app,
        "fine-task",
        Command::Dispatch {
            run: "fine-run".into(),
            authorization: "fine-grant".into(),
            retry: None,
        },
    );
    drop(app);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let (status, detail) = request(&server, "GET", "/api/v1/tasks/fine-task", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{detail}");
    assert!(detail["customization"].is_null());
    assert_eq!(detail["runs"][0]["fine_rule_grants"], json!([grant]));
}

#[tokio::test]
async fn approval_domains_are_optional_validated_and_frozen_into_the_run_grant() {
    let fixture = Fixture::new();
    seeded_fine_task(&fixture, "fine-custom", fine_rules("task_approved"));
    seeded_fine_task(&fixture, "fine-legacy", fine_rules("task_approved"));
    seeded_fine_task(&fixture, "fine-all-ask", fine_rules("all_ask"));
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    change_lab(&server, "fine-approval-routes", |state| {
        fine_route_instances(state);
        for approval in [
            dispatch_approval_for(
                "worker",
                "approve-custom",
                "fine-custom",
                fine_rules("task_approved"),
            ),
            dispatch_approval_for(
                "codex",
                "approve-legacy",
                "fine-legacy",
                fine_rules("task_approved"),
            ),
            dispatch_approval_for(
                "worker",
                "approve-all-ask",
                "fine-all-ask",
                fine_rules("all_ask"),
            ),
        ] {
            state.approvals.insert(approval.id.clone(), approval);
        }
    });

    let snapshot = request(&server, "GET", PROJECT, Value::Null).await.1;
    let approval = |id: &str| {
        snapshot["pending_approvals"]
            .as_array()
            .unwrap()
            .iter()
            .find(|approval| approval["id"] == id)
            .unwrap()
    };
    assert_eq!(approval("approve-custom")["fine_preapproval"], true);
    assert_eq!(
        approval("approve-custom")["fine_domains"],
        json!({"sandbox":"allow_in_scope","rules":"allow_in_scope","skill":"ask","request_permissions":"ask","mcp_elicitations":"ask"})
    );
    assert_eq!(approval("approve-legacy")["fine_preapproval"], false);

    let custom_domains = json!({"rules":"ask","sandbox":"allow_in_scope"});
    let path = format!("{PROJECT}/approvals/approve-custom");
    let body =
        json!({"command_id":"custom-domains","decision":"allow","fine_domains":custom_domains});
    let (status, saved) = request(&server, "POST", &path, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(request(&server, "POST", &path, body).await.1, saved);
    {
        let owner = server.state.owned.lock().unwrap();
        let grant = owner
            .application
            .fine_rule_grant(&TaskId::new("fine-custom").unwrap(), "grant-fine-custom")
            .unwrap()
            .unwrap();
        assert_eq!(
            grant.effective_domains(),
            serde_json::from_value(custom_domains).unwrap()
        );
    }

    let legacy_path = format!("{PROJECT}/approvals/approve-legacy");
    let (status, legacy) = request(
        &server,
        "POST",
        &legacy_path,
        json!({"command_id":"legacy-domains","decision":"allow"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{legacy}");
    {
        let owner = server.state.owned.lock().unwrap();
        let grant = owner
            .application
            .fine_rule_grant(&TaskId::new("fine-legacy").unwrap(), "grant-fine-legacy")
            .unwrap()
            .unwrap();
        assert_eq!(
            grant.effective_domains(),
            GranularApprovalDomains::task_approved_default()
        );
    }

    let all_ask_path = format!("{PROJECT}/approvals/approve-all-ask");
    assert_error(
        &server,
        "POST",
        &all_ask_path,
        json!({"command_id":"all-ask-wide","decision":"allow","fine_domains":{"rules":"allow_in_scope"}}),
        StatusCode::BAD_REQUEST,
        "invalid_request",
    )
    .await;
    for (field, command) in [
        ("skill", "sensitive-skill"),
        ("request_permissions", "sensitive-permissions"),
        ("mcp_elicitations", "sensitive-mcp"),
    ] {
        let mut domains = json!({});
        domains[field] = json!("allow_in_scope");
        assert_error(
            &server,
            "POST",
            &all_ask_path,
            json!({"command_id":command,"decision":"allow","fine_domains":domains}),
            StatusCode::BAD_REQUEST,
            "invalid_request",
        )
        .await;
    }
    assert_error(
        &server,
        "POST",
        &all_ask_path,
        json!({"command_id":"deny-domains","decision":"deny","fine_domains":{}}),
        StatusCode::BAD_REQUEST,
        "invalid_request",
    )
    .await;
    let (status, unknown) = request(
        &server,
        "POST",
        &all_ask_path,
        json!({"command_id":"unknown-domains-field","decision":"allow","unexpected":true}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{unknown}");
}

#[tokio::test]
async fn snapshot_and_side_question_route_publish_the_locked_contract() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let snapshot = request(&server, "GET", PROJECT, Value::Null).await.1;
    assert_eq!(snapshot["coordinator_context"]["compaction"], false);
    assert!(
        snapshot["coordinator_context"]["compaction_reason"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty())
    );
    assert_eq!(snapshot["side_question"]["available"], false);
    assert!(
        snapshot["side_question"]["reason"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty())
    );
    assert_eq!(snapshot["side_questions"], json!([]));

    let (status, refused) = request(
        &server,
        "POST",
        &format!("{PROJECT}/side-questions"),
        json!({"command_id":"side-question-no-coordinator","question":"请解释上一轮的方法"}),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"]["code"], "side_question_unavailable");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("主控")
    );

    let (status, invalid) = request(
        &server,
        "POST",
        &format!("{PROJECT}/side-questions"),
        json!({"command_id":"side-question-invalid","question":"","extra":true}),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
}
