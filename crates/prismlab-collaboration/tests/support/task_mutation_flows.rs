use super::*;
use prismlab_application::{
    Assessment, Command, MaterialDraft, MaterialOrigin, MaterialSource, PlanCommand, ReviewPolicy,
    ReviewResult, Source, Verdict,
};

fn start(mode: ControlMode) -> (Fixture, Harness, ProjectController) {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner_factory(Box::new(SummaryFactory(harness.clone())));
    configured(&mut owner, AgentRuntime::Claude, AgentRuntime::Codex, mode);
    owner
        .send(
            "begin",
            owner.state().unwrap().version,
            "Continue the authorized project",
        )
        .unwrap();
    tick(&mut owner, 3);
    (fixture, harness, owner)
}

fn pending(owner: &mut ProjectController, id: &str, coordinator: &str) {
    user_task_command(
        owner,
        &format!("create-{}", NEXT.fetch_add(1, Ordering::Relaxed)),
        id,
        Command::Create {
            coordinator: Some(coordinator.into()),
            requirements: serde_json::from_value(requirement()).unwrap(),
        },
    );
}

fn version(owner: &ProjectController, task: &str) -> String {
    owner
        .application
        .task(&TaskId::new(task).unwrap())
        .unwrap()
        .version
        .to_string()
}

fn revise(owner: &ProjectController, task: &str, requirements: Value) -> Value {
    json!({"task_id":task,"expected_version":version(owner,task),"expected_revision":1,"requirements":requirements,"reason":"Additional evidence changes this task"})
}

fn reopen(owner: &ProjectController, task: &str, destination: &str) -> Value {
    json!({"task_id":task,"expected_version":version(owner,task),"destination":destination,"reason":"New evidence shows further work is required"})
}

fn denied(
    owner: &mut ProjectController,
    harness: &Harness,
    instance: &str,
    id: i64,
    name: &str,
    args: Value,
) -> Value {
    let response = owner.bridge(&harness.token(instance), json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})).unwrap().unwrap();
    assert_eq!(response["result"]["isError"], true, "{response}");
    response
}

fn accept(owner: &mut ProjectController, harness: &Harness, task: &str) {
    let submitted = tool(
        owner,
        harness,
        "worker",
        1,
        "lab_submit",
        json!({
            "adopted_revision":1,"summary":"First result","artifacts":["result.csv"],"checks":["original checks passed"],"remaining_work":[],
        }),
    );
    harness.finish("worker", ChannelTurnOutcome::Completed);
    tick(owner, 3);
    owner
        .review_task(
            "accept",
            &TaskReviewRequest {
                task_id: task.into(),
                expected_version: version(owner, task).parse().unwrap(),
                revision: 1,
                submission_id: submitted["submission_id"].as_str().unwrap().into(),
                outcome: ReviewResult::Accepted,
                rationale: "Accepted on the evidence then available".into(),
                assessments: vec![Assessment {
                    criterion_index: 0,
                    verdict: Verdict::Satisfied,
                    evidence: vec![(Source::UserConfirmation, "Original checks observed".into())],
                }],
            },
        )
        .unwrap();
    tick(owner, 2);
}

