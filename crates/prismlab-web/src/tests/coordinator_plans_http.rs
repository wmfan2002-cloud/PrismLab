use super::*;

fn plan_definition(name: &str) -> Value {
    let steps=["collect","compare"].into_iter().enumerate().map(|(i,id)|json!({"step_id":id,"title":if i==0 {"收集证据"}else{"比较方法"},"role_id":"research",
            "requirements":requirement(id),"depends_on":if i==0{vec![]}else{vec!["collect"]},"review_policy":"coordinator_or_user",
            "execution":{"model":{"kind":"inherit"},"tools":{"kind":"inherit"},"per_run_max_turns":2}})).collect::<Vec<_>>();
    json!({"name":name,"description":"Arrange evidence, then compare it.","roles":[{"role_id":"research","label":"证据研究","instructions":"核对来源。"}],"steps":steps})
}

async fn save(project: &LiveProject, rpc: i64, id: &str, version: &str) -> Value {
    let replies=project.bridge("main",vec![tool(json!(rpc),"lab_save_plan",json!({"plan_id":id,"expected_version":version,"definition":plan_definition("本次研究安排"),"role_bindings":{"research":"worker"}}))]).await;
    result(&replies[0])
}

async fn generate(project: &LiveProject, rpc: i64, id: &str, version: &str) -> Value {
    let replies = project
        .bridge(
            "main",
            vec![tool(
                json!(rpc),
                "lab_create_plan_tasks",
                json!({"plan_id":id,"expected_version":version}),
            )],
        )
        .await;
    result(&replies[0])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coordinator_plans_record_then_fix_stable_tasks_without_dispatch_and_keep_dependencies() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "plan-auto").await;
    super::customization_http::configure_profile(&project, "worker", "plan-worker-profile");
    let saved = save(&project, 10, "research-plan", "0").await;
    assert_eq!(saved["created_by"], "main");
    assert_eq!(saved["state"], "draft");
    assert_eq!(save(&project, 10, "research-plan", "0").await, saved);
    let read = project
        .bridge(
            "main",
            vec![
                tool(json!(11), "lab_plan_status", json!({})),
                tool(
                    json!(12),
                    "lab_plan_status",
                    json!({"plan_id":"research-plan"}),
                ),
            ],
        )
        .await;
    assert_eq!(result(&read[0])["total"], 1);
    assert_eq!(result(&read[1]), saved);
    let generated = generate(&project, 13, "research-plan", "1").await;
    assert_eq!(generated["state"], "materialized");
    assert_eq!(generated["version"], "2");
    assert_eq!(
        generate(&project, 13, "research-plan", "1").await,
        generated
    );
    let first = generated["tasks"][0]["task_id"].as_str().unwrap();
    let second = generated["tasks"][1]["task_id"].as_str().unwrap();
    {
        let owner = project.state.owned.lock().unwrap();
        for id in [first, second] {
            let task = owner.application.task(&TaskId::new(id).unwrap()).unwrap();
            assert!(task.task.runs().is_empty());
            assert_eq!(task.task.coordinator().unwrap().as_str(), "main");
        }
        assert!(
            !owner
                .execution_preview(second, "worker", 1)
                .unwrap()
                .available
        );
    }
    let statuses = project
        .bridge(
            "main",
            vec![tool(json!(14), "lab_task_status", json!({"task_id":first}))],
        )
        .await;
    let status = result(&statuses[0]);
    let dispatch=project.bridge("main",vec![tool(json!(15),"lab_continue_task",json!({"task_id":first,"expected_version":status["version"],"revision":1,"instance_id":"worker","reason":"Execute the first recorded task","expected_configuration":status["execution_preview"]["expected_configuration"]}))]).await;
    assert!(!result(&dispatch[0])["run_id"].is_null());
    let rejected=project.bridge("main",vec![tool(json!(16),"lab_save_plan",json!({"plan_id":"research-plan","expected_version":"2","definition":plan_definition("replacement"),"role_bindings":{"research":"worker"}}))]).await;
    assert_eq!(rejected[0]["result"]["isError"], true);
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coordinator_plans_fine_confirmation_returns_full_definition_and_only_creates_tasks() {
    let fixture = Fixture::new();
    let project = LiveProject::start_fine(&fixture, "plan-fine").await;
    let saved = save(&project, 20, "research-plan", "0").await;
    let proposal = generate(&project, 21, "research-plan", "1").await;
    assert_eq!(proposal["state"], "awaiting_approval");
    let id = proposal["approval_id"].as_str().unwrap();
    project.factory.finish("main");
    project.tick();
    {
        let mut owner = project.state.owned.lock().unwrap();
        let snapshot = crate::projects::snapshot_value(&owner).unwrap();
        let approval = &snapshot["pending_approvals"][0];
        assert_eq!(approval["kind"], "plan");
        assert_eq!(approval["proposed_plan"], saved);
        assert_eq!(approval["allow_available"], true);
        assert!(
            owner
                .application
                .plan("research-plan")
                .unwrap()
                .tasks
                .is_empty()
        );
        owner.approve("human-plan", id, true).unwrap();
        owner.approve("human-plan", id, true).unwrap();
        let plan = owner.application.plan("research-plan").unwrap();
        assert_eq!(plan.tasks.len(), 2);
        for task in &plan.tasks {
            assert!(
                owner
                    .application
                    .task(&TaskId::new(&task.task_id).unwrap())
                    .unwrap()
                    .task
                    .runs()
                    .is_empty()
            );
        }
        assert!(
            crate::projects::snapshot_value(&owner).unwrap()["pending_approvals"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }
    // Fine feedback stays in the existing summary-only flow; confirmation
    // does not authorize an ordinary tool-using coordinator turn.
    assert_eq!(
        project
            .state
            .owned
            .lock()
            .unwrap()
            .application
            .plan("research-plan")
            .unwrap()
            .state,
        prismlab_application::PlanState::Materialized
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coordinator_plans_fine_stale_version_is_refused_and_denial_preserves_draft() {
    let fixture = Fixture::new();
    let project = LiveProject::start_fine(&fixture, "plan-stale").await;
    save(&project, 30, "research-plan", "0").await;
    let proposal = generate(&project, 31, "research-plan", "1").await;
    save(&project, 32, "research-plan", "1").await;
    let id = proposal["approval_id"].as_str().unwrap();
    {
        let mut owner = project.state.owned.lock().unwrap();
        let snapshot = crate::projects::snapshot_value(&owner).unwrap();
        assert_eq!(snapshot["pending_approvals"][0]["allow_available"], false);
        assert!(
            snapshot["pending_approvals"][0]["plan_blocker"]
                .as_str()
                .unwrap()
                .contains("已修改")
        );
        assert_eq!(
            owner.approve("stale-plan", id, true),
            Err(CollaborationError::VersionConflict)
        );
        owner.approve("deny-stale-plan", id, false).unwrap();
        let plan = owner.application.plan("research-plan").unwrap();
        assert_eq!(plan.version, "2");
        assert!(plan.tasks.is_empty());
    }
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coordinator_plans_reject_unapproved_bindings_conflicting_retries_and_worker_writes() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "plan-scope").await;
    let args = json!({"plan_id":"plan","expected_version":"0","definition":plan_definition("plan"),"role_bindings":{"research":"main"}});
    let denied = project
        .bridge("main", vec![tool(json!(40), "lab_save_plan", args)])
        .await;
    assert_eq!(denied[0]["result"]["isError"], true);
    save(&project, 41, "plan", "0").await;
    let response=project.bridge("main",vec![tool(json!(41),"lab_save_plan",json!({"plan_id":"another","expected_version":"0","definition":plan_definition("changed"),"role_bindings":{}})),tool(json!(42),"lab_dispatch",json!({"instance_id":"worker","requirements":requirement("worker task")}))]).await;
    assert_eq!(response[0]["result"]["isError"], true);
    result(&response[1]);
    project.factory.finish("main");
    project.tick();
    let response=project.bridge("worker",vec![tool(json!(50),"lab_save_plan",json!({"plan_id":"forged","expected_version":"0","definition":plan_definition("forged"),"role_bindings":{}})),tool(json!(51),"lab_plan_status",json!({}))]).await;
    assert!(
        response
            .iter()
            .all(|item| item["result"]["isError"] == true)
    );
    assert_eq!(
        project
            .state
            .owned
            .lock()
            .unwrap()
            .application
            .plans()
            .unwrap()
            .len(),
        1
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coordinator_plans_pause_blocks_confirmation_without_creating_tasks() {
    let fixture = Fixture::new();
    let project = LiveProject::start_fine(&fixture, "plan-control").await;
    save(&project, 60, "plan", "0").await;
    let proposed = generate(&project, 61, "plan", "1").await;
    {
        let mut owner = project.state.owned.lock().unwrap();
        let version = owner.state().unwrap().version;
        owner.control("pause-planning", version, "pause").unwrap();
        let id = proposed["approval_id"].as_str().unwrap();
        assert!(!crate::projects::snapshot_value(&owner).unwrap()["pending_approvals"][0]["plan_blocker"].is_null());
        assert!(owner.approve("paused-approval", id, true).is_err());
        assert!(owner.application.plan("plan").unwrap().tasks.is_empty());
        owner.approve("deny-paused-plan", id, false).unwrap();
    }
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coordinator_plans_record_last_authorized_turn_without_spending_another_input() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "plan-last-turn").await;
    let used = {
        let mut owner = project.state.owned.lock().unwrap();
        let state = owner.state().unwrap();
        owner
            .authorize(
                "last-turn-budget",
                state.version,
                true,
                true,
                state.authorization.used_turns,
            )
            .unwrap();
        state.authorization.used_turns
    };
    save(&project, 80, "last-plan", "0").await;
    let generated = generate(&project, 81, "last-plan", "1").await;
    assert_eq!(generated["tasks"].as_array().unwrap().len(), 2);
    assert_eq!(
        project
            .state
            .owned
            .lock()
            .unwrap()
            .state()
            .unwrap()
            .authorization
            .used_turns,
        used
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coordinator_plans_conflicting_human_command_never_creates_tasks() {
    let fixture = Fixture::new();
    let project = LiveProject::start_fine(&fixture, "plan-command-conflict").await;
    save(&project, 100, "plan", "0").await;
    let proposed = generate(&project, 101, "plan", "1").await;
    {
        let mut owner = project.state.owned.lock().unwrap();
        let state = owner.state().unwrap();
        owner
            .authorize(
                "used-command",
                state.version,
                state.authorization.native_config,
                state.authorization.model_calls,
                state.authorization.max_turns,
            )
            .unwrap();
        assert_eq!(
            owner.approve(
                "used-command",
                proposed["approval_id"].as_str().unwrap(),
                true
            ),
            Err(CollaborationError::IdempotencyConflict)
        );
        assert!(owner.application.plan("plan").unwrap().tasks.is_empty());
    }
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn coordinator_plans_committed_tasks_recover_missing_confirmation_even_after_pause() {
    let fixture = Fixture::new();
    let project = LiveProject::start_fine(&fixture, "plan-recovery").await;
    save(&project, 90, "plan", "0").await;
    let proposal = generate(&project, 91, "plan", "1").await;
    let id = proposal["approval_id"].as_str().unwrap();
    {
        let mut owner = project.state.owned.lock().unwrap();
        let approval = owner.state().unwrap().approvals[id].clone();
        owner.approval_configuration(&approval).unwrap();
        let plan: prismlab_application::PlanView =
            serde_json::from_value(approval.payload["intent"]["plan"].clone()).unwrap();
        let tasks: Vec<prismlab_application::PlanTask> =
            serde_json::from_value(approval.payload["intent"]["tasks"].clone()).unwrap();
        let key = format!("plan-tasks-{id}");
        let generated = owner
            .application
            .change_plan(
                "manual-user",
                &key,
                "plan",
                1,
                prismlab_application::PlanCommand::Materialize {
                    coordinator: Some("main".into()),
                    tasks,
                },
            )
            .unwrap();
        let state = owner.state().unwrap();
        owner
            .control("pause-after-plan-commit", state.version, "pause")
            .unwrap();
        let snapshot = crate::projects::snapshot_value(&owner).unwrap();
        let pending = &snapshot["pending_approvals"][0];
        assert_eq!(pending["proposed_plan"], json!(plan));
        assert_eq!(pending["plan_tasks_created"], true);
        assert_eq!(pending["allow_available"], true);
        assert_eq!(pending["deny_available"], false);
        assert!(owner.approve("deny-applied-plan", id, false).is_err());
        owner
            .approve("finish-original-confirmation", id, true)
            .unwrap();
        owner
            .approve("finish-original-confirmation", id, true)
            .unwrap();
        assert_eq!(owner.application.plan("plan").unwrap(), generated);
        let feedback = owner
            .conversation
            .messages(None, None, 256)
            .unwrap()
            .items
            .into_iter()
            .filter(|item| item.id == format!("{id}-plan-decision"))
            .collect::<Vec<_>>();
        assert_eq!(feedback.len(), 1);
        assert_eq!(feedback[0].recipient.as_deref(), Some("main"));
        let payload: Value = serde_json::from_str(&feedback[0].text).unwrap();
        assert_eq!(payload["plan_decision"]["plan_id"], "plan");
        assert_eq!(payload["plan_decision"]["tasks"], json!(generated.tasks));
        let displayed = crate::projects::message_value(feedback[0].clone());
        assert!(
            displayed["display_text"]
                .as_str()
                .unwrap()
                .contains("已生成 2 项任务")
        );
        assert!(
            !displayed["display_text"]
                .as_str()
                .unwrap()
                .contains("lab_task_status")
        );
        assert_eq!(
            feedback[0].delivery,
            prismlab_collaboration::MessageDelivery::Queued
        );
    }
    project.close().await;
}
