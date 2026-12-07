use super::*;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use tower::ServiceExt;

async fn ui(project: &LiveProject, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let address = project
        .endpoint
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap();
    let router =
        crate::projects::routes(project.projects.clone()).layer(middleware::from_fn_with_state(
            Security {
                host: address.into(),
                origin: format!("http://{address}"),
                token: Arc::new(UI_TOKEN.into()),
            },
            crate::security::protect,
        ));
    let response = router
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("host", address)
                .header("authorization", format!("Bearer {UI_TOKEN}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}

async fn ok(project: &LiveProject, method: &str, path: &str, body: Value) -> Value {
    let (status, response) = ui(project, method, path, body).await;
    assert_eq!(status, StatusCode::OK, "{path}: {response}");
    response
}

fn error(response: (StatusCode, Value), status: StatusCode, code: &str) {
    assert_eq!(response.0, status, "{}", response.1);
    assert_eq!(response.1["error"]["code"], code);
    assert!(!response.1["error"]["message"].as_str().unwrap().is_empty());
    assert!(!response.1.to_string().contains(UI_TOKEN));
}

fn definition(name: &str) -> Value {
    json!({
        "name":name,"description":"可调整的合成验证计划",
        "roles":[{"role_id":"researcher","label":"证据核对","instructions":"把依据与结论保存在一起。"}],
        "steps":[{
            "step_id":"source","title":"核对已有证据","role_id":"researcher",
            "requirements":requirement("【合成 QA】核对已有证据"),"depends_on":[],
            "review_policy":"user_required",
            "execution":{"model":{"kind":"explicit","id":"fixture-selected-model"},"tools":{"kind":"inherit"},"per_run_max_turns":1}
        }]
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fine_coordinator_approval_exposes_rules_and_binds_the_human_displayed_preview() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "fine-preview-http").await;
    project.factory.finish("main");
    project.tick();
    {
        let mut owner = project.state.owned.lock().unwrap();
        let version = owner.state().unwrap().version;
        owner
            .configure_without_coordinator(
                "manual-before-fine",
                version,
                vec!["worker".into()],
                ControlMode::Fine,
            )
            .unwrap();
        let mut main = owner.state().unwrap().instances["main"].clone();
        main.runtime = AgentRuntime::Claude;
        owner.put_instance("main-claude", 1, main).unwrap();
        let version = owner.state().unwrap().version;
        owner
            .select_coordinator(
                "fine-main",
                version,
                "main",
                vec!["worker".into()],
                ControlMode::Fine,
            )
            .unwrap();
        let version = owner.state().unwrap().version;
        owner
            .send("fine-main-start", version, "Consider this editable plan")
            .unwrap();
    }
    project.tick();
    configure_profile(&project, "worker", "profile-seen-by-coordinator");
    let prefix = "/api/v1/projects/fine-preview-http";
    let mut def = definition("Fine human confirmation");
    def["steps"][0]["execution"]["tools"] =
        json!({"kind":"selected","builtin_tools":["Read"],"mcp_servers":[],"skills":[]});
    let plan = create_tasks(
        &project,
        prefix,
        "fine-human",
        def,
        json!({"researcher":"worker"}),
    )
    .await;
    let task = task_for(&plan, "source");
    let base = format!("{prefix}/task-records/{task}");
    let original = preview(&project, &base, "worker").await;
    let response=project.bridge("main",vec![tool(json!(71),"lab_continue_task",json!({"task_id":task,"expected_version":"1","revision":1,"instance_id":"worker","reason":"Plan proposal","expected_configuration":original["expected_configuration"]}))]).await;
    let proposed = result(&response[0]);
    let id = proposed["approval_id"].as_str().unwrap();
    let approval_path = format!("{prefix}/approvals/{id}");
    let snapshot = ok(&project, "GET", prefix, Value::Null).await;
    let pending = &snapshot["pending_approvals"][0];
    assert_eq!(
        pending["execution_preview"]["model"]["id"],
        "fixture-selected-model"
    );
    assert_eq!(
        pending["execution_preview"]["tools"]["builtin_tools"],
        json!(["Read"])
    );
    assert_eq!(pending["execution_preview"]["per_run_max_turns"], 1);
    assert_eq!(pending["requirements"]["goal"], "【合成 QA】核对已有证据");
    assert_eq!(
        pending["proposed_configuration"],
        original["expected_configuration"]
    );
    error(
        ui(
            &project,
            "POST",
            &approval_path,
            json!({"command_id":"missing-human-config","decision":"allow"}),
        )
        .await,
        StatusCode::CONFLICT,
        "configuration_confirmation_required",
    );
    configure_profile(&project, "worker", "profile-changed-after-human-display");
    error(ui(&project,"POST",&approval_path,json!({"command_id":"stale-human-config","decision":"allow","expected_configuration":original["expected_configuration"]})).await,StatusCode::CONFLICT,"configuration_changed");
    let snapshot = ok(&project, "GET", prefix, Value::Null).await;
    let pending = &snapshot["pending_approvals"][0];
    assert_eq!(pending["id"], id);
    assert_eq!(pending["deny_available"], true);
    assert_eq!(pending["execution_state"], "awaiting_confirmation");
    assert_eq!(
        pending["execution_preview"]["expected_configuration"]["instance_version"],
        "3"
    );
    assert_eq!(
        pending["proposed_configuration"],
        original["expected_configuration"]
    );
    let confirm = json!({"command_id":"fresh-human-config","decision":"allow","expected_configuration":pending["execution_preview"]["expected_configuration"]});
    let accepted = ok(&project, "POST", &approval_path, confirm.clone()).await;
    assert_eq!(accepted["pending_approvals"], json!([]));
    ok(&project, "POST", &approval_path, confirm).await;
    let detail = ok(&project, "GET", &base, Value::Null).await;
    assert_eq!(detail["runs"].as_array().unwrap().len(), 1);
    assert_eq!(
        detail["runs"][0]["execution_snapshot"]["instance"]["version"],
        "3"
    );
    project.close().await;
}

pub(super) fn configure_profile(project: &LiveProject, id: &str, command: &str) -> u64 {
    let mut owner = project.state.owned.lock().unwrap();
    let mut selected = owner.state().unwrap().instances[id].clone();
    let expected = selected.version;
    // A real selection shape keeps profile inspection usable in the retained
    // fixture. SyntheticFactory does not read native configuration or launch it.
    selected.profile = Some(json!({
        "selection":{"runtime":selected.runtime.as_str(),"source":{"kind":"environment_only"}},
        "consent":{"copy_configuration":false,"copy_file_credentials":false}
    }));
    selected.model = Some("fixture-instance-model".into());
    owner.put_instance(command, expected, selected).unwrap();
    owner.state().unwrap().instances[id].version
}

fn task_for(plan: &Value, step: &str) -> String {
    plan["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["step_id"] == step)
        .unwrap()["task_id"]
        .as_str()
        .unwrap()
        .into()
}

async fn create_tasks(
    project: &LiveProject,
    prefix: &str,
    plan_id: &str,
    definition: Value,
    role_bindings: Value,
) -> Value {
    let plan = ok(project,"POST",&format!("{prefix}/plans"),json!({
        "command_id":format!("create-{plan_id}"),"plan_id":plan_id,"template_ref":null,"definition":definition,"role_bindings":role_bindings,
    })).await;
    ok(
        project,
        "POST",
        &format!("{prefix}/plans/{plan_id}/materialize"),
        json!({
            "command_id":format!("materialize-{plan_id}"),"expected_version":plan["version"],
        }),
    )
    .await
}

async fn preview(project: &LiveProject, base: &str, instance: &str) -> Value {
    ok(
        project,
        "GET",
        &format!("{base}/execution-preview?instance_id={instance}&revision=1"),
        Value::Null,
    )
    .await
}

async fn dispatch(project: &LiveProject, base: &str, instance: &str, command: &str) -> Value {
    let task = ok(project, "GET", base, Value::Null).await;
    let preview = preview(project, base, instance).await;
    ok(project,"POST",&format!("{base}/dispatch"),json!({
        "command_id":command,"expected_version":task["version"],"revision":1,"instance_id":instance,
        "reason":"明确批准此合成验证任务","expected_configuration":preview["expected_configuration"],
    })).await
}

fn submit_worker(project: &LiveProject, instance: &str, id: &str) {
    let context = project.factory.context(instance);
    let response = project.state.owned.lock().unwrap().bridge(&context.bridge_token,tool(json!(id),"lab_submit",json!({
        "adopted_revision":1,"summary":"【合成 QA】已整理证据，等待正式验收。",
        "artifacts":["customization-qa-notes.md"],"checks":["仅合成输入与真实持久化验证"],"remaining_work":[],
    }))).unwrap().unwrap();
    assert_eq!(result(&response)["applied"], true);
    project.factory.finish(instance);
    project.tick();
}

async fn accept(project: &LiveProject, base: &str, command: &str) -> Value {
    let task = ok(project, "GET", base, Value::Null).await;
    ok(project,"POST",&format!("{base}/review"),json!({
        "command_id":command,"expected_version":task["version"],"revision":1,
        "submission_id":task["current_review_candidate_id"],"outcome":"accepted","rationale":"已核对所有验收标准",
        "assessments":[{"criterion_index":0,"verdict":"satisfied","evidence":[{"source":"user_confirmation","detail":"检查合成样例中的证据与结论"}]}],
    })).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn templates_support_copy_create_immutable_history_and_json_errors() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "template-http").await;
    let list = ok(&project, "GET", "/api/v1/templates", Value::Null).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 2);
    assert!(
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["builtin"] == true)
    );
    let builtin = ok(
        &project,
        "GET",
        "/api/v1/templates/builtin-idea-validation?version=1",
        Value::Null,
    )
    .await;
    error(ui(&project,"PUT","/api/v1/templates/builtin-idea-validation",json!({"command_id":"edit-builtin","expected_version":"1","definition":builtin["definition"]})).await,StatusCode::FORBIDDEN,"forbidden");
    let copy_request = json!({"command_id":"copy-template","expected_version":"1","new_template_id":"my-template","name":"我的研究模板"});
    let copied = ok(
        &project,
        "POST",
        "/api/v1/templates/builtin-idea-validation/copy",
        copy_request.clone(),
    )
    .await;
    assert_eq!(copied["version"], "1");
    assert_eq!(copied["builtin"], false);
    assert_eq!(
        copied["copied_from"],
        json!({"template_id":"builtin-idea-validation","version":"1"})
    );
    assert_eq!(
        ok(
            &project,
            "POST",
            "/api/v1/templates/builtin-idea-validation/copy",
            copy_request
        )
        .await,
        copied
    );
    let updated_definition = definition("我的精简模板");
    let update = json!({"command_id":"update-template","expected_version":"1","definition":updated_definition});
    let updated = ok(
        &project,
        "PUT",
        "/api/v1/templates/my-template",
        update.clone(),
    )
    .await;
    assert_eq!(updated["version"], "2");
    assert_eq!(
        ok(&project, "PUT", "/api/v1/templates/my-template", update).await,
        updated
    );
    assert_eq!(
        ok(
            &project,
            "GET",
            "/api/v1/templates/my-template",
            Value::Null
        )
        .await,
        updated
    );
    assert_eq!(
        ok(
            &project,
            "GET",
            "/api/v1/templates/my-template?version=1",
            Value::Null
        )
        .await,
        copied
    );
    error(ui(&project,"PUT","/api/v1/templates/my-template",json!({"command_id":"stale-template","expected_version":"1","definition":updated_definition})).await,StatusCode::CONFLICT,"version_conflict");
    let created = ok(&project,"POST","/api/v1/templates",json!({"command_id":"new-template","template_id":"independent","definition":definition("独立起点"),"copied_from":null})).await;
    assert_eq!(created["version"], "1");
    assert_eq!(created["copied_from"], Value::Null);
    assert_eq!(
        ok(&project, "GET", "/api/v1/templates", Value::Null).await["items"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
    error(
        ui(
            &project,
            "GET",
            "/api/v1/templates/my-template?version=0",
            Value::Null,
        )
        .await,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    );
    error(
        ui(
            &project,
            "GET",
            "/api/v1/templates/my-template?version=999",
            Value::Null,
        )
        .await,
        StatusCode::NOT_FOUND,
        "not_found",
    );
    error(
        ui(
            &project,
            "GET",
            "/api/v1/templates/my-template?unknown=true",
            Value::Null,
        )
        .await,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    );
    error(ui(&project,"POST","/api/v1/templates",json!({"command_id":"extra","template_id":"extra","definition":definition("extra"),"copied_from":null,"credentials":"never accepted"})).await,StatusCode::BAD_REQUEST,"invalid_request");
    let mut invalid = definition("invalid DAG");
    invalid["steps"][0]["depends_on"] = json!(["missing"]);
    error(ui(&project,"POST","/api/v1/templates",json!({"command_id":"invalid","template_id":"invalid","definition":invalid,"copied_from":null})).await,StatusCode::UNPROCESSABLE_ENTITY,"invalid_plan");
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn plans_edit_map_materialize_and_expose_task_configuration_without_starting_runs() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "plan-http").await;
    let prefix = "/api/v1/projects/plan-http";
    let create = json!({"command_id":"create-plan","plan_id":"plan","template_ref":{"template_id":"builtin-idea-validation","version":"1"},"definition":definition("待映射计划"),"role_bindings":{}});
    let draft = ok(&project, "POST", &format!("{prefix}/plans"), create.clone()).await;
    assert_eq!(draft["state"], "draft");
    assert_eq!(
        ok(&project, "POST", &format!("{prefix}/plans"), create).await,
        draft
    );
    error(
        ui(
            &project,
            "POST",
            &format!("{prefix}/plans/plan/materialize"),
            json!({"command_id":"missing-map","expected_version":"1"}),
        )
        .await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "invalid_plan",
    );
    error(ui(&project,"PUT",&format!("{prefix}/plans/plan"),json!({"command_id":"unknown-instance","expected_version":"1","definition":definition("invalid mapping"),"role_bindings":{"researcher":"unregistered"}})).await,StatusCode::UNPROCESSABLE_ENTITY,"invalid_plan");
    let update = json!({"command_id":"map-plan","expected_version":"1","definition":definition("已映射计划"),"role_bindings":{"researcher":"worker"}});
    let mapped = ok(
        &project,
        "PUT",
        &format!("{prefix}/plans/plan"),
        update.clone(),
    )
    .await;
    assert_eq!(mapped["version"], "2");
    assert_eq!(
        ok(&project, "PUT", &format!("{prefix}/plans/plan"), update).await,
        mapped
    );
    assert_eq!(
        ok(
            &project,
            "GET",
            &format!("{prefix}/plans/plan"),
            Value::Null
        )
        .await,
        mapped
    );
    assert_eq!(
        ok(&project, "GET", &format!("{prefix}/plans"), Value::Null).await["items"],
        json!([mapped])
    );
    let materialize = json!({"command_id":"materialize","expected_version":"2"});
    let plan = ok(
        &project,
        "POST",
        &format!("{prefix}/plans/plan/materialize"),
        materialize.clone(),
    )
    .await;
    assert_eq!(plan["state"], "materialized");
    assert_eq!(plan["version"], "3");
    assert_eq!(
        ok(
            &project,
            "POST",
            &format!("{prefix}/plans/plan/materialize"),
            materialize
        )
        .await,
        plan
    );
    assert_eq!(
        ok(
            &project,
            "POST",
            &format!("{prefix}/plans/plan/materialize"),
            json!({"command_id":"materialize-again","expected_version":"2"})
        )
        .await,
        plan
    );
    let task = task_for(&plan, "source");
    let detail = ok(
        &project,
        "GET",
        &format!("{prefix}/task-records/{task}"),
        Value::Null,
    )
    .await;
    assert_eq!(detail["customization"]["plan_version"], "3");
    assert_eq!(
        detail["customization"]["template_ref"],
        plan["template_ref"]
    );
    assert_eq!(detail["customization"]["default_instance_id"], "worker");
    assert_eq!(detail["customization"]["review_policy"], "user_required");
    assert_eq!(detail["status"], "awaiting_authorization");
    assert_eq!(detail["runs"], json!([]));
    error(ui(&project,"PUT",&format!("{prefix}/plans/plan"),json!({"command_id":"edit-materialized","expected_version":"3","definition":definition("not a live rewrite"),"role_bindings":{"researcher":"worker"}})).await,StatusCode::CONFLICT,"invalid_transition");
    error(ui(&project,"POST",&format!("{prefix}/plans"),json!({"command_id":"bad-ref","plan_id":"bad-ref","template_ref":{"template_id":"missing","version":"1"},"definition":definition("bad-ref"),"role_bindings":{}})).await,StatusCode::NOT_FOUND,"not_found");
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn execution_confirmation_freezes_configuration_and_budget_grants_restore_one_run() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "execution-http").await;
    let prefix = "/api/v1/projects/execution-http";
    let plan = create_tasks(
        &project,
        prefix,
        "plan",
        definition("执行配置"),
        json!({"researcher":"worker"}),
    )
    .await;
    let task = task_for(&plan, "source");
    let base = format!("{prefix}/task-records/{task}");
    let unavailable = preview(&project, &base, "worker").await;
    assert_eq!(unavailable["available"], false);
    assert!(
        unavailable["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["code"] == "authorization_required")
    );
    configure_profile(&project, "worker", "fixture-profile");
    let first = preview(&project, &base, "worker").await;
    assert_eq!(first["available"], true);
    assert_eq!(
        first["model"],
        json!({"kind":"explicit","id":"fixture-selected-model","source":"task"})
    );
    assert_eq!(first["tools"]["strategy"], "native_inherited");
    assert_eq!(first["tools"]["builtin_tools"], Value::Null);
    let detail = ok(&project, "GET", &base, Value::Null).await;
    let mut body = json!({"command_id":"dispatch","expected_version":detail["version"],"revision":1,"instance_id":"worker","reason":"Approve the displayed configuration"});
    error(
        ui(&project, "POST", &format!("{base}/dispatch"), body.clone()).await,
        StatusCode::CONFLICT,
        "configuration_confirmation_required",
    );
    let next = configure_profile(&project, "worker", "fixture-profile-changed");
    body["command_id"] = json!("stale-dispatch");
    body["expected_configuration"] = first["expected_configuration"].clone();
    error(
        ui(&project, "POST", &format!("{base}/dispatch"), body.clone()).await,
        StatusCode::CONFLICT,
        "configuration_changed",
    );
    let confirmed = preview(&project, &base, "worker").await;
    assert_eq!(
        confirmed["expected_configuration"]["instance_version"],
        next.to_string()
    );
    body["command_id"] = json!("confirmed-dispatch");
    body["expected_configuration"] = confirmed["expected_configuration"].clone();
    let dispatched = ok(&project, "POST", &format!("{base}/dispatch"), body.clone()).await;
    assert_eq!(
        ok(&project, "POST", &format!("{base}/dispatch"), body).await,
        dispatched
    );
    let frozen = dispatched["task"]["runs"][0]["execution_snapshot"].clone();
    assert_eq!(frozen["instance"]["version"], next.to_string());
    assert_eq!(frozen["model"]["id"], "fixture-selected-model");
    configure_profile(&project, "worker", "edit-after-dispatch");
    project.tick();
    let context = project.factory.context("worker");
    assert_eq!(context.instance.version, next);
    assert_eq!(
        context.instance.model.as_deref(),
        Some("fixture-selected-model")
    );
    let run = dispatched["run_id"].as_str().unwrap();
    let detail = ok(&project, "GET", &base, Value::Null).await;
    assert_eq!(detail["runs"][0]["admitted_turns"], 1);
    assert_eq!(detail["runs"][0]["turn_budget_exhausted"], true);
    let budget = json!({"command_id":"more-turns","expected_version":detail["version"],"expected_limit":1,"new_limit":2,"reason":"One additional evidence answer"});
    let path = format!("{base}/runs/{run}/budget");
    let granted = ok(&project, "POST", &path, budget.clone()).await;
    assert_eq!(granted["task"]["runs"][0]["execution_snapshot"], frozen);
    assert_eq!(granted["task"]["runs"][0]["authorized_turn_limit"], 2);
    assert_eq!(
        granted["task"]["runs"][0]["budget_grants"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(ok(&project, "POST", &path, budget.clone()).await, granted);
    let mut stale = budget.clone();
    stale["command_id"] = json!("stale-budget");
    error(
        ui(&project, "POST", &path, stale).await,
        StatusCode::CONFLICT,
        "version_conflict",
    );
    let mut changed = budget;
    changed["new_limit"] = json!(3);
    error(
        ui(&project, "POST", &path, changed).await,
        StatusCode::CONFLICT,
        "idempotency_conflict",
    );
    ok(&project,"POST",&format!("{prefix}/tasks/{task}/messages"),json!({"command_id":"followup","run_id":run,"text":"Please answer using the existing evidence."})).await;
    project.factory.finish("worker");
    project.tick();
    let after = ok(&project, "GET", &base, Value::Null).await;
    assert_eq!(after["runs"].as_array().unwrap().len(), 1);
    assert_eq!(after["runs"][0]["id"], run);
    assert_eq!(after["runs"][0]["admitted_turns"], 2);
    assert_eq!(after["runs"][0]["turn_budget_exhausted"], true);
    assert_eq!(after["runs"][0]["execution_snapshot"], frozen);
    error(
        ui(
            &project,
            "GET",
            &format!("{base}/execution-preview?instance_id=worker&revision=0"),
            Value::Null,
        )
        .await,
        StatusCode::CONFLICT,
        "version_conflict",
    );
    error(
        ui(
            &project,
            "GET",
            &format!("{base}/execution-preview?instance_id=worker"),
            Value::Null,
        )
        .await,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    );
    project.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsupported_tool_configuration_is_visible_and_cannot_be_dispatched() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "unsupported-http").await;
    let prefix = "/api/v1/projects/unsupported-http";
    configure_profile(&project, "worker", "fixture-profile");
    let mut definition = definition("未支持的工具组合");
    definition["steps"][0]["execution"]["tools"] =
        json!({"kind":"selected","builtin_tools":["Read"],"mcp_servers":["external"],"skills":[]});
    let plan = create_tasks(
        &project,
        prefix,
        "unsupported",
        definition,
        json!({"researcher":"worker"}),
    )
    .await;
    let task = task_for(&plan, "source");
    let base = format!("{prefix}/task-records/{task}");
    let preview = preview(&project, &base, "worker").await;
    assert_eq!(preview["available"], false);
    assert!(
        preview["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["code"] == "unsupported_configuration")
    );
    let detail = ok(&project, "GET", &base, Value::Null).await;
    error(ui(&project,"POST",&format!("{base}/dispatch"),json!({"command_id":"unsupported-dispatch","expected_version":detail["version"],"revision":1,"instance_id":"worker","reason":"cannot silently inherit instead","expected_configuration":preview["expected_configuration"]})).await,StatusCode::CONFLICT,"unsupported_configuration");
    assert_eq!(
        ok(&project, "GET", &base, Value::Null).await["runs"],
        json!([])
    );
    project.close().await;
}

async fn seed_dependency_scenario(project: &LiveProject, prefix: &str) -> Value {
    configure_profile(project, "worker", "primary-profile");
    configure_profile(project, "other-worker", "secondary-profile");
    let copied = ok(project,"POST","/api/v1/templates/builtin-idea-validation/copy",json!({
        "command_id":"copy-qa-template","expected_version":"1","new_template_id":"qa-research-template","name":"证据、复核与报告 · 合成 QA",
    })).await;
    let mut definition = definition("证据、复核与报告 · 合成 QA");
    definition["roles"].as_array_mut().unwrap().push(json!({"role_id":"analyst","label":"独立分析","instructions":"检查上游依据，保留本轮消费的版本。"}));
    definition["steps"][0]["execution"]["per_run_max_turns"] = json!(3);
    let source = definition["steps"][0].clone();
    for (id, title, role) in [
        ("compare", "复核关键结果", "analyst"),
        ("report", "整理分析报告", "researcher"),
    ] {
        let mut step = source.clone();
        step["step_id"] = json!(id);
        step["title"] = json!(title);
        step["role_id"] = json!(role);
        step["requirements"] = requirement(&format!("【合成 QA】{title}"));
        step["depends_on"] = json!(["source"]);
        step["review_policy"] = json!("coordinator_or_user");
        definition["steps"].as_array_mut().unwrap().push(step);
    }
    let template = ok(project,"PUT","/api/v1/templates/qa-research-template",json!({"command_id":"edit-qa-template","expected_version":copied["version"],"definition":definition})).await;
    let draft = ok(project,"POST",&format!("{prefix}/plans"),json!({"command_id":"create-qa-plan","plan_id":"qa-plan","template_ref":{"template_id":"qa-research-template","version":template["version"]},"definition":definition,"role_bindings":{"researcher":"worker","analyst":"other-worker"}})).await;
    let plan = ok(
        project,
        "POST",
        &format!("{prefix}/plans/qa-plan/materialize"),
        json!({"command_id":"materialize-qa-plan","expected_version":draft["version"]}),
    )
    .await;
    let source = task_for(&plan, "source");
    let compare = task_for(&plan, "compare");
    let report = task_for(&plan, "report");
    let source_base = format!("{prefix}/task-records/{source}");
    let compare_base = format!("{prefix}/task-records/{compare}");
    let before = preview(project, &compare_base, "other-worker").await;
    assert_eq!(before["available"], false);
    assert!(
        before["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["code"] == "dependency_unsatisfied")
    );
    let detail = ok(project, "GET", &compare_base, Value::Null).await;
    error(ui(project,"POST",&format!("{compare_base}/dispatch"),json!({"command_id":"blocked-dependency","expected_version":detail["version"],"revision":1,"instance_id":"other-worker","reason":"Requires accepted upstream evidence","expected_configuration":before["expected_configuration"]})).await,StatusCode::CONFLICT,"dependency_unsatisfied");
    let first = dispatch(project, &source_base, "worker", "source-dispatch").await;
    project.tick();
    submit_worker(project, "worker", "source-submit");
    let source_detail = ok(project, "GET", &source_base, Value::Null).await;
    assert_eq!(source_detail["status"], "awaiting_review");
    assert_eq!(
        preview(project, &compare_base, "other-worker").await["available"],
        false
    );
    let main = project.factory.context("main");
    let review = project.state.owned.lock().unwrap().bridge(&main.bridge_token,tool(json!("human-gate"),"lab_review",json!({
        "task_id":source,"expected_version":source_detail["version"],"revision":1,"submission_id":source_detail["current_review_candidate_id"],"outcome":"accepted","rationale":"Coordinator cannot replace the user decision",
        "assessments":[{"criterion_index":0,"verdict":"Satisfied","evidence":[["ExecutorReport","synthetic evidence"]]}],
    }))).unwrap().unwrap();
    assert_eq!(review["result"]["isError"], true);
    assert!(
        review
            .to_string()
            .contains(&CollaborationError::HumanReviewRequired.to_string()),
        "{review}"
    );
    let accepted = accept(project, &source_base, "accept-source").await;
    assert_eq!(accepted["task"]["status"], "completed");
    let second = dispatch(project, &compare_base, "other-worker", "compare-dispatch").await;
    project.tick();
    submit_worker(project, "other-worker", "compare-submit");
    let before_reopen = ok(project, "GET", &compare_base, Value::Null).await;
    let source_detail = ok(project, "GET", &source_base, Value::Null).await;
    let reopened = ok(project,"POST",&format!("{source_base}/commands"),json!({"command_id":"reopen-source","expected_version":source_detail["version"],"action":{"type":"reopen","destination":"review","reason":"【合成 QA】用户要求再次检查上游依据"}})).await;
    assert_eq!(reopened["task"]["status"], "awaiting_review");
    let after = ok(project, "GET", &compare_base, Value::Null).await;
    assert_eq!(
        after["runs"][0]["execution_snapshot"],
        before_reopen["runs"][0]["execution_snapshot"]
    );
    assert_eq!(after["runs"][0]["dependency_premise_changed"], true);
    assert_eq!(after["runs"][0]["id"], second["run_id"]);
    assert_eq!(after["submissions"], before_reopen["submissions"]);
    let report_detail = ok(
        project,
        "GET",
        &format!("{prefix}/task-records/{report}"),
        Value::Null,
    )
    .await;
    assert_eq!(report_detail["runs"], json!([]));
    assert_eq!(
        report_detail["customization"]["dependencies"][0]["satisfied"],
        false
    );
    json!({"plan":plan,"template":template,"tasks":{"source":source,"compare":compare,"report":report},"runs":{"source":first["run_id"],"compare":second["run_id"]}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dependency_and_human_review_http_flow_preserves_reopened_run_provenance() {
    let fixture = Fixture::new();
    let project = LiveProject::start(&fixture, "dependency-http").await;
    let scenario = seed_dependency_scenario(&project, "/api/v1/projects/dependency-http").await;
    assert_eq!(scenario["plan"]["tasks"].as_array().unwrap().len(), 3);
    project.close().await;
}

/// Retained real SQLite input for browser QA, with synthetic channels only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "writes a retained synthetic Project under target/customization-visual-fixture"]
async fn write_customization_visual_fixture() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target/customization-visual-fixture");
    fs::create_dir_all(&parent).unwrap();
    let root = fs::canonicalize(parent)
        .unwrap()
        .join(format!("synthetic-{}-{stamp}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for directory in ["workspace", "private"] {
        fs::create_dir(root.join(directory)).unwrap();
    }
    let fixture = Fixture { root: root.clone() };
    let project_id = "customization-visual-synthetic";
    let project = LiveProject::start(&fixture, project_id).await;
    let scenario =
        seed_dependency_scenario(&project, &format!("/api/v1/projects/{project_id}")).await;
    fs::write(root.join("workspace/customization-qa-notes.md"),"# 模板与计划 · 合成 QA\n\n此资料由内存 SyntheticFactory 产生，通过实际 HTTP 与协作 API 写入真实 SQLite。未启动外部 Agent，未读取个人配置或凭据，未调用模型。\n\n上游证据已被用户重新打开，等待人工验收。已有复核 Run 保留原验收快照和提交；报告任务尚未派发，继续等待当前上游验收。\n").unwrap();
    {
        let mut owner = project.state.owned.lock().unwrap();
        let state = owner.state().unwrap();
        owner
            .authorize(
                "disable-native-execution",
                state.version,
                false,
                false,
                state.authorization.max_turns,
            )
            .unwrap();
        let version = owner.state().unwrap().version;
        owner.control("pause-fixture", version, "pause").unwrap();
    }
    project.close().await;
    let verifier = SyntheticFactory::default();
    let mut owner = ProjectController::open(
        WorkspaceLease::acquire(
            &root.join("workspace"),
            &root.join("private"),
            ProjectId::new(project_id).unwrap(),
        )
        .unwrap(),
        "模板与计划 · 合成 QA".into(),
        UI_TOKEN.into(),
        Box::new(verifier.clone()),
        "http://127.0.0.1:1/api/bridge/v1".into(),
    )
    .unwrap();
    for _ in 0..3 {
        owner.tick().unwrap();
    }
    let state = owner.state().unwrap();
    assert_eq!(state.control, LabControl::Paused);
    assert!(!state.authorization.native_config && !state.authorization.model_calls);
    assert!(verifier.0.lock().unwrap().is_empty());
    let compare = scenario["tasks"]["compare"].as_str().unwrap();
    let run = scenario["runs"]["compare"].as_str().unwrap();
    let persisted = owner
        .application
        .run_customization(&TaskId::new(compare).unwrap(), run)
        .unwrap();
    assert!(persisted.dependency_premise_changed && persisted.execution_snapshot.is_some());
    assert_eq!(
        owner.application.task_page(None, 256).unwrap().items.len(),
        3
    );
    let manifest = json!({
        "purpose":"Synthetic browser QA for templates, plans and immutable Run provenance",
        "project_id":project_id,"workspace":root.join("workspace"),"private_state":root.join("private"),
        "template_catalog":root.join("project-registry/templates.sqlite"),"scenario":scenario,
        "source":"ignored write_customization_visual_fixture; real HTTP/ProjectController/SQLite; SyntheticFactory",
        "external_agent_processes":0,"model_calls":0,"personal_config_or_credentials_read":false,
        "authorization":state.authorization,"control":state.control,
    });
    owner.shutdown().unwrap();
    drop(owner);
    let path = root.join("QA-FIXTURE.json");
    fs::write(&path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    println!("Customization visual QA fixture: {}", path.display());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "writes a retained configured Fine approval for browser QA; no external Agent"]
async fn write_fine_approval_visual_fixture() {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let parent = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target/customization-visual-fixture");
    fs::create_dir_all(&parent).unwrap();
    let root = fs::canonicalize(parent)
        .unwrap()
        .join(format!("fine-approval-{}-{stamp}", std::process::id()));
    fs::create_dir(&root).unwrap();
    for name in ["workspace", "private"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    let fixture = Fixture { root: root.clone() };
    let project_id = "fine-approval-visual";
    let project = LiveProject::start(&fixture, project_id).await;
    project.factory.finish("main");
    project.tick();
    {
        let mut owner = project.state.owned.lock().unwrap();
        let version = owner.state().unwrap().version;
        owner
            .configure_without_coordinator(
                "before-fine",
                version,
                vec!["worker".into()],
                ControlMode::Fine,
            )
            .unwrap();
        let mut instance = owner.state().unwrap().instances["main"].clone();
        instance.runtime = AgentRuntime::Claude;
        owner
            .put_instance("fine-main-runtime", 1, instance)
            .unwrap();
        let version = owner.state().unwrap().version;
        owner
            .select_coordinator(
                "fine-main",
                version,
                "main",
                vec!["worker".into()],
                ControlMode::Fine,
            )
            .unwrap();
        let version = owner.state().unwrap().version;
        owner
            .send(
                "fine-start",
                version,
                "【合成 QA】请提出有明确模型、工具和轮次预算的计划任务。",
            )
            .unwrap();
    }
    project.tick();
    configure_profile(&project, "worker", "fine-worker-profile");
    let prefix = format!("/api/v1/projects/{project_id}");
    let mut def = definition("待人类确认的配置提案");
    def["steps"][0]["execution"]["tools"] =
        json!({"kind":"selected","builtin_tools":["Read"],"mcp_servers":[],"skills":[]});
    def["steps"][0]["execution"]["per_run_max_turns"] = json!(3);
    let plan = create_tasks(
        &project,
        &prefix,
        "fine-proposal-plan",
        def,
        json!({"researcher":"worker"}),
    )
    .await;
    let task = task_for(&plan, "source");
    let preview = preview(&project, &format!("{prefix}/task-records/{task}"), "worker").await;
    let response=project.bridge("main",vec![tool(json!(99),"lab_continue_task",json!({"task_id":task,"expected_version":"1","revision":1,"instance_id":"worker","reason":"【合成 QA】批准前核对选定模型、Read-only工具和三轮预算。","expected_configuration":preview["expected_configuration"]}))]).await;
    let approval = result(&response[0]);
    let budget_plan = create_tasks(
        &project,
        &prefix,
        "retained-budget-plan",
        definition("写入前保留的 Run 额度"),
        json!({"researcher":"worker"}),
    )
    .await;
    let budget_task = task_for(&budget_plan, "source");
    let budget_dispatch = dispatch(
        &project,
        &format!("{prefix}/task-records/{budget_task}"),
        "worker",
        "retained-budget-dispatch",
    )
    .await;
    let budget_run = budget_dispatch["run_id"].as_str().unwrap().to_owned();
    // Reproduce the real durable boundary between Run admission and the first
    // native write. No ChatTurn/native Started fact is invented by this fixture.
    project
        .state
        .owned
        .lock()
        .unwrap()
        .application
        .admit_run_turn(
            &TaskId::new(&budget_task).unwrap(),
            &budget_run,
            "fixture-admitted-before-native-write",
        )
        .unwrap();
    {
        let mut owner = project.state.owned.lock().unwrap();
        let state = owner.state().unwrap();
        owner
            .authorize(
                "disable-fixture-native",
                state.version,
                false,
                false,
                state.authorization.max_turns,
            )
            .unwrap();
        let version = owner.state().unwrap().version;
        owner.control("pause-fixture", version, "pause").unwrap();
    }
    project.close().await;
    let manifest = json!({"purpose":"Synthetic configured Fine approval modal; original proposal and human preview are distinct","project_id":project_id,"workspace":root.join("workspace"),"private_state":root.join("private"),"approval":approval,"task_id":task,"expected_configuration":preview["expected_configuration"],"budget_task_id":budget_task,"budget_run_id":budget_run,"budget_boundary":"one Run admission committed before native write; queued input retained, Run not started or ended","external_agent_processes":0,"model_calls":0,"authorization":{"native_config":false,"model_calls":false},"control":"paused"});
    let path = root.join("QA-FIXTURE.json");
    fs::write(&path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
    println!("Fine approval visual QA fixture: {}", path.display());
}