fn completed(mode: ControlMode) -> (Fixture, Harness, ProjectController, String, String) {
    let (fixture, harness, mut owner) = start(mode);
    let dispatched = tool(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    if mode == ControlMode::Fine {
        owner
            .approve(
                "dispatch-allow",
                dispatched["approval_id"].as_str().unwrap(),
                true,
            )
            .unwrap();
    }
    tick(&mut owner, 3);
    let task = dispatched["task_id"].as_str().unwrap().to_owned();
    let run = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap()
        .task
        .runs()[0]
        .id
        .as_str()
        .to_owned();
    owner
        .write_project_material(
            "result-record",
            "result",
            None,
            MaterialDraft {
                title: "Initial result".into(),
                category: "结果".into(),
                tags: vec![],
                content: MaterialSource::Markdown {
                    text: "Original evidence".into(),
                },
                change_note: "First attempt".into(),
                origin: Some(MaterialOrigin {
                    task_id: task.clone(),
                    run_id: Some(run.clone()),
                    revision: 1,
                }),
                inputs: vec![],
            },
        )
        .unwrap();
    accept(&mut owner, &harness, &task);
    (fixture, harness, owner, task, run)
}

fn mutation_feedback(owner: &ProjectController, task: &str) -> Vec<ChatMessage> {
    owner
        .conversation
        .messages(None, Some(task), 256)
        .unwrap()
        .items
        .into_iter()
        .filter(|message| message.id.ends_with("-task-mutation-feedback"))
        .collect()
}

#[test]
fn automatic_reopen_continues_the_same_task_and_keeps_accepted_evidence() {
    let (_fixture, harness, mut owner, task, run) = completed(ControlMode::Automatic);
    let old = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap();
    let original_requirements = tool(
        &mut owner,
        &harness,
        "main",
        9,
        "lab_task_status",
        json!({"task_id":task}),
    )["requirements"]
        .clone();
    let request = reopen(&owner, &task, "rework");
    let receipt = tool(
        &mut owner,
        &harness,
        "main",
        10,
        "lab_reopen_task",
        request.clone(),
    );
    assert_eq!(receipt["state"], "reopened_for_rework");
    assert_eq!(
        tool(&mut owner, &harness, "main", 10, "lab_reopen_task", request),
        receipt
    );
    let reopened = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap();
    assert_eq!(reopened.task.status(), TaskStatus::AwaitingAuthorization);
    assert_eq!(reopened.task.reviews(), old.task.reviews());
    assert_eq!(reopened.task.reopenings().len(), 1);
    assert_eq!(reopened.task.runs().len(), 1);
    assert!(
        mutation_feedback(&owner, &task)[0]
            .text
            .contains(&format!("任务版本 {}", reopened.version))
    );
    assert_eq!(
        owner
            .material("result", Some("1"))
            .unwrap()
            .origin
            .unwrap()
            .run_id
            .as_deref(),
        Some(run.as_str())
    );
    let status = tool(
        &mut owner,
        &harness,
        "main",
        11,
        "lab_task_status",
        json!({"task_id":task}),
    );
    assert_eq!(status["requirements"], original_requirements);
    let next = tool(
        &mut owner,
        &harness,
        "main",
        12,
        "lab_continue_task",
        json!({
            "task_id":task,"expected_version":reopened.version.to_string(),"revision":1,"instance_id":"worker","reason":"Repair the original accepted task",
        }),
    );
    tick(&mut owner, 3);
    let latest = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap();
    assert_eq!(latest.task.runs().len(), 2);
    assert_eq!(
        latest.task.runs()[1].id.as_str(),
        next["run_id"].as_str().unwrap()
    );
    assert_eq!(
        owner.application.task_page(None, 256).unwrap().items.len(),
        1
    );
    assert_eq!(mutation_feedback(&owner, &task).len(), 1);
    owner.shutdown().unwrap();
}

#[test]
fn fine_reopen_and_revision_wait_for_real_approval_and_denial_returns_during_pause() {
    let (_fixture, harness, mut owner, task, _) = completed(ControlMode::Fine);
    let request = reopen(&owner, &task, "rework");
    let proposal = tool(&mut owner, &harness, "main", 20, "lab_reopen_task", request);
    let id = proposal["approval_id"].as_str().unwrap();
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(&task).unwrap())
            .unwrap()
            .task
            .status(),
        TaskStatus::Completed
    );
    assert!(
        owner
            .approval_configuration(&owner.state().unwrap().approvals[id])
            .unwrap()
            .deny_available
    );
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    owner.approve("reject-reopen", id, false).unwrap();
    owner.approve("reject-reopen", id, false).unwrap();
    tick(&mut owner, 2);
    assert_eq!(harness.peer("main").lock().unwrap().turns.len(), 1);
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(&task).unwrap())
            .unwrap()
            .task
            .status(),
        TaskStatus::Completed
    );
    let feedback = mutation_feedback(&owner, &task);
    assert_eq!(feedback.len(), 1);
    assert_eq!(feedback[0].delivery, MessageDelivery::Queued);
    assert_eq!(feedback[0].recipient.as_deref(), Some("main"));
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    let request = reopen(&owner, &task, "rework");
    let proposal = tool(&mut owner, &harness, "main", 21, "lab_reopen_task", request);
    let id = proposal["approval_id"].as_str().unwrap();
    owner.approve("accept-reopen", id, true).unwrap();
    assert!(
        !owner
            .approval_configuration(&owner.state().unwrap().approvals[id])
            .unwrap()
            .deny_available
    );
    let mut requirements = requirement();
    requirements["deliverables"] = json!(["result", "explicit comparison"]);
    let request = revise(&owner, &task, requirements);
    let proposal = tool(&mut owner, &harness, "main", 22, "lab_revise_task", request);
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(&task).unwrap())
            .unwrap()
            .task
            .revisions()
            .len(),
        1
    );
    owner
        .approve(
            "accept-revision",
            proposal["approval_id"].as_str().unwrap(),
            true,
        )
        .unwrap();
    let view = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap();
    assert_eq!(view.task.current_revision().number.get(), 2);
    assert_eq!(view.task.runs().len(), 1);
    assert_eq!(mutation_feedback(&owner, &task).len(), 3);
    owner.shutdown().unwrap();
}

