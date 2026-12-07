use super::*;

fn seed_owned_run(app: &mut Application<SeedPolicy>, id: &str, coordinator: Option<&str>) {
    seed_command(
        app,
        id,
        Command::Create {
            coordinator: coordinator.map(Into::into),
            requirements: Requirements {
                goal: id.into(),
                work_scope: "共享研究目录".into(),
                deliverables: vec!["研究记录".into()],
                acceptance_criteria: vec!["可复核证据".into()],
                fine_rules: None,
            },
        },
    );
    seed_command(
        app,
        id,
        Command::Authorize {
            authorization: format!("grant-{id}"),
            revision: 1,
            instance: "worker".into(),
            target: Target::NewRun,
        },
    );
    seed_command(
        app,
        id,
        Command::Dispatch {
            run: format!("run-{id}"),
            authorization: format!("grant-{id}"),
            retry: None,
        },
    );
}

#[tokio::test]
#[ignore = "writes retained Project-entry browser inputs without native processes or model calls"]
async fn write_entry_handoff_visual_fixture() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target/project-entry-visual-fixture");
    fs::create_dir_all(&parent).unwrap();
    let root = fs::canonicalize(parent)
        .unwrap()
        .join(format!("fixture-{}-{stamp}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for dir in ["workspace", "private", "web"] {
        fs::create_dir(root.join(dir)).unwrap();
    }
    fs::write(
        root.join("web/index.html"),
        "<!doctype html><title>QA fixture seed</title>",
    )
    .unwrap();
    let fixture = Fixture { root: root.clone() };
    let mut seed = Application::new(fixture.database(), SeedPolicy);
    seed_owned_run(&mut seed, "queued-literature", Some("main"));
    seed_owned_run(&mut seed, "history-completed", None);
    for fact in [
        FactKind::Delivery,
        FactKind::Started,
        FactKind::Adoption {
            authorization: "grant-history-completed".into(),
        },
        FactKind::Submitted(prismlab_application::Submission {
            id: "history-submission".into(),
            summary: "已完成的历史材料核验".into(),
            artifacts: vec!["history.md".into()],
            checks: vec!["合成QA证据核对".into()],
            remaining_work: vec![],
            outcome: Default::default(),
        }),
        FactKind::Exited(Exit::Succeeded),
    ] {
        seed_fact(&mut seed, "history-completed", fact);
    }
    seed_command(
        &mut seed,
        "history-completed",
        Command::Review(Review {
            id: "history-review".into(),
            submission_id: "history-submission".into(),
            revision: 1,
            outcome: ReviewResult::Accepted,
            rationale: "历史工作已验收".into(),
            assessments: vec![Assessment {
                criterion_index: 0,
                verdict: Verdict::Satisfied,
                evidence: vec![(Source::UserConfirmation, "可复核记录".into())],
            }],
        }),
    );
    drop(seed);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    change_lab(&server, "fixture-instances", |s| {
        configured_instances(s);
        s.instances.get_mut("main").unwrap().label = "原主控 · 文献整理".into();
        s.instances.get_mut("worker").unwrap().label = "新主控 · 方法验证".into();
    });
    create_task(&server, "ordinary-draft", "核对数据集来源与许可").await;
    let template_tasks = {
        let mut owner = server.state.owned.lock().unwrap();
        let mut template = prismlab_collaboration::builtin_templates().remove(0);
        template.definition.steps.truncate(2);
        let bindings = template
            .definition
            .roles
            .iter()
            .map(|r| (r.role_id.clone(), "worker".into()))
            .collect();
        owner
            .change_plan(
                "fixture-plan",
                "research-plan",
                0,
                prismlab_application::PlanCommand::Create {
                    template_ref: Some(prismlab_application::TemplateRef {
                        template_id: template.template_id,
                        version: template.version,
                    }),
                    definition: template.definition,
                    role_bindings: bindings,
                },
            )
            .unwrap();
        owner
            .materialize_plan("fixture-materialize", "research-plan", 1)
            .unwrap()
            .tasks
    };
    let blocked=request(&server,"POST","/api/v1/projects/create",json!({"command_id":"blocked-create","parent":root,"directory_name":"blocked-workspace","name":"阻断场景 · 待答问题"})).await.1;
    let blocked_id = blocked["project"]["project_id"].as_str().unwrap();
    assert_eq!(
        request(
            &server,
            "POST",
            &format!("/api/v1/projects/{blocked_id}/open"),
            json!({"command_id":"open-blocked"})
        )
        .await
        .0,
        StatusCode::OK
    );
    let blocked_state = server.projects.project(blocked_id).unwrap();
    blocked_state
        .owned
        .lock()
        .unwrap()
        .conversation
        .decide("fixture-blocker", None, &"question", |state| {
            configured_instances(state);
            state
                .questions
                .insert("scope-question".into(), question("scope-question", None));
            Ok(())
        })
        .unwrap();
    let preview = request(
        &server,
        "POST",
        &format!("{PROJECT}/coordinator/preview"),
        json!({"instance_id":"worker","executor_ids":["main"],"mode":"fine"}),
    )
    .await
    .1;
    assert_eq!(preview["blockers"], json!([]), "{preview}");
    assert_eq!(preview["tasks"].as_array().unwrap().len(), 5);
    let manifest = json!({"purpose":"Synthetic Project-entry and coordinator-handoff browser QA","project_id":"test-project","workspace":root.join("workspace"),"private_state":root.join("private"),"new_directory_parent":root,"blocked_project_id":blocked_id,"template_tasks":template_tasks,"preview":preview,"model_calls":0,"external_agent_processes":0,"personal_config_or_credentials_read":false});
    server.projects.shutdown().unwrap();
    drop(blocked_state);
    drop(server);
    let path = root.join("QA-FIXTURE.json");
    fs::write(&path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    println!("Project-entry QA fixture: {}", path.display());
    std::mem::forget(fixture);
}

#[tokio::test]
async fn create_directory_http_preserves_identity_and_reports_actionable_path_errors() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let create = json!({"command_id":"new-directory","parent":fixture.root,"directory_name":"new-work","name":"新Project"});
    let (status, created) =
        request(&server, "POST", "/api/v1/projects/create", create.clone()).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    assert_eq!(created["status"], "registered");
    assert_eq!(created["project"]["open"], false);
    assert!(created["project"].get("private_state").is_none());
    assert_eq!(
        request(&server, "POST", "/api/v1/projects/create", create)
            .await
            .1,
        created
    );
    let path = format!(
        "/api/v1/projects/{}/open",
        created["project"]["project_id"].as_str().unwrap()
    );
    let opened = request(&server, "POST", &path, json!({"command_id":"open-created"})).await;
    assert_eq!(opened.0, StatusCode::OK);
    assert_eq!(opened.1["authorization"]["model_calls"], true);
    for (parent, name, code) in [
        (fixture.root.clone(), "new-work", "workspace_target_exists"),
        (fixture.root.clone(), "CON", "workspace_name_invalid"),
        (
            fixture.root.join("missing"),
            "new",
            "workspace_parent_not_found",
        ),
        (
            fixture.root.join("web/app.js"),
            "new",
            "workspace_parent_not_directory",
        ),
    ] {
        let (_,body)=request(&server,"POST","/api/v1/projects/create",json!({"command_id":format!("bad-{code}"),"parent":parent,"directory_name":name,"name":"New"})).await;
        assert_eq!(body["error"]["code"], code, "{body}");
    }
}

