//! HTTP regressions over the real project owner and durable stores. Seeding
//! historical facts never starts the scheduler or an external Agent process.

#[path = "budget_routes.rs"]
mod budget_routes;
#[path = "entry_handoff.rs"]
mod entry_handoff;
#[path = "reasoning_http.rs"]
mod reasoning_http;

use super::*;
use prismlab_collaboration::{
    AgentInstance, AgentRuntime, Approval, ChatMessage, ChatTurn, ControlMode, Coordinator,
    LabState, MessageAuthor, MessageDelivery, MessageKind, Question, TurnState,
};

const PROJECT: &str = "/api/v1/projects/test-project";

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

fn configured_instances(state: &mut LabState) {
    for (id, runtime) in [
        ("main", AgentRuntime::Codex),
        ("worker", AgentRuntime::Claude),
    ] {
        state.instances.insert(
            id.into(),
            AgentInstance {
                reasoning_effort: None,
                service_tier: None,
                fast_mode: None,
                ultracode: None,
                reasoning_native_reset: false,
                instance_id: id.into(),
                version: 1,
                label: format!("label-{id}"),
                runtime,
                model: None,
                role_description: None,
                profile: None,
            },
        );
    }
    state.coordinator = Some(Coordinator {
        instance_id: "main".into(),
        session_id: None,
    });
    state.executor_ids = vec!["worker".into()];
}

fn question(id: &str, task: Option<&str>) -> Question {
    Question {
        id: id.into(),
        task_id: task.map(str::to_owned),
        run_id: task.map(|id| format!("run-{id}")),
        instance_id: if task.is_some() { "worker" } else { "main" }.into(),
        question: format!("请确认 {id} 使用的数据。"),
        answer: None,
        answered_by: None,
        ..Question::default()
    }
}

fn chat_message(id: &str, task: Option<&str>, text: &str) -> ChatMessage {
    ChatMessage {
        id: id.into(),
        sequence: 0,
        author: MessageAuthor::Executor,
        instance_id: Some("worker".into()),
        task_id: task.map(str::to_owned),
        run_id: task.map(|id| format!("run-{id}")),
        kind: MessageKind::Text,
        text: text.into(),
        delivery: MessageDelivery::Processed,
        turn_id: None,
        recipient: None,
        source_outbox: None,
        target_run: None,
    }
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
    assert_eq!(
        response["error"]["code"], code,
        "{method} {path}: {response}"
    );
}