#[test]
fn automatic_changes_to_goal_scope_or_acceptance_require_a_user_but_delivery_details_do_not() {
    for field in ["goal", "work_scope", "acceptance_criteria", "deliverables"] {
        let (_fixture, harness, mut owner) = start(ControlMode::Automatic);
        pending(&mut owner, "task", "main");
        let mut requirements = requirement();
        requirements[field] = if matches!(field, "goal" | "work_scope") {
            json!("Changed requirement")
        } else {
            json!(["Changed requirement"])
        };
        let request = revise(&owner, "task", requirements);
        let result = tool(&mut owner, &harness, "main", 1, "lab_revise_task", request);
        let view = owner
            .application
            .task(&TaskId::new("task").unwrap())
            .unwrap();
        if field == "deliverables" {
            assert_eq!(result["state"], "revised");
            assert_eq!(view.task.revisions().len(), 2);
        } else {
            assert_eq!(result["state"], "awaiting_approval");
            assert_eq!(view.task.revisions().len(), 1);
            assert_eq!(
                owner.state().unwrap().approvals[result["approval_id"].as_str().unwrap()].kind,
                "task_mutation"
            );
            owner
                .approve("allow", result["approval_id"].as_str().unwrap(), true)
                .unwrap();
            assert_eq!(
                owner
                    .application
                    .task(&TaskId::new("task").unwrap())
                    .unwrap()
                    .task
                    .revisions()
                    .len(),
                2
            );
        }
        assert!(
            owner
                .application
                .task(&TaskId::new("task").unwrap())
                .unwrap()
                .task
                .runs()
                .is_empty()
        );
        owner.shutdown().unwrap();
    }
}

#[test]
fn user_required_acceptance_cannot_be_reopened_automatically() {
    let (_fixture, harness, mut owner) = start(ControlMode::Automatic);
    let mut worker = owner.state().unwrap().instances["worker"].clone();
    worker.profile = Some(json!({"synthetic_profile":"approved"}));
    owner
        .put_instance("worker-profile", worker.version, worker)
        .unwrap();
    let mut definition = builtin_templates().remove(0).definition;
    definition.steps.truncate(1);
    definition.steps[0].review_policy = ReviewPolicy::UserRequired;
    definition.steps[0].requirements = serde_json::from_value(requirement()).unwrap();
    let role = definition.steps[0].role_id.clone();
    owner
        .change_plan(
            "plan-create",
            "plan",
            0,
            PlanCommand::Create {
                template_ref: None,
                definition,
                role_bindings: BTreeMap::from([(role, "worker".into())]),
            },
        )
        .unwrap();
    let plan = owner
        .materialize_plan("plan-materialize", "plan", 1)
        .unwrap();
    let task = plan.tasks[0].task_id.clone();
    let preview = owner.execution_preview(&task, "worker", 1).unwrap();
    owner
        .dispatch_task_configured(
            "plan-dispatch",
            TaskDispatchRequest {
                task_id: task.clone(),
                expected_version: 1,
                revision: 1,
                instance_id: "worker".into(),
                reason: "User starts study".into(),
            },
            preview.expected_configuration,
        )
        .unwrap();
    tick(&mut owner, 3);
    accept(&mut owner, &harness, &task);
    let request = reopen(&owner, &task, "review");
    let result = tool(&mut owner, &harness, "main", 1, "lab_reopen_task", request);
    assert_eq!(result["state"], "awaiting_approval");
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(&task).unwrap())
            .unwrap()
            .task
            .status(),
        TaskStatus::Completed
    );
    owner
        .approve(
            "reopen-allow",
            result["approval_id"].as_str().unwrap(),
            true,
        )
        .unwrap();
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(&task).unwrap())
            .unwrap()
            .task
            .status(),
        TaskStatus::AwaitingReview
    );
    owner.shutdown().unwrap();
}