#[tokio::test]
async fn mkdir_unknown_http_requires_separate_confirmation_then_opens_same_project() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let db =
        rusqlite::Connection::open(fixture.root.join("project-registry/projects.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_mkdir_receipt BEFORE UPDATE ON registry_intents WHEN json_extract(NEW.record,'$.phase')='directory_ready' BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    let create = json!({"command_id":"uncertain","parent":fixture.root,"directory_name":"uncertain-work","name":"恢复Project"});
    let failed = request(&server, "POST", "/api/v1/projects/create", create.clone()).await;
    assert_eq!(failed.0, StatusCode::INTERNAL_SERVER_ERROR);
    db.execute_batch("DROP TRIGGER fail_mkdir_receipt").unwrap();
    let pending = request(&server, "POST", "/api/v1/projects/create", create)
        .await
        .1;
    assert_eq!(pending["status"], "needs_confirmation");
    assert!(pending["project"].is_null());
    let confirm = json!({"command_id":"confirm-directory","expected_workspace":pending["workspace"],"confirm_existing":true});
    let (status, registered) = request(
        &server,
        "POST",
        "/api/v1/projects/create/uncertain/reconcile",
        confirm.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{registered}");
    assert_eq!(registered["command_id"], "uncertain");
    assert_eq!(
        request(
            &server,
            "POST",
            "/api/v1/projects/create/uncertain/reconcile",
            confirm
        )
        .await
        .1,
        registered
    );
}

#[tokio::test]
async fn preview_confirmation_and_withdrawn_projection_are_consumable_without_model_calls() {
    let fixture = Fixture::new();
    let mut seed = Application::new(fixture.database(), SeedPolicy);
    seed_run(&mut seed, "queued");
    drop(seed);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    change_lab(&server, "configure", configured_instances);
    let choice = json!({"instance_id":"worker","executor_ids":["main"],"mode":"fine"});
    let (status, preview) = request(
        &server,
        "POST",
        &format!("{PROJECT}/coordinator/preview"),
        choice.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(preview["requires_handoff"], false);
    assert_eq!(preview["blockers"], json!([]));
    assert_eq!(
        preview["tasks"][0]["actions"][0]["kind"],
        "withdraw_dispatch"
    );
    let body = json!({"command_id":"confirmed-handoff","expected_version":preview["version"],"instance_id":"worker","executor_ids":["main"],"mode":"fine","handoff":{"expected_preview":preview,"note":"保留旧运行"}});
    let (status, snapshot) = request(
        &server,
        "POST",
        &format!("{PROJECT}/coordinator"),
        body.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{snapshot}");
    assert_eq!(snapshot["coordinator"]["instance_id"], "worker");
    assert_eq!(snapshot["authorization"]["model_calls"], true);
    assert_eq!(snapshot["handoffs"][0]["status"], "pending");
    assert_eq!(
        request(&server, "POST", &format!("{PROJECT}/coordinator"), body)
            .await
            .0,
        StatusCode::OK
    );
    let detail = request(
        &server,
        "GET",
        &format!("{PROJECT}/task-records/queued"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(detail["coordinator_id"], "worker");
    assert_eq!(detail["runs"][0]["coordinator_id"], "coordinator");
    assert_eq!(
        detail["runs"][0]["withdrawal"]["command_id"],
        "handoff-confirmed-handoff"
    );
    assert!(detail["runs"][0]["exit"].is_null());
    assert_eq!(detail["execution_actions"], json!(["dispatch"]));
    let workers = request(&server, "GET", &format!("{PROJECT}/tasks"), Value::Null)
        .await
        .1;
    assert_eq!(workers["items"][0]["status"], "withdrawn");
    assert!(!workers["items"][0]["withdrawal"].is_null());
}

#[tokio::test]
async fn initial_empty_selection_needs_no_handoff_and_stale_confirmation_does_not_rebind() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    change_lab(&server, "instances-only", |state| {
        configured_instances(state);
        state.coordinator = None;
    });
    let choice = json!({"instance_id":"main","executor_ids":["worker"],"mode":"fine"});
    let preview = request(
        &server,
        "POST",
        &format!("{PROJECT}/coordinator/preview"),
        choice,
    )
    .await
    .1;
    assert_eq!(preview["requires_handoff"], false);
    assert_eq!(request(&server,"POST",&format!("{PROJECT}/coordinator"),json!({"command_id":"first-selection","expected_version":preview["version"],"instance_id":"main","executor_ids":["worker"],"mode":"fine"})).await.0,StatusCode::OK);
    let preview = request(
        &server,
        "POST",
        &format!("{PROJECT}/coordinator/preview"),
        json!({"instance_id":"worker","executor_ids":["main"],"mode":"fine"}),
    )
    .await
    .1;
    create_task(&server, "added", "new task").await;
    let response=request(&server,"POST",&format!("{PROJECT}/coordinator"),json!({"command_id":"stale-handoff","expected_version":preview["version"],"instance_id":"worker","executor_ids":["main"],"mode":"fine","handoff":{"expected_preview":preview,"note":""}})).await;
    assert_eq!(response.0, StatusCode::CONFLICT);
    assert_eq!(response.1["error"]["code"], "version_conflict");
}