#[tokio::test]
async fn user_answers_are_first_wins_and_keep_the_exact_worker_run() {
    let fixture = Fixture::new();
    let mut seed = Application::new(fixture.database(), SeedPolicy);
    seed_run(&mut seed, "ask");
    seed_run(&mut seed, "cancelled");
    seed_command(
        &mut seed,
        "cancelled",
        Command::Cancel {
            reason: "withdrawn".into(),
        },
    );
    drop(seed);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    change_lab(&server, "question-fixture", |state| {
        configured_instances(state);
        for question in [
            question("main-question", None),
            question("worker-question", Some("ask")),
            question("cancelled-question", Some("cancelled")),
        ] {
            state.questions.insert(question.id.clone(), question);
        }
    });
    let initial = request(&server, "GET", PROJECT, Value::Null).await.1;
    assert_eq!(initial["pending_questions"].as_array().unwrap().len(), 2);
    assert_eq!(initial["coordinator_lock_reason"], Value::Null);
    // Open questions stay with the same coordinator: the roster can change.
    assert_eq!(initial["roster_lock_reason"], Value::Null);
    let actions = initial["available_actions"].as_array().unwrap();
    assert!(actions.contains(&json!("edit_executors")));
    assert!(actions.contains(&json!("select_coordinator")));
    let path = format!("{PROJECT}/questions/worker-question/answer");
    assert_error(
        &server,
        "POST",
        &path,
        json!({"command_id":"blank-answer","text":" "}),
        StatusCode::BAD_REQUEST,
        "invalid_request",
    )
    .await;
    let answer = json!({"command_id":"answer-worker","text":"使用已校验的公开数据。"});
    let (status, answered) = request(&server, "POST", &path, answer.clone()).await;
    assert_eq!(status, StatusCode::OK, "{answered}");
    assert_eq!(answered["pending_questions"][0]["id"], "main-question");
    assert_eq!(answered["pending_questions"].as_array().unwrap().len(), 1);
    assert_eq!(request(&server, "POST", &path, answer).await.1, answered);
    let (status, late) = request(
        &server,
        "POST",
        &path,
        json!({"command_id":"late-answer","text":"覆盖为其他数据"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let history = late["question_history"]
        .as_array()
        .unwrap()
        .iter()
        .find(|question| question["id"] == "worker-question")
        .unwrap();
    assert_eq!(history["answer"], "使用已校验的公开数据。");
    assert_eq!(history["answers"][1]["text"], "覆盖为其他数据");
    assert_eq!(history["answers"][1]["effective"], false);
    assert_error(
        &server,
        "POST",
        &path,
        json!({"command_id":"answer-worker","text":"同一命令改变答案"}),
        StatusCode::CONFLICT,
        "idempotency_conflict",
    )
    .await;
    let (status, cancelled_answer) = request(
        &server,
        "POST",
        &format!("{PROJECT}/questions/cancelled-question/answer"),
        json!({"command_id":"answer-cancelled","text":"不能唤醒已取消任务"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let cancelled_history = cancelled_answer["question_history"]
        .as_array()
        .unwrap()
        .iter()
        .find(|question| question["id"] == "cancelled-question")
        .unwrap();
    assert_eq!(cancelled_history["answer"], Value::Null);
    assert_eq!(cancelled_history["answers"][0]["effective"], false);
    let cancelled_record = server
        .state
        .owned
        .lock()
        .unwrap()
        .conversation
        .message("answer-cancelled")
        .unwrap();
    assert_eq!(cancelled_record.recipient, None);
    assert_eq!(cancelled_record.kind, MessageKind::Status);
    assert_eq!(cancelled_record.delivery, MessageDelivery::Processed);
    assert_error(
        &server,
        "POST",
        &format!("{PROJECT}/questions/missing/answer"),
        json!({"command_id":"answer-missing","text":"answer"}),
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;
    assert_error(
        &server,
        "POST",
        &format!("{PROJECT}/questions/main-question/answer"),
        json!({"command_id":"spoof-answer","text":"answer","answered_by":"coordinator"}),
        StatusCode::BAD_REQUEST,
        "invalid_request",
    )
    .await;
    let (status, _) = request(
        &server,
        "POST",
        &format!("{PROJECT}/questions/main-question/answer"),
        json!({"command_id":"answer-main","text":"先检查来源。"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    {
        let owner = server.state.owned.lock().unwrap();
        let state = owner.state().unwrap();
        assert_eq!(
            state.questions["worker-question"].answered_by.as_deref(),
            Some("user")
        );
        assert_eq!(
            state.questions["worker-question"].answer.as_deref(),
            Some("使用已校验的公开数据。")
        );
        let answer = owner.conversation.message("answer-worker").unwrap();
        assert_eq!(answer.recipient.as_deref(), Some("worker"));
        assert_eq!(answer.target_run.as_deref(), Some("run-ask"));
        assert_eq!(answer.delivery, MessageDelivery::Queued);
        assert_eq!(
            owner
                .conversation
                .message("answer-main")
                .unwrap()
                .target_run,
            None
        );
        assert!(owner.pending_questions().unwrap().is_empty());
    }
    let (status, page) = request(
        &server,
        "GET",
        &format!("{PROJECT}/tasks/ask/messages?limit=1"),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(page["items"][0]["id"], "answer-worker");
    assert_eq!(page["items"][0]["task_id"], "ask");
    assert_eq!(page["items"][0]["run_id"], "run-ask");
    assert!(
        page["next_after"].is_string(),
        "the independent coordinator copy has its own message"
    );
    let (_, messages) = request(
        &server,
        "GET",
        &format!("{PROJECT}/tasks/ask/messages?limit=256"),
        Value::Null,
    )
    .await;
    assert!(
        messages["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["recipient"] == "coordinator"
                && message["delivery_applicable"] == true)
    );
    assert!(
        !messages["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|message| message["recipient"] == "main"),
        "the task's bound coordinator is not replaced by the latest project selection"
    );
    drop(server);
    let reopened = LocalServer::bind(fixture.config()).await.unwrap();
    assert_eq!(
        request(&reopened, "GET", PROJECT, Value::Null).await.1["pending_questions"],
        json!([])
    );
}

fn dispatch_approval(id: &str, task: &str) -> Approval {
    Approval {
        id: id.into(),
        task_id: Some(task.into()),
        instance_id: "worker".into(),
        kind: "dispatch".into(),
        summary: format!("Approve {task}"),
        payload: json!({"task":task,"run":format!("run-{task}"),"grant":format!("grant-{task}"),"instance":"worker","coordinator":"main","requirements":requirements(task),"call":id}),
        decision: None,
    }
}

#[tokio::test]
async fn denied_task_remains_retryable_on_a_new_page_until_its_original_notification_is_queued() {
    let fixture = Fixture::new();
    let mut seed = Application::new(fixture.database(), SeedPolicy);
    seed_command(
        &mut seed,
        "denied-task",
        Command::Create {
            coordinator: Some("main".into()),
            requirements: serde_json::from_value(requirements("denied-task")).unwrap(),
        },
    );
    drop(seed);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    change_lab(&server, "denial-fixture", |state| {
        configured_instances(state);
        state.mode = ControlMode::Fine;
        state.approvals.insert(
            "denied-proposal".into(),
            dispatch_approval("denied-proposal", "denied-task"),
        );
    });
    let path = format!("{PROJECT}/approvals/denied-proposal");
    let db = rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_denial BEFORE INSERT ON messages WHEN NEW.id='deny-command-decision' BEGIN SELECT RAISE(ABORT,'notification failure'); END;").unwrap();
    let (status, _) = request(
        &server,
        "POST",
        &path,
        json!({"command_id":"deny-command","decision":"deny"}),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let (status, snapshot) = request(&server, "GET", PROJECT, Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{snapshot}");
    let pending = &snapshot["pending_approvals"][0];
    assert_eq!(pending["id"], "denied-proposal");
    assert_eq!(pending["recorded_decision"], "deny");
    assert_eq!(pending["allow_available"], false);
    assert_eq!(pending["deny_available"], true);
    assert_eq!(
        pending["requirements"]["fine_rules"],
        json!({"mode":"all_ask"})
    );
    assert_error(
        &server,
        "POST",
        &path,
        json!({"command_id":"late-allow","decision":"allow"}),
        StatusCode::CONFLICT,
        "invalid_transition",
    )
    .await;
    db.execute_batch("DROP TRIGGER fail_denial;").unwrap();
    for command in ["retry-new-page", "retry-new-page", "deny-command"] {
        let (status, saved) = request(
            &server,
            "POST",
            &path,
            json!({"command_id":command,"decision":"deny"}),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{saved}");
        assert_eq!(saved["pending_approvals"], json!([]));
    }
    let owner = server.state.owned.lock().unwrap();
    assert!(
        owner
            .application
            .task(&TaskId::new("denied-task").unwrap())
            .unwrap()
            .task
            .authorizations()
            .is_empty()
    );
    let messages = owner
        .conversation
        .messages(None, Some("denied-task"), 256)
        .unwrap()
        .items;
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].id, "deny-command-decision");
    assert_eq!(messages[0].recipient.as_deref(), Some("main"));
}

#[tokio::test]
async fn revision_approval_is_actionable_and_authorizes_only_the_named_run() {
    let fixture = Fixture::new();
    let mut seed = Application::new(fixture.database(), SeedPolicy);
    seed_run(&mut seed, "revision-approval");
    seed_command(
        &mut seed,
        "revision-approval",
        Command::Revise {
            revision: 1,
            requirements: Requirements {
                goal: "r2".into(),
                work_scope: "scope".into(),
                deliverables: vec!["d".into()],
                acceptance_criteria: vec!["c".into()],
                fine_rules: None,
            },
            reason: "Change method".into(),
        },
    );
    let version = seed
        .task(&TaskId::new("revision-approval").unwrap())
        .unwrap()
        .version;
    drop(seed);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    change_lab(&server, "revision-approval-fixture", |state| {
        configured_instances(state);
        let mut coordinator = state.instances["main"].clone();
        coordinator.instance_id = "coordinator".into();
        coordinator.label = "label-coordinator".into();
        state.instances.insert("coordinator".into(), coordinator);
        state.coordinator.as_mut().unwrap().instance_id = "coordinator".into();
        state.authorization.native_config = true;
        state.authorization.model_calls = true;
        state.authorization.max_turns = 5;
        state.approvals.insert("revision-approval".into(),Approval {
            id:"revision-approval".into(),task_id:Some("revision-approval".into()),instance_id:"worker".into(),
            kind:"revision".into(),summary:"Approve r2 for existing run".into(),decision:None,
            payload:json!({"request":{"task_id":"revision-approval","expected_version":version,"revision":2,"run_id":"run-revision-approval","reason":"Change method"},"coordinator":"coordinator","call":"approved-revision"}),
        });
    });
    let snapshot = request(&server, "GET", PROJECT, Value::Null).await.1;
    assert_eq!(
        snapshot["pending_approvals"][0]["allow_available"], true,
        "{snapshot}"
    );
    let (status, approved) = request(
        &server,
        "POST",
        &format!("{PROJECT}/approvals/revision-approval"),
        json!({"command_id":"allow-revision","decision":"allow"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{approved}");
    assert_eq!(approved["pending_approvals"], json!([]));
    let detail = request(
        &server,
        "GET",
        &format!("{PROJECT}/task-records/revision-approval"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(detail["runs"][0]["authorized_revisions"], json!([1, 2]));
    assert_eq!(
        detail["runs"][0]["pending_revision_authorizations"],
        json!([2])
    );
    assert_eq!(detail["runs"][0]["adopted_revisions"], json!([]));
    assert_eq!(detail["runs"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn dispatch_approval_routes_record_allow_deny_and_reconciliation_actions() {
    let fixture = Fixture::new();
    let mut seed = Application::new(fixture.database(), SeedPolicy);
    for id in ["allowed", "denied"] {
        seed_command(
            &mut seed,
            id,
            Command::Create {
                coordinator: Some("main".into()),
                requirements: serde_json::from_value(requirements(id)).unwrap(),
            },
        );
    }
    drop(seed);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    change_lab(&server, "approval-fixture", |state| {
        configured_instances(state);
        state.mode = ControlMode::Fine;
        state.authorization.native_config = true;
        state.authorization.model_calls = true;
        state.authorization.max_turns = 4;
        for approval in [
            dispatch_approval("allow-task", "allowed"),
            dispatch_approval("deny-task", "denied"),
        ] {
            state.approvals.insert(approval.id.clone(), approval);
        }
        for (id, payload, decision) in [
            (
                "uncertain",
                json!({"response_delivery":"reconcile","allow_available":true}),
                Some(true),
            ),
            (
                "retryable",
                json!({"response_delivery":"not_queued","allow_available":true}),
                Some(false),
            ),
            ("deny-only", json!({"allow_available":false}), None),
            ("resolved", json!({"resolved":true}), None),
            ("invalidated", json!({"invalidated":true}), None),
        ] {
            state.approvals.insert(
                id.into(),
                Approval {
                    id: id.into(),
                    task_id: None,
                    instance_id: "main".into(),
                    kind: "native_permission".into(),
                    summary: format!("Permission {id}"),
                    payload,
                    decision,
                },
            );
        }
    });
    let snapshot = request(&server, "GET", PROJECT, Value::Null).await.1;
    let approvals = snapshot["pending_approvals"].as_array().unwrap();
    assert_eq!(approvals.len(), 5);
    let approval = |id: &str| approvals.iter().find(|a| a["id"] == id).unwrap();
    assert_eq!(approval("allow-task")["allow_available"], true);
    assert_eq!(approval("retryable")["allow_available"], true);
    assert_eq!(approval("deny-only")["allow_available"], false);
    assert_eq!(approval("uncertain")["allow_available"], false);
    assert!(
        approval("uncertain")["summary"]
            .as_str()
            .unwrap()
            .contains("待核对")
    );
    let allow_path = format!("{PROJECT}/approvals/allow-task");
    assert_error(
        &server,
        "POST",
        &allow_path,
        json!({"command_id":"invalid-decision","decision":"always"}),
        StatusCode::BAD_REQUEST,
        "invalid_request",
    )
    .await;
    assert_error(
        &server,
        "POST",
        &format!("{PROJECT}/approvals/unknown"),
        json!({"command_id":"unknown-approval","decision":"deny"}),
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;
    assert_error(
        &server,
        "POST",
        &format!("{PROJECT}/approvals/uncertain"),
        json!({"command_id":"uncertain-approval","decision":"deny"}),
        StatusCode::CONFLICT,
        "invalid_transition",
    )
    .await;
    let allow = json!({"command_id":"user-allow","decision":"allow"});
    let (status, allowed) = request(&server, "POST", &allow_path, allow.clone()).await;
    assert_eq!(status, StatusCode::OK, "{allowed}");
    assert_eq!(
        request(&server, "POST", &allow_path, allow).await.1,
        allowed
    );
    assert_error(
        &server,
        "POST",
        &allow_path,
        json!({"command_id":"late-deny","decision":"deny"}),
        StatusCode::CONFLICT,
        "invalid_transition",
    )
    .await;
    let deny_path = format!("{PROJECT}/approvals/deny-task");
    let deny = json!({"command_id":"user-deny","decision":"deny"});
    let (status, denied) = request(&server, "POST", &deny_path, deny.clone()).await;
    assert_eq!(status, StatusCode::OK, "{denied}");
    assert_eq!(request(&server, "POST", &deny_path, deny).await.1, denied);
    let allowed_task = request(
        &server,
        "GET",
        &format!("{PROJECT}/task-records/allowed"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(allowed_task["status"], "pending_execution");
    assert_eq!(allowed_task["runs"][0]["started"], false);
    assert_eq!(allowed_task["runs"][0]["delivered"], false);
    let denied_task = request(&server, "GET", "/api/v1/tasks/denied", Value::Null)
        .await
        .1;
    assert_eq!(denied_task["status"], "awaiting_authorization");
    assert_eq!(denied_task["runs"], json!([]));
    let messages = request(
        &server,
        "GET",
        &format!("{PROJECT}/tasks/denied/messages"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(messages["items"].as_array().unwrap().len(), 1);
    assert!(
        messages["items"][0]["text"]
            .as_str()
            .unwrap()
            .contains("用户拒绝")
    );
    assert_eq!(messages["items"][0]["delivery"], "queued");
    assert!(!fixture.root.join("private/native").exists());
}

fn seed_native_session(
    app: &mut Application<SeedPolicy>,
    fixture: &Fixture,
    id: &str,
    instance: &str,
    confirmed: bool,
) {
    let private_state_dir = fixture.root.join(format!("private/{id}"));
    seed_session_command(
        app,
        id,
        SessionCommand::Prepare(SessionIntent {
            project: "test-project".into(),
            instance: instance.into(),
            runtime: "codex".into(),
            runtime_version: "synthetic-http-test".into(),
            private_state_dir: private_state_dir.clone(),
            creation_attempt: "create".into(),
            run_binding: None,
        }),
        true,
    );
    seed_session_command(app, id, SessionCommand::BeginCreation, true);
    if confirmed {
        seed_session_command(
            app,
            id,
            SessionCommand::ConfirmCreated(SessionReceipt {
                identity: SessionIdentity {
                    project: "test-project".into(),
                    session: id.into(),
                    instance: instance.into(),
                    runtime: "codex".into(),
                    private_state_dir,
                    native_session_id: format!("private-native-{id}"),
                },
                attempt: "create".into(),
                runtime_version: "synthetic-http-test".into(),
            }),
            false,
        );
    }
}

#[tokio::test]
async fn recovery_http_requires_explicit_checks_and_preserves_old_input_uncertainty() {
    let fixture = Fixture::new();
    let mut seed = Application::new(fixture.database(), SeedPolicy);
    seed_native_session(&mut seed, &fixture, "original", "main", true);
    seed_native_session(&mut seed, &fixture, "different", "worker", true);
    seed_native_session(&mut seed, &fixture, "unconfirmed", "main", false);
    drop(seed);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    change_lab(&server, "recovery-fixture", |state| {
        configured_instances(state);
        state.coordinator.as_mut().unwrap().session_id = Some("original".into());
    });
    {
        let mut owner = server.state.owned.lock().unwrap();
        let mut message = chat_message("uncertain-input", None, "核对之前执行的工作");
        message.author = MessageAuthor::User;
        message.instance_id = None;
        message.recipient = Some("main".into());
        message.delivery = MessageDelivery::Queued;
        owner.conversation.append(message).unwrap();
        owner
            .conversation
            .begin_turn(&ChatTurn {
                id: "uncertain-turn".into(),
                instance_id: "main".into(),
                session_id: "original".into(),
                attempt_id: "create".into(),
                role: MessageAuthor::Coordinator,
                task_id: None,
                run_id: None,
                revision: None,
                messages: vec!["uncertain-input".into()],
                redelivered: vec![],
                state: TurnState::Writing,
                native_turn_id: None,
                summary_only: false,
                last_activity_at_ms: None,
                context: None,
                continuation_of: None,
                auto_continued_by: None,
            })
            .unwrap();
        owner
            .conversation
            .update_turn("uncertain-turn", TurnState::Reconcile, None)
            .unwrap();
    }
    let initial = request(&server, "GET", PROJECT, Value::Null).await.1;
    assert_eq!(initial["status"], "needs_attention");
    assert_eq!(initial["recovery"]["available"], true);
    assert!(
        initial["available_actions"]
            .as_array()
            .unwrap()
            .contains(&json!("recover"))
    );
    let recover = |command: &str, version: &Value, session: &str| json!({"command_id":command,"expected_version":version,"session_id":session,"confirm_process_stopped":true,"acknowledge_uncertain_effects":true});
    let path = format!("{PROJECT}/recovery");
    let mut incomplete = recover("unchecked", &initial["version"], "original");
    incomplete["acknowledge_uncertain_effects"] = json!(false);
    assert_error(
        &server,
        "POST",
        &path,
        incomplete,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    )
    .await;
    let (status, authorized) = request(&server, "POST", &format!("{PROJECT}/authorize"), json!({"command_id":"recovery-authorization","expected_version":initial["version"],"allow_native_config":true,"allow_model_calls":true,"max_turns":2})).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        authorized["available_actions"]
            .as_array()
            .unwrap()
            .contains(&json!("recover"))
    );
    assert_error(
        &server,
        "POST",
        &path,
        recover("wrong-session", &authorized["version"], "different"),
        StatusCode::CONFLICT,
        "invalid_transition",
    )
    .await;
    assert_error(
        &server,
        "POST",
        &path,
        recover("stale-recovery", &initial["version"], "original"),
        StatusCode::CONFLICT,
        "version_conflict",
    )
    .await;
    let command = recover("confirmed-recovery", &authorized["version"], "original");
    let (status, recovered) = request(&server, "POST", &path, command.clone()).await;
    assert_eq!(status, StatusCode::OK, "{recovered}");
    assert_eq!(recovered["coordinator"]["session_id"], "original");
    assert_eq!(recovered["recovery"], Value::Null);
    assert_eq!(recovered["authorization"]["used_turns"], 0);
    assert_eq!(request(&server, "POST", &path, command).await.1, recovered);
    {
        let owner = server.state.owned.lock().unwrap();
        let session = owner.application.session("original").unwrap();
        assert_eq!(session.current_attempt().state, SessionAttemptState::Closed);
        assert_eq!(
            session.native_session_id.as_deref(),
            Some("private-native-original")
        );
        assert_eq!(
            owner
                .application
                .session("different")
                .unwrap()
                .current_attempt()
                .state,
            SessionAttemptState::Active
        );
        assert_eq!(
            owner.conversation.turn("uncertain-turn").unwrap().state,
            TurnState::Abandoned
        );
        assert_eq!(
            owner
                .conversation
                .message("uncertain-input")
                .unwrap()
                .delivery,
            MessageDelivery::Reconcile
        );
        let handoff = owner
            .conversation
            .message("confirmed-recovery-handoff")
            .unwrap();
        assert_eq!(handoff.delivery, MessageDelivery::Processed);
        assert!(handoff.text.contains("已恢复原会话"));
    }
    let messages = request(&server, "GET", &format!("{PROJECT}/messages"), Value::Null)
        .await
        .1;
    assert_eq!(messages["items"].as_array().unwrap().len(), 2);
    assert_eq!(messages["items"][0]["delivery"], "reconcile");
    change_lab(&server, "unconfirmed-selection", |state| {
        state.coordinator.as_mut().unwrap().session_id = Some("unconfirmed".into());
    });
    let unconfirmed = request(&server, "GET", PROJECT, Value::Null).await.1;
    assert_eq!(unconfirmed["recovery"]["available"], false);
    assert_error(
        &server,
        "POST",
        &path,
        recover(
            "unconfirmed-recovery",
            &unconfirmed["version"],
            "unconfirmed",
        ),
        StatusCode::CONFLICT,
        "invalid_transition",
    )
    .await;
    assert!(!fixture.root.join("private/native").exists());
}

#[tokio::test]
async fn worker_cards_and_task_message_pages_preserve_run_facts_and_filtering() {
    let fixture = Fixture::new();
    let mut seed = Application::new(fixture.database(), SeedPolicy);
    seed_completed(&mut seed, "done");
    seed_run(&mut seed, "running");
    seed_fact(&mut seed, "running", FactKind::Delivery);
    seed_fact(&mut seed, "running", FactKind::Started);
    for (id, exit) in [("failed", Exit::Failed), ("interrupted", Exit::Interrupted)] {
        seed_run(&mut seed, id);
        seed_fact(&mut seed, id, FactKind::Exited(exit));
    }
    drop(seed);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    create_task(&server, "unassigned", "not yet assigned").await;
    change_lab(&server, "card-fixture", |state| {
        configured_instances(state);
        state
            .questions
            .insert("pending".into(), question("pending", Some("running")));
        let mut answered = question("answered", Some("done"));
        answered.answer = Some("already answered".into());
        state.questions.insert(answered.id.clone(), answered);
    });
    let (status, cards) = request(&server, "GET", &format!("{PROJECT}/tasks"), Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let cards = cards["items"].as_array().unwrap();
    assert_eq!(cards.len(), 5);
    let card = |id: &str| cards.iter().find(|item| item["task_id"] == id).unwrap();
    assert_eq!(card("unassigned")["label"], "未分派");
    assert_eq!(card("unassigned")["run_id"], Value::Null);
    assert_eq!(card("unassigned")["artifacts"], json!([]));
    assert_eq!(card("running")["label"], "label-worker");
    assert_eq!(card("running")["status"], "running");
    assert_eq!(card("running")["delivered"], true);
    assert_eq!(card("running")["started"], true);
    assert_eq!(
        card("running")["pending_question"],
        "请确认 pending 使用的数据。"
    );
    assert_eq!(card("done")["status"], "completed");
    assert_eq!(card("done")["exit"], "succeeded");
    assert_eq!(card("done")["submitted"], true);
    assert_eq!(card("done")["summary"], "result");
    assert_eq!(card("done")["artifacts"], json!(["results/data.csv"]));
    assert_eq!(card("done")["checks"], json!(["checked"]));
    assert_eq!(card("done")["pending_question"], Value::Null);
    assert_eq!(card("failed")["exit"], "failed");
    assert_eq!(card("interrupted")["exit"], "interrupted");
    assert_eq!(card("failed")["turn_state"], Value::Null);
    {
        let mut owner = server.state.owned.lock().unwrap();
        for message in [
            chat_message("running-1", Some("running"), "first run message"),
            chat_message("done-1", Some("done"), "other task message"),
            chat_message(
                "running-2",
                Some("running"),
                r#"{"lab_dispatch":"ordinary text only"}"#,
            ),
            chat_message("main-1", None, "main conversation only"),
            chat_message("running-3", Some("running"), "last run message"),
        ] {
            owner.conversation.append(message).unwrap();
        }
    }
    let path = format!("{PROJECT}/tasks/running/messages");
    let first = request(&server, "GET", &format!("{path}?limit=2"), Value::Null)
        .await
        .1;
    assert_eq!(first["items"][0]["id"], "running-1");
    assert_eq!(first["items"][1]["id"], "running-2");
    assert_eq!(first["items"][1]["display_text"], Value::Null);
    assert_eq!(first["next_after"], "3");
    let last = request(
        &server,
        "GET",
        &format!("{path}?limit=2&after=3"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(last["items"].as_array().unwrap().len(), 1);
    assert_eq!(last["items"][0]["id"], "running-3");
    assert_eq!(last["items"][0]["run_id"], "run-running");
    assert_eq!(last["next_after"], Value::Null);
    let all = request(
        &server,
        "GET",
        &format!("{PROJECT}/messages?limit=2&after=2"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(all["items"][0]["id"], "running-2");
    assert_eq!(all["items"][1]["id"], "main-1");
    assert_eq!(all["next_after"], "4");
    for query in [
        "limit=0",
        "limit=257",
        "after=01",
        "after=-1",
        "after=18446744073709551615",
        "limit=2&role=user",
    ] {
        assert_error(
            &server,
            "GET",
            &format!("{path}?{query}"),
            Value::Null,
            StatusCode::BAD_REQUEST,
            "invalid_request",
        )
        .await;
    }
    // The card carries its Run's latest turn state, told apart from the Task.
    {
        let mut owner = server.state.owned.lock().unwrap();
        let mut input = chat_message("failed-input", Some("failed"), "assignment");
        input.recipient = Some("worker".into());
        input.target_run = Some("run-failed".into());
        input.delivery = MessageDelivery::Queued;
        owner.conversation.append(input).unwrap();
        owner
            .conversation
            .begin_turn(&ChatTurn {
                id: "turn-failed".into(),
                instance_id: "worker".into(),
                session_id: "session-failed".into(),
                attempt_id: "attempt-failed".into(),
                role: MessageAuthor::Executor,
                task_id: Some("failed".into()),
                run_id: Some("run-failed".into()),
                revision: Some(1),
                messages: vec!["failed-input".into()],
                redelivered: vec![],
                state: TurnState::Writing,
                native_turn_id: None,
                summary_only: false,
                last_activity_at_ms: None,
                context: None,
                continuation_of: None,
                auto_continued_by: None,
            })
            .unwrap();
        owner
            .conversation
            .update_turn("turn-failed", TurnState::Failed, None)
            .unwrap();
    }
    let cards = request(&server, "GET", &format!("{PROJECT}/tasks"), Value::Null)
        .await
        .1;
    let failed = cards["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["task_id"] == "failed")
        .unwrap()
        .clone();
    assert_eq!(failed["turn_state"], "failed");
}

#[tokio::test]
async fn project_catalog_opening_checks_paths_ownership_and_registered_identity() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    for (workspace, status, code) in [
        (
            PathBuf::from("relative"),
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
        (
            fixture.root.join("absent"),
            StatusCode::UNPROCESSABLE_ENTITY,
            "workspace_not_found",
        ),
        (
            fixture.root.join("web/app.js"),
            StatusCode::UNPROCESSABLE_ENTITY,
            "workspace_not_directory",
        ),
        (
            fixture.root.clone(),
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
    ] {
        assert_error(
            &server,
            "POST",
            "/api/v1/projects",
            json!({"command_id":"bad-path","workspace":workspace,"name":"Invalid"}),
            status,
            code,
        )
        .await;
    }
    assert_error(
        &server,
        "POST",
        "/api/v1/projects/missing/open",
        json!({"command_id":"open-missing"}),
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;
    assert_error(
        &server,
        "POST",
        &format!("{PROJECT}/open"),
        json!({"command_id":" "}),
        StatusCode::BAD_REQUEST,
        "invalid_request",
    )
    .await;
    let directory = fixture.root.join("another-project");
    fs::create_dir(&directory).unwrap();
    let (status, registered) = request(
        &server,
        "POST",
        "/api/v1/projects",
        json!({"command_id":"register-closed","workspace":directory,"name":"Closed project"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let id = registered["project_id"].as_str().unwrap();
    let path = format!("/api/v1/projects/{id}");
    assert_eq!(registered["status"], "closed");
    let listed = request(&server, "GET", "/api/v1/projects", Value::Null)
        .await
        .1;
    assert_eq!(
        listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["project_id"] == id)
            .unwrap()["open"],
        false
    );
    assert_error(
        &server,
        "POST",
        "/api/v1/projects",
        json!({"command_id":"register-closed","workspace":directory,"name":"Changed request"}),
        StatusCode::CONFLICT,
        "idempotency_conflict",
    )
    .await;
    let competing = WorkspaceLease::acquire(
        &directory,
        &fixture.root.join("project-registry").join(id),
        ProjectId::new(id).unwrap(),
    )
    .unwrap();
    assert_error(
        &server,
        "POST",
        &format!("{path}/open"),
        json!({"command_id":"open-locked"}),
        StatusCode::CONFLICT,
        "invalid_transition",
    )
    .await;
    drop(competing);
    let (status, opened) = request(
        &server,
        "POST",
        &format!("{path}/open"),
        json!({"command_id":"open-unlocked"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{opened}");
    assert_eq!(opened["project_id"], id);
    assert_eq!(opened["status"], "idle");
    assert_eq!(
        request(
            &server,
            "POST",
            &format!("{path}/open"),
            json!({"command_id":"open-again"})
        )
        .await
        .1,
        opened
    );
    assert_error(
        &server,
        "GET",
        "/api/v1/projects/%FF/task-records",
        Value::Null,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    )
    .await;
    assert_error(
        &server,
        "GET",
        "/api/v1/projects/missing/task-records",
        Value::Null,
        StatusCode::CONFLICT,
        "invalid_transition",
    )
    .await;
}

#[tokio::test]
async fn native_profile_save_replays_the_original_command_once() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let instance_path = format!("{PROJECT}/instances/main");
    let (status, created) = request(
        &server,
        "PUT",
        &instance_path,
        json!({"command_id":"put-main","expected_version":"0","label":"Main","runtime":"codex","model":null}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let before = request(&server, "GET", PROJECT, Value::Null).await.1;
    let profile = format!("{instance_path}/profile");
    let (status, initial_profile) = request(&server, "GET", &profile, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let auto_configured = initial_profile["executable"]["availability"] == "available"
        && initial_profile["suggested_source"].is_object();
    assert_eq!(initial_profile["configured"], auto_configured);
    assert!(matches!(
        initial_profile["executable"]["availability"].as_str(),
        Some("available" | "missing" | "unsupported" | "needs_check")
    ));
    assert_eq!(
        request(&server, "GET", PROJECT, Value::Null).await.1["version"],
        before["version"]
    );
    let body = json!({
        "command_id":"save-profile",
        "expected_version":created["version"],
        "selection":{"runtime":"codex","source":{"kind":"environment_only"}},
        "consent":{"copy_configuration":false,"copy_file_credentials":false}
    });
    let (status, saved) = request(&server, "PUT", &profile, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["version"], "2");
    let (status, replayed) = request(&server, "PUT", &profile, body).await;
    assert_eq!(status, StatusCode::OK, "{replayed}");
    assert_eq!(replayed, saved);

    let after = request(&server, "GET", PROJECT, Value::Null).await.1;
    assert_eq!(
        after["version"].as_str().unwrap().parse::<u64>().unwrap(),
        before["version"].as_str().unwrap().parse::<u64>().unwrap() + 1
    );
    assert_eq!(after["authorization"]["used_turns"], 0);
    let saved_profile = request(&server, "GET", &profile, Value::Null).await.1;
    assert_eq!(saved_profile["configured"], true);
    // Confirming a source does not change file discovery or prove login readiness.
    assert_eq!(saved_profile["executable"], initial_profile["executable"]);
    assert_eq!(
        saved_profile["selection"],
        json!({"runtime":"codex","source":{"kind":"environment_only"}})
    );
    assert_eq!(
        request(&server, "GET", "/api/v1/sessions", Value::Null)
            .await
            .1["items"],
        json!([])
    );
    assert!(!fixture.root.join("private/native").exists());
}

#[tokio::test]
async fn native_profile_save_rejects_changed_commands_and_stale_versions() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let instance_path = format!("{PROJECT}/instances/main");
    let (status, created) = request(
        &server,
        "PUT",
        &instance_path,
        json!({"command_id":"put-main","expected_version":"0","label":"Main","runtime":"codex","model":null}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let profile = format!("{instance_path}/profile");
    let body = json!({
        "command_id":"save-direct-profile",
        "expected_version":created["version"],
        "selection":{"runtime":"codex","source":{"kind":"direct_local"}},
        "consent":{"copy_configuration":false,"copy_file_credentials":false}
    });
    let (status, saved) = request(&server, "PUT", &profile, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let snapshot = request(&server, "GET", PROJECT, Value::Null).await.1;

    for (pointer, value) in [
        ("/selection/source/kind", json!("private_login")),
        ("/consent/copy_configuration", json!(true)),
        ("/consent/copy_file_credentials", json!(true)),
        ("/expected_version", saved["version"].clone()),
    ] {
        let mut changed = body.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        assert_error(
            &server,
            "PUT",
            &profile,
            changed,
            StatusCode::CONFLICT,
            "idempotency_conflict",
        )
        .await;
    }
    // Matching profile content alone does not prove the new command ran.
    for (command, kind) in [
        ("stale-same-profile", "direct_local"),
        ("stale-other-profile", "environment_only"),
    ] {
        let mut stale = body.clone();
        stale["command_id"] = json!(command);
        stale["selection"]["source"]["kind"] = json!(kind);
        assert_error(
            &server,
            "PUT",
            &profile,
            stale,
            StatusCode::CONFLICT,
            "version_conflict",
        )
        .await;
    }
    let (status, replayed) = request(&server, "PUT", &profile, body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{replayed}");
    assert_eq!(replayed, saved);
    assert_eq!(
        request(&server, "GET", PROJECT, Value::Null).await.1,
        snapshot
    );
    let selected = request(&server, "GET", &profile, Value::Null).await.1;
    assert_eq!(selected["selection"], body["selection"]);
    assert_eq!(selected["consent"], body["consent"]);
    assert!(!fixture.root.join("private/native").exists());
}

#[tokio::test]
async fn native_profile_save_replay_preserves_later_edits_after_reopen() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let instance_path = format!("{PROJECT}/instances/main");
    let (status, created) = request(
        &server,
        "PUT",
        &instance_path,
        json!({"command_id":"put-main","expected_version":"0","label":"Main","runtime":"codex","model":null}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let source_root = fixture.root.join("synthetic-native");
    fs::create_dir(&source_root).unwrap();
    fs::write(source_root.join("config.toml"), "model = 'synthetic'\n").unwrap();
    fs::write(source_root.join("auth.json"), "{\"synthetic\":true}").unwrap();
    let profile = format!("{instance_path}/profile");
    let original = json!({
        "command_id":"save-copy-profile",
        "expected_version":created["version"],
        "selection":{"runtime":"codex","source":{"kind":"copy_local","source_root":source_root,"global_config_file":null,"include_tools":false,"copy_file_credentials":true}},
        "consent":{"copy_configuration":true,"copy_file_credentials":true}
    });
    let (status, saved) = request(&server, "PUT", &profile, original.clone()).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    let (status, edited) = request(
        &server,
        "PUT",
        &instance_path,
        json!({"command_id":"edit-main","expected_version":saved["version"],"label":"Renamed","runtime":"codex","model":"later-model"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    let latest_body = json!({
        "command_id":"save-later-profile",
        "expected_version":edited["version"],
        "selection":{"runtime":"codex","source":{"kind":"environment_only"}},
        "consent":{"copy_configuration":false,"copy_file_credentials":false}
    });
    let (status, latest) = request(&server, "PUT", &profile, latest_body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{latest}");
    assert_eq!(latest["version"], "4");
    drop(server);

    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let snapshot = request(&server, "GET", PROJECT, Value::Null).await.1;
    let (status, replayed) = request(&server, "PUT", &profile, original).await;
    assert_eq!(status, StatusCode::OK, "{replayed}");
    assert_eq!(replayed, latest);
    assert_eq!(replayed["label"], "Renamed");
    assert_eq!(replayed["model"], "later-model");
    assert_eq!(
        request(&server, "GET", PROJECT, Value::Null).await.1,
        snapshot
    );
    let selected = request(&server, "GET", &profile, Value::Null).await.1;
    assert_eq!(selected["selection"], latest_body["selection"]);
    assert_eq!(selected["consent"], latest_body["consent"]);
    let state = server.state.owned.lock().unwrap().state().unwrap();
    assert_eq!(state.instance_versions["main"].len(), 4);
    assert_eq!(
        request(&server, "GET", "/api/v1/sessions", Value::Null)
            .await
            .1["items"],
        json!([])
    );
    assert!(!fixture.root.join("private/native").exists());
}

#[tokio::test]
async fn configuration_routes_reject_stale_extra_and_mismatched_profile_inputs() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let instance_path = format!("{PROJECT}/instances/main");
    let instance = json!({"command_id":"put-main","expected_version":"0","label":"Main","runtime":"codex","model":null});
    let (status, saved) = request(&server, "PUT", &instance_path, instance.clone()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(saved["version"], "1");
    for (field, value) in [
        ("expected_version", json!(0)),
        ("expected_version", json!("01")),
        ("runtime", json!("other")),
        ("label", json!(" ")),
        ("model", json!("")),
        ("role", json!("coordinator")),
    ] {
        let mut invalid = instance.clone();
        invalid["command_id"] = json!(format!("invalid-{field}"));
        invalid[field] = value;
        assert_error(
            &server,
            "PUT",
            &instance_path,
            invalid,
            StatusCode::BAD_REQUEST,
            "invalid_request",
        )
        .await;
    }
    assert_error(&server, "PUT", &instance_path, json!({"command_id":"stale-instance","expected_version":"0","label":"stale","runtime":"codex","model":null}), StatusCode::CONFLICT, "version_conflict").await;
    let snapshot = request(&server, "GET", PROJECT, Value::Null).await.1;
    for (id, executors, status, code) in [
        ("missing", json!([]), StatusCode::NOT_FOUND, "not_found"),
        (
            "main",
            json!(["missing"]),
            StatusCode::NOT_FOUND,
            "not_found",
        ),
        (
            "main",
            json!(["main", "main"]),
            StatusCode::BAD_REQUEST,
            "invalid_request",
        ),
    ] {
        assert_error(&server, "POST", &format!("{PROJECT}/coordinator"), json!({"command_id":"invalid-selection","expected_version":snapshot["version"],"instance_id":id,"executor_ids":executors,"mode":"automatic"}), status, code).await;
    }
    for max_turns in [10001] {
        assert_error(&server, "POST", &format!("{PROJECT}/authorize"), json!({"command_id":"invalid-budget","expected_version":snapshot["version"],"allow_native_config":true,"allow_model_calls":true,"max_turns":max_turns}), StatusCode::BAD_REQUEST, "invalid_request").await;
    }
    assert_error(&server, "POST", &format!("{PROJECT}/control"), json!({"command_id":"invalid-control","expected_version":snapshot["version"],"action":"kill-all"}), StatusCode::BAD_REQUEST, "invalid_request").await;
    let profile = format!("{instance_path}/profile");
    let (status, initial_profile) = request(&server, "GET", &profile, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let auto_configured = initial_profile["executable"]["availability"] == "available"
        && initial_profile["suggested_source"].is_object();
    assert_eq!(initial_profile["configured"], auto_configured);
    assert_error(
        &server,
        "GET",
        &format!("{PROJECT}/instances/missing/profile"),
        Value::Null,
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;
    assert_error(
        &server,
        "POST",
        &format!("{profile}/preview"),
        json!({"selection":{"runtime":"claude","source":{"kind":"environment_only"}}}),
        StatusCode::BAD_REQUEST,
        "invalid_request",
    )
    .await;
    assert_error(&server, "PUT", &profile, json!({"command_id":"wrong-runtime","expected_version":"1","selection":{"runtime":"claude","source":{"kind":"environment_only"}},"consent":{"copy_configuration":false,"copy_file_credentials":false}}), StatusCode::BAD_REQUEST, "invalid_request").await;
    assert_error(&server, "PUT", &profile, json!({"command_id":"no-config-consent","expected_version":"1","selection":{"runtime":"codex","source":{"kind":"copy_local","source_root":fixture.root.join("synthetic-native"),"global_config_file":null,"include_tools":false,"copy_file_credentials":false}},"consent":{"copy_configuration":false,"copy_file_credentials":false}}), StatusCode::FORBIDDEN, "forbidden").await;
    assert_eq!(
        request(&server, "GET", PROJECT, Value::Null).await.1["version"],
        snapshot["version"]
    );
    assert_eq!(
        request(&server, "GET", &profile, Value::Null).await.1["configured"],
        initial_profile["configured"]
    );
    change_lab(&server, "corrupt-profile-fixture", |state| {
        state.instances.get_mut("main").unwrap().profile =
            Some(json!({"unexpected":"synthetic-private-value-do-not-expose"}));
    });
    let (status, error) = request(&server, "GET", &profile, Value::Null).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(error["error"]["code"], "storage_error");
    assert!(!error.to_string().contains("synthetic-private-value"));
    assert!(!fixture.root.join("private/native").exists());
}

#[tokio::test]
async fn forwarded_legacy_decisions_keep_encoded_identity_query_and_error_contracts() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let id = "task/中文?%#";
    let encoded =
        percent_encoding::utf8_percent_encode(id, percent_encoding::NON_ALPHANUMERIC).to_string();
    create_task(&server, id, "initial").await;
    let path = format!("{PROJECT}/task-records/{encoded}");
    let (status, original) = request(&server, "GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(original["id"], id);
    let (status, revised) = request(&server, "POST", &format!("{path}/commands"), json!({"command_id":"forwarded-revision","expected_version":"1","action":{"type":"revise","expected_revision":1,"requirements":requirements("updated"),"reason":"new input"}})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        revised["task"]["current_revision"]["requirements"]["goal"],
        "updated"
    );
    assert_eq!(
        request(
            &server,
            "GET",
            &format!("/api/v1/tasks/{encoded}"),
            Value::Null
        )
        .await
        .1,
        revised["task"]
    );
    let first = request(
        &server,
        "GET",
        &format!("{path}/audit?limit=1"),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(first["items"][0]["operation"], "create");
    let last = request(
        &server,
        "GET",
        &format!(
            "{path}/audit?limit=1&after={}",
            first["next_after"].as_str().unwrap()
        ),
        Value::Null,
    )
    .await
    .1;
    assert_eq!(last["items"][0]["command_id"], "forwarded-revision");
    assert_eq!(last["next_after"], Value::Null);
    for path in ["/api", "/api/v2/unknown", "/api/v1/no-such-route"] {
        assert_error(
            &server,
            "GET",
            path,
            Value::Null,
            StatusCode::NOT_FOUND,
            "not_found",
        )
        .await;
    }
    assert_error(
        &server,
        "POST",
        "/api/v2/unknown",
        json!({}),
        StatusCode::NOT_FOUND,
        "not_found",
    )
    .await;
    for (method, path, body) in [
        ("GET", "/api/v1/tasks/%FF", Value::Null),
        (
            "POST",
            "/api/v1/tasks/%FF/commands",
            json!({"command_id":"bad-path","expected_version":"1","action":{"type":"resume"}}),
        ),
        ("GET", "/api/v1/tasks/%FF/audit", Value::Null),
        ("GET", "/api/v1/sessions?unknown=true", Value::Null),
        (
            "POST",
            "/api/v1/tasks/missing/commands",
            json!({"unexpected":true}),
        ),
    ] {
        assert_error(
            &server,
            method,
            path,
            body,
            StatusCode::BAD_REQUEST,
            "invalid_request",
        )
        .await;
    }
    assert_error(
        &server,
        "GET",
        &format!("{PROJECT}/task-records?after={}", "x".repeat(513)),
        Value::Null,
        StatusCode::BAD_REQUEST,
        "invalid_request",
    )
    .await;
}

#[tokio::test]
async fn summary_reports_project_readable_results_without_private_journal() {
    let fixture = Fixture::new();
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let initial = request(&server, "GET", PROJECT, Value::Null).await.1;
    assert_eq!(initial["summary_reports"], json!([]));
    let report = |turn: &str, sequence: u64, status: &str, summary: &str, decisions: Value| {
        serde_json::from_value::<prismlab_collaboration::SummaryReport>(json!({
            "turn_id":turn,"status":status,"sequence":sequence,"coordinator_id":"main",
            "summary":summary,"detail":if summary.is_empty() {json!("最终回报无效；未登记任何决定。")} else {Value::Null},
            "context":{"id":"summary-context-private","session_id":"session-private",
                "attempt_id":"attempt-private","input_ids":["feedback-private"],
                "questions":{},"reviews":{},"evidence":{},"material_ids":["material-private"]},
            "result_observed":true,"native_success":true,"decisions":decisions,
        }))
        .unwrap()
    };
    let decisions = json!([
        {"id":"turn-b-answer-0","question_id":"q-1","task_id":"task-1","submission_id":null,
         "revision":1,"outcome":null,"state":"applied","detail":"答复已生效。",
         "action":{"Answer":"PRIVATE-ANSWER-TEXT"}},
        {"id":"turn-b-review-0","question_id":null,"task_id":"task-2","submission_id":"submission-2",
         "revision":1,"outcome":"accepted","state":"stale",
         "detail":"任务版本或候选提交已变化，旧验收判断未应用。","action":null}
    ]);
    let later = report("turn-b", 42, "partial", "已核对报告并回答问题。", decisions);
    let earlier = report("turn-a", 5, "invalid", "", json!([]));
    change_lab(&server, "summary-fixture", |state| {
        state.summary_reports.insert(later.turn_id.clone(), later);
        state
            .summary_reports
            .insert(earlier.turn_id.clone(), earlier);
    });
    let snapshot = request(&server, "GET", PROJECT, Value::Null).await.1;
    assert_eq!(
        snapshot["summary_reports"],
        json!([
            {"turn_id":"turn-a","sequence":"5","coordinator_id":"main","status":"invalid",
             "summary":"","detail":"最终回报无效；未登记任何决定。","decisions":[]},
            {"turn_id":"turn-b","sequence":"42","coordinator_id":"main","status":"partial",
             "summary":"已核对报告并回答问题。","detail":null,"decisions":[
                {"id":"turn-b-answer-0","kind":"answer","question_id":"q-1","task_id":"task-1",
                 "submission_id":null,"revision":1,"outcome":null,"state":"applied","detail":"答复已生效。"},
                {"id":"turn-b-review-0","kind":"review","question_id":null,"task_id":"task-2",
                 "submission_id":"submission-2","revision":1,"outcome":"accepted","state":"stale",
                 "detail":"任务版本或候选提交已变化，旧验收判断未应用。"}
             ]}
        ])
    );
    let text = snapshot.to_string();
    for private in [
        "PRIVATE-ANSWER-TEXT",
        "summary-context-private",
        "material-private",
        "attempt-private",
        "result_observed",
    ] {
        assert!(!text.contains(private), "{private} leaked");
    }
}