#[test]
fn continue_task_metadata_distinguishes_audit_reason_from_worker_instructions() {
    let tools = tool_descriptions(MessageAuthor::Coordinator);
    let tool = tools
        .iter()
        .find(|tool| tool["name"] == "lab_continue_task")
        .unwrap();
    let description = tool["description"].as_str().unwrap();
    for guidance in [
        "audit explanation only",
        "not additional executor instructions",
        "does not change the frozen task requirements",
        "lab_revise_task before lab_continue_task",
        "lab_send_message for information only",
        "A still-live previous Run must be explicitly stopped or reconciled",
        "Fine mode requests user approval",
    ] {
        assert!(
            description.contains(guidance),
            "missing guidance: {guidance}"
        );
    }

    let mut input_schema = tool["inputSchema"].clone();
    let reason_description = input_schema["properties"]["reason"]
        .as_object_mut()
        .unwrap()
        .remove("description")
        .unwrap();
    let reason_description = reason_description.as_str().unwrap();
    for guidance in [
        "Audit reason",
        "not sent as additional executor instructions",
        "does not change frozen requirements",
        "lab_revise_task before continuing",
        "send information with lab_send_message",
    ] {
        assert!(
            reason_description.contains(guidance),
            "missing reason guidance: {guidance}"
        );
    }

    // Descriptions add guidance, not fields, validation rules or role authority.
    assert_eq!(
        input_schema,
        json!({
            "type":"object",
            "properties":{
                "task_id":{"type":"string"},
                "expected_version":{
                    "description":"Current positive task version as a JSON integer or decimal string.",
                    "oneOf":[
                        {"type":"integer","minimum":1},
                        {"type":"string","minLength":1}
                    ]
                },
                "revision":{"type":"integer","minimum":1},
                "instance_id":{"type":"string"},
                "reason":{"type":"string"},
                "model":{
                    "type":"string",
                    "maxLength":512,
                    "description":"Optional model for this Run only, from the models listed under model_choice for the member in Team; needs instance_id. Omit to use the member's own model."
                },
                "thinking":{
                    "type":"string",
                    "maxLength":128,
                    "description":"Optional thinking level for this Run only, from thinking_levels under model_choice for the member in Team; needs instance_id. Omit to use the member's own level."
                },
                "resource_selection":{
                    "enum":["automatic","manual","none"],
                    "description":"Resource policy for this Run. Omit for automatic matching; manual uses the exact resources list (including an empty list); none skips on-demand resources. Fixed task attachments keep their own policy."
                },
                "resources":{
                    "type":"array",
                    "maxItems":256,
                    "uniqueItems":true,
                    "items":{"type":"string","minLength":1,"maxLength":96},
                    "description":"Exact allowed Skill/MCP IDs chosen for this task. A nonempty list implies manual selection and adds no other candidates. Omit to use automatic matching; never combine a nonempty list with automatic or none."
                },
                "resource_reasons":{
                    "type":"object",
                    "maxProperties":256,
                    "additionalProperties":{"type":"string","minLength":1,"maxLength":2048},
                    "description":"Optional task-specific reason for each explicitly selected resource, keyed by its exact ID in resources. Each reason must be nonempty, single-line, and at most 2048 UTF-8 bytes. Reasons are frozen for this Run and shown to the executor and in dispatch approval."
                },
                "expected_configuration":{
                    "type":"object",
                    "properties":{
                        "instance_version":{"type":"string"},
                        "mode":{"enum":["automatic","fine"]}
                    },
                    "required":["instance_version","mode"],
                    "additionalProperties":false
                },
                "inputs":{
                    "type":"array","maxItems":100,
                    "items":{
                        "type":"object",
                        "properties":{
                            "material_id":{"type":"string"},
                            "version":{"type":"string"}
                        },
                        "required":["material_id","version"],
                        "additionalProperties":false
                    }
                }
            },
            "required":["task_id","expected_version","revision","instance_id","reason"],
            "additionalProperties":false
        })
    );
    assert!(
        !tool_descriptions(MessageAuthor::Executor)
            .iter()
            .any(|tool| tool["name"] == "lab_continue_task")
    );
}

#[test]
fn task_mutations_enforce_role_scope_schema_and_summary_only() {
    let (_fixture, harness, mut owner, task, _) = completed(ControlMode::Fine);
    pending(&mut owner, "foreign", "other-coordinator");
    let request = revise(&owner, "foreign", requirement());
    denied(&mut owner, &harness, "main", 30, "lab_revise_task", request);
    let mut request = reopen(&owner, &task, "rework");
    request["actor"] = json!("user");
    denied(&mut owner, &harness, "main", 31, "lab_reopen_task", request);
    let mut requirements = requirement();
    requirements["extra"] = json!("unpublished");
    pending(&mut owner, "pending", "main");
    let request = revise(&owner, "pending", requirements);
    denied(&mut owner, &harness, "main", 32, "lab_revise_task", request);
    // Fine-mode feedback wakes the live coordinator directly; mutations still require approval.
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 3);
    assert!(
        !harness
            .peer("main")
            .lock()
            .unwrap()
            .context
            .as_ref()
            .unwrap()
            .summary_only
    );
    let request = reopen(&owner, &task, "rework");
    let reopen_proposal = tool(&mut owner, &harness, "main", 1, "lab_reopen_task", request);
    assert_eq!(reopen_proposal["state"], "awaiting_approval");
    let request = revise(&owner, "pending", requirement());
    let revise_proposal = tool(&mut owner, &harness, "main", 2, "lab_revise_task", request);
    assert_eq!(revise_proposal["state"], "awaiting_approval");
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(&task).unwrap())
            .unwrap()
            .task
            .reopenings()
            .len(),
        0
    );
    owner.shutdown().unwrap();

    let (_fixture, harness, mut owner) = start(ControlMode::Automatic);
    let dispatched = tool(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement()}),
    );
    tick(&mut owner, 3);
    let task = dispatched["task_id"].as_str().unwrap();
    let request = revise(&owner, task, requirement());
    denied(
        &mut owner,
        &harness,
        "worker",
        1,
        "lab_revise_task",
        request,
    );
    let request = reopen(&owner, task, "rework");
    denied(
        &mut owner,
        &harness,
        "worker",
        2,
        "lab_reopen_task",
        request,
    );
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(task).unwrap())
            .unwrap()
            .task
            .revisions()
            .len(),
        1
    );
    owner.shutdown().unwrap();
}

#[test]
fn task_mutation_cas_pause_cancellation_and_budget_are_not_tool_prompt_hints() {
    let (_fixture, harness, mut owner) = start(ControlMode::Automatic);
    pending(&mut owner, "task", "main");
    let mut requirements = requirement();
    requirements["deliverables"] = json!(["more precise output"]);
    let mut request = revise(&owner, "task", requirements.clone());
    request["expected_version"] = json!("2");
    denied(&mut owner, &harness, "main", 1, "lab_revise_task", request);
    let request = revise(&owner, "task", requirements.clone());
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    denied(
        &mut owner,
        &harness,
        "main",
        2,
        "lab_revise_task",
        request.clone(),
    );
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    assert_eq!(
        tool(&mut owner, &harness, "main", 2, "lab_revise_task", request)["revision"],
        2
    );
    pending(&mut owner, "cancelled", "main");
    user_task_command(
        &mut owner,
        "cancel",
        "cancelled",
        Command::Cancel {
            reason: "user stopped this task".into(),
        },
    );
    let request = revise(&owner, "cancelled", requirements.clone());
    denied(&mut owner, &harness, "main", 3, "lab_revise_task", request);
    pending(&mut owner, "no-budget", "main");
    let state = owner.state().unwrap();
    owner
        .authorize(
            "limit",
            state.version,
            true,
            true,
            state.authorization.used_turns,
        )
        .unwrap();
    let request = revise(&owner, "no-budget", requirements);
    denied(&mut owner, &harness, "main", 4, "lab_revise_task", request);
    assert_eq!(
        owner
            .application
            .task(&TaskId::new("no-budget").unwrap())
            .unwrap()
            .task
            .revisions()
            .len(),
        1
    );
    owner.shutdown().unwrap();
}

#[test]
fn committed_automatic_revision_restores_its_receipt_after_pause_without_another_revision() {
    let (fixture, harness, mut owner) = start(ControlMode::Automatic);
    pending(&mut owner, "task", "main");
    let mut requirements = requirement();
    requirements["deliverables"] = json!(["precise result"]);
    let request = revise(&owner, "task", requirements);
    let db = rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_tool_result BEFORE UPDATE OF result ON tool_calls WHEN NEW.request LIKE '%lab_revise_task%' BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    denied(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_revise_task",
        request.clone(),
    );
    assert_eq!(
        owner
            .application
            .task(&TaskId::new("task").unwrap())
            .unwrap()
            .task
            .revisions()
            .len(),
        2
    );
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    db.execute_batch("DROP TRIGGER fail_tool_result;").unwrap();
    let receipt = tool(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_revise_task",
        request.clone(),
    );
    assert_eq!(receipt["revision"], 2);
    assert_eq!(
        tool(&mut owner, &harness, "main", 1, "lab_revise_task", request),
        receipt
    );
    assert_eq!(
        owner
            .application
            .task(&TaskId::new("task").unwrap())
            .unwrap()
            .task
            .revisions()
            .len(),
        2
    );
    assert_eq!(mutation_feedback(&owner, "task").len(), 1);
    tick(&mut owner, 2);
    assert_eq!(harness.peer("main").lock().unwrap().turns.len(), 1);
    owner.shutdown().unwrap();
}

#[test]
fn approved_revision_recovers_after_feedback_failure_without_a_second_effect_or_lost_message() {
    let (fixture, harness, mut owner) = start(ControlMode::Fine);
    pending(&mut owner, "task", "main");
    let request = revise(&owner, "task", requirement());
    let proposal = tool(&mut owner, &harness, "main", 1, "lab_revise_task", request);
    let id = proposal["approval_id"].as_str().unwrap();
    let db = rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_mutation_feedback BEFORE INSERT ON messages WHEN NEW.id LIKE '%-task-mutation-feedback' BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    assert_eq!(
        owner.approve("allow", id, true),
        Err(CollaborationError::Storage)
    );
    assert_eq!(
        owner
            .application
            .task(&TaskId::new("task").unwrap())
            .unwrap()
            .task
            .revisions()
            .len(),
        2
    );
    let approval = owner.state().unwrap().approvals[id].clone();
    assert_eq!(approval.decision, Some(true));
    assert_eq!(approval.payload["response_delivery"], "not_queued");
    assert!(
        !owner
            .approval_configuration(&approval)
            .unwrap()
            .deny_available
    );
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    db.execute_batch("DROP TRIGGER fail_mutation_feedback;")
        .unwrap();
    owner.approve("allow", id, true).unwrap();
    owner.approve("allow", id, true).unwrap();
    assert_eq!(
        owner.state().unwrap().approvals[id].payload["response_delivery"],
        "queued"
    );
    assert_eq!(mutation_feedback(&owner, "task").len(), 1);
    assert_eq!(
        mutation_feedback(&owner, "task")[0].delivery,
        MessageDelivery::Queued
    );
    assert_eq!(
        owner.approve("deny-later", id, false),
        Err(CollaborationError::InvalidTransition)
    );
    assert_eq!(
        owner
            .application
            .task(&TaskId::new("task").unwrap())
            .unwrap()
            .task
            .revisions()
            .len(),
        2
    );
    owner.shutdown().unwrap();
}

#[test]
fn approval_failure_is_reported_to_the_original_coordinator_and_retry_uses_the_same_command() {
    let (_fixture, harness, mut owner) = start(ControlMode::Fine);
    pending(&mut owner, "task", "main");
    let request = revise(&owner, "task", requirement());
    let proposal = tool(&mut owner, &harness, "main", 1, "lab_revise_task", request);
    let id = proposal["approval_id"].as_str().unwrap();
    let db = rusqlite::Connection::open(owner.lease.database_path()).unwrap();
    db.execute_batch("CREATE TRIGGER fail_mutation BEFORE INSERT ON commands WHEN NEW.id LIKE '%-task-mutation' BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    assert_eq!(
        owner.approve("allow", id, true),
        Err(CollaborationError::Storage)
    );
    assert_eq!(
        owner
            .application
            .task(&TaskId::new("task").unwrap())
            .unwrap()
            .task
            .revisions()
            .len(),
        1
    );
    let messages = owner
        .conversation
        .messages(None, Some("task"), 256)
        .unwrap()
        .items;
    assert!(
        messages
            .iter()
            .any(|message| message.id.contains("task-mutation-failure")
                && message.recipient.as_deref() == Some("main")
                && message.delivery == MessageDelivery::Queued)
    );
    db.execute_batch("DROP TRIGGER fail_mutation;").unwrap();
    owner.approve("allow", id, true).unwrap();
    assert_eq!(
        owner
            .application
            .task(&TaskId::new("task").unwrap())
            .unwrap()
            .task
            .revisions()
            .len(),
        2
    );
    owner.shutdown().unwrap();
}

#[test]
fn stale_revision_approval_can_be_denied_without_overwriting_the_users_new_requirements() {
    let (_fixture, harness, mut owner) = start(ControlMode::Fine);
    pending(&mut owner, "task", "main");
    let request = revise(&owner, "task", requirement());
    let proposal = tool(&mut owner, &harness, "main", 1, "lab_revise_task", request);
    let id = proposal["approval_id"].as_str().unwrap();
    let mut updated = requirement();
    updated["goal"] = json!("The user's newer goal");
    user_task_command(
        &mut owner,
        "user-new-requirements",
        "task",
        Command::Revise {
            revision: 1,
            requirements: serde_json::from_value(updated.clone()).unwrap(),
            reason: "The user changed the goal before approving the old proposal".into(),
        },
    );
    assert_eq!(
        owner.approve("stale-allow", id, true),
        Err(CollaborationError::VersionConflict)
    );
    let failed = owner.state().unwrap().approvals[id].clone();
    assert_eq!(failed.payload["effect_state"], "not_applied");
    assert!(
        owner
            .approval_configuration(&failed)
            .unwrap()
            .deny_available
    );
    owner.approve("withdraw-stale", id, false).unwrap();
    assert_eq!(
        owner.approve("stale-allow", id, true),
        Err(CollaborationError::InvalidTransition)
    );
    let denied = owner.state().unwrap().approvals[id].clone();
    assert_eq!(denied.decision, Some(false));
    assert_eq!(denied.payload["response_delivery"], "queued");
    assert_eq!(
        denied.payload["human_decisions"].as_array().unwrap().len(),
        2
    );
    let task = owner
        .application
        .task(&TaskId::new("task").unwrap())
        .unwrap()
        .task;
    assert_eq!(task.revisions().len(), 2);
    assert_eq!(
        task.current_revision().requirements.goal(),
        updated["goal"].as_str().unwrap()
    );
    assert!(task.runs().is_empty());
    assert_eq!(mutation_feedback(&owner, "task").len(), 1);
    owner.shutdown().unwrap();
}

#[test]
fn native_fine_permission_describes_the_new_tools_and_existing_long_task_ids_remain_usable() {
    let (_fixture, harness, mut owner) = start(ControlMode::Fine);
    let task = "t".repeat(513);
    pending(&mut owner, &task, "main");
    let request = revise(&owner, &task, requirement());
    let peer = harness.peer("main");
    let turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::PermissionRequested {
            turn_key: turn.clone(),
            request_id: "mutation-permission".into(),
            tool_item_id: None,
            kind: "mcp__prismlab__lab_revise_task".into(),
            payload: request.clone(),
        });
    tick(&mut owner, 1);
    let approval = owner.state().unwrap().approvals[&format!("{turn}:mutation-permission")].clone();
    assert_eq!(approval.payload["allow_available"], true);
    assert!(approval.summary.contains("expected_revision"));
    assert_eq!(approval.decision, Some(true));
    assert_eq!(approval.payload["lab_bridge_auto"], true);
    assert_eq!(approval.payload["auto_approved"], true);
    let proposal = tool(&mut owner, &harness, "main", 1, "lab_revise_task", request);
    owner
        .approve(
            "long-task-allow",
            proposal["approval_id"].as_str().unwrap(),
            true,
        )
        .unwrap();
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(task).unwrap())
            .unwrap()
            .task
            .revisions()
            .len(),
        2
    );
    owner.shutdown().unwrap();
}

#[test]
fn scoped_coordinator_stop_blocks_new_task_mutations_and_unapplied_approvals() {
    for mode in [ControlMode::Automatic, ControlMode::Fine] {
        for interrupt_failure in [false, true] {
            let (_fixture, harness, mut owner, completed_task, _) = completed(mode);
            pending(&mut owner, "pending", "main");
            pending(&mut owner, "proposal", "main");
            let mut protected = requirement();
            protected["goal"] = json!("Proposed new goal");
            let request = revise(&owner, "proposal", protected);
            let proposal = tool(&mut owner, &harness, "main", 20, "lab_revise_task", request);
            let approval_id = proposal["approval_id"].as_str().unwrap();
            let approvals_before = owner.state().unwrap().approvals.len();
            let peer = harness.peer("main");
            peer.lock().unwrap().interrupt_failures = usize::from(interrupt_failure);
            let stopped = owner.control_scoped(
                "stop-before-mutation",
                owner.state().unwrap().version,
                "stop",
                ControlScope::Coordinator,
            );
            assert_eq!(
                stopped,
                if interrupt_failure {
                    Err(CollaborationError::Busy)
                } else {
                    Ok(())
                }
            );
            assert!(
                owner
                    .state()
                    .unwrap()
                    .scoped_controls
                    .contains_key("stop-before-mutation")
            );
            // Keep the source channel/turn open, just as when the native stop
            // has not completed or the interrupt could not be enqueued.
            peer.lock()
                .unwrap()
                .events
                .retain(|event| !matches!(event, ChannelEvent::TurnEnded { .. }));
            let mut details = requirement();
            details["deliverables"] = json!(["Additional detail within the original scope"]);
            let request = revise(&owner, "pending", details);
            denied(&mut owner, &harness, "main", 21, "lab_revise_task", request);
            let request = reopen(&owner, &completed_task, "rework");
            denied(&mut owner, &harness, "main", 22, "lab_reopen_task", request);
            assert_eq!(owner.state().unwrap().approvals.len(), approvals_before);
            assert_eq!(
                owner.approve("approve-stopped-source", approval_id, true),
                Err(CollaborationError::InvalidTransition)
            );
            assert_eq!(owner.state().unwrap().approvals[approval_id].decision, None);
            assert_eq!(
                owner
                    .application
                    .task(&TaskId::new("pending").unwrap())
                    .unwrap()
                    .task
                    .revisions()
                    .len(),
                1
            );
            assert_eq!(
                owner
                    .application
                    .task(&TaskId::new("proposal").unwrap())
                    .unwrap()
                    .task
                    .revisions()
                    .len(),
                1
            );
            assert!(
                owner
                    .application
                    .task(&TaskId::new(&completed_task).unwrap())
                    .unwrap()
                    .task
                    .reopenings()
                    .is_empty()
            );
            harness.finish("main", ChannelTurnOutcome::Interrupted);
            tick(&mut owner, 1);
            owner.shutdown().unwrap();
        }
    }
}

#[test]
fn scoped_stop_keeps_committed_mutation_receipts_and_does_not_block_a_later_turn() {
    let (fixture, harness, mut owner) = start(ControlMode::Automatic);
    pending(&mut owner, "task", "main");
    let mut requirements = requirement();
    requirements["deliverables"] = json!(["Detailed output"]);
    let request = revise(&owner, "task", requirements.clone());
    let db = rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_tool_result BEFORE UPDATE OF result ON tool_calls WHEN NEW.request LIKE '%lab_revise_task%' BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    denied(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_revise_task",
        request.clone(),
    );
    let peer = harness.peer("main");
    let source_turn = peer.lock().unwrap().turns[0].0.clone();
    peer.lock().unwrap().interrupt_failures = 1;
    assert_eq!(
        owner.control_scoped(
            "stop-receipt",
            owner.state().unwrap().version,
            "stop",
            ControlScope::Coordinator
        ),
        Err(CollaborationError::Busy)
    );
    db.execute_batch("DROP TRIGGER fail_tool_result;").unwrap();
    let restored = tool(
        &mut owner,
        &harness,
        "main",
        1,
        "lab_revise_task",
        request.clone(),
    );
    assert_eq!(restored["revision"], 2);
    assert_eq!(
        tool(&mut owner, &harness, "main", 1, "lab_revise_task", request),
        restored
    );
    assert_eq!(mutation_feedback(&owner, "task").len(), 1);
    harness.finish("main", ChannelTurnOutcome::Interrupted);
    tick(&mut owner, 3);
    if harness.peer("main").lock().unwrap().turns.len() == 1 {
        owner
            .send(
                "continue-explicitly",
                owner.state().unwrap().version,
                "Continue the authorized project",
            )
            .unwrap();
        tick(&mut owner, 3);
    }
    assert_ne!(peer.lock().unwrap().turns.last().unwrap().0, source_turn);
    let mut next = revise(&owner, "task", requirements);
    next["expected_revision"] = json!(2);
    let receipt = tool(&mut owner, &harness, "main", 1, "lab_revise_task", next);
    assert_eq!(receipt["revision"], 3);
    owner.shutdown().unwrap();
}

#[test]
fn rejected_task_mutation_with_failed_feedback_can_only_retry_the_original_denial() {
    let (fixture, harness, mut owner) = start(ControlMode::Fine);
    pending(&mut owner, "task", "main");
    let request = revise(&owner, "task", requirement());
    let proposal = tool(&mut owner, &harness, "main", 1, "lab_revise_task", request);
    let id = proposal["approval_id"].as_str().unwrap();
    let db = rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_mutation_feedback BEFORE INSERT ON messages WHEN NEW.id LIKE '%-task-mutation-feedback' BEGIN SELECT RAISE(ABORT,'fixture'); END;").unwrap();
    assert_eq!(
        owner.approve("deny", id, false),
        Err(CollaborationError::Storage)
    );
    let pending = owner.state().unwrap().approvals[id].clone();
    assert_eq!(pending.decision, Some(false));
    assert_eq!(pending.payload["response_delivery"], "not_queued");
    let configuration = owner.approval_configuration(&pending).unwrap();
    assert!(configuration.deny_available);
    assert!(configuration.execution_state.is_none());
    assert_eq!(
        owner.approve("late-allow", id, true),
        Err(CollaborationError::InvalidTransition)
    );
    db.execute_batch("DROP TRIGGER fail_mutation_feedback;")
        .unwrap();
    // A refreshed page has a new command identity, but repairs the same denial.
    owner.approve("retry-original-denial", id, false).unwrap();
    owner.approve("retry-original-denial", id, false).unwrap();
    owner.approve("deny", id, false).unwrap();
    let saved = owner.state().unwrap().approvals[id].clone();
    assert_eq!(saved.decision, Some(false));
    assert_eq!(
        saved.payload["human_decisions"].as_array().unwrap().len(),
        1
    );
    assert_eq!(saved.payload["response_delivery"], "queued");
    assert_eq!(mutation_feedback(&owner, "task").len(), 1);
    assert_eq!(
        owner
            .application
            .task(&TaskId::new("task").unwrap())
            .unwrap()
            .task
            .revisions()
            .len(),
        1
    );
    owner.shutdown().unwrap();
}
