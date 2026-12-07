//! Fine-mode live coordinator feedback wake and legacy persisted SummaryOnly
//! report recovery. All native output is synthetic; legacy journal tests seed
//! durable `SummaryReport` state directly to exercise `recover_summary_decisions`
//! and restart convergence without relying on the retired SummaryOnly launch path.

use super::*;
use prismlab_application::{
    Assessment, Command, Review, ReviewPolicy, ReviewResult, Source, Verdict,
};
use prismlab_domain::EvidenceSource;

#[test]
fn summary_native_content_updates_only_the_activity_clock() {
    let mut flow = Flow::new(true, false);
    let used = flow.owner.state().unwrap().authorization.used_turns;
    let (turn, prompt) = flow.start_live_feedback();
    assert!(prompt.contains("Executor or Lab feedback has arrived"));
    let used_after_wake = flow.owner.state().unwrap().authorization.used_turns;
    assert_eq!(used_after_wake, used + 1);
    let peer = flow.harness.peer("main");
    let mut previous = None;
    for event in [
        ChannelEvent::AssistantText {
            turn_key: turn.clone(),
            message_id: "live-feedback-text".into(),
            text: "live feedback fragment".into(),
            delta: true,
        },
        ChannelEvent::Reasoning {
            turn_key: turn.clone(),
            item_id: "live-feedback-thought".into(),
            text: "live feedback reasoning".into(),
            delta: true,
            completed: false,
        },
        ChannelEvent::PlanUpdated {
            turn_key: turn.clone(),
            steps: vec![prismlab_host::ChannelPlanStep {
                text: "live feedback plan".into(),
                status: prismlab_host::ChannelPlanStepStatus::InProgress,
            }],
        },
    ] {
        std::thread::sleep(std::time::Duration::from_millis(2));
        peer.lock().unwrap().events.push_back(event);
        tick(&mut flow.owner, 1);
        let observed = flow
            .owner
            .conversation
            .turn(&turn)
            .unwrap()
            .last_activity_at_ms
            .unwrap();
        if let Some(previous) = previous {
            assert!(observed > previous);
        }
        previous = Some(observed);
    }
    let page = flow
        .owner
        .conversation
        .feed(&FeedQuery {
            scope: FeedScope::Main,
            cursor: FeedCursor::Since(0),
            limit: 500,
        })
        .unwrap();
    assert!(
        page.activities
            .iter()
            .any(|activity| activity.turn_id == turn)
    );
    assert!(
        page.messages
            .iter()
            .any(|message| message.message.text.contains("live feedback fragment"))
    );
    assert_eq!(
        flow.owner.conversation.turn(&turn).unwrap().state,
        TurnState::Running
    );
    assert_eq!(
        flow.owner.state().unwrap().authorization.used_turns,
        used_after_wake
    );
    flow.owner.shutdown().unwrap();
}

/// Field order is drop order: the owner releases the workspace first.
struct Flow {
    owner: ProjectController,
    harness: Harness,
    fixture: Fixture,
    task: String,
    run: String,
    question: Option<String>,
    submission: Option<String>,
    next_worker_rpc: i64,
}

impl Flow {
    /// Fine coordinator with one dispatched worker. The worker's question and
    /// submission arrive while the coordinator's direct turn is still running,
    /// so finishing it wakes the live coordinator session directly.
    fn new(ask: bool, submit: bool) -> Self {
        let fixture = Fixture::new();
        let harness = Harness::default();
        let mut owner = fixture.owner_factory(Box::new(SummaryFactory(harness.clone())));
        configured(
            &mut owner,
            AgentRuntime::Claude,
            AgentRuntime::Codex,
            ControlMode::Fine,
        );
        owner
            .send(
                "initial-user",
                owner.state().unwrap().version,
                "Initial authorized user work",
            )
            .unwrap();
        tick(&mut owner, 3);
        let dispatch = tool(
            &mut owner,
            &harness,
            "main",
            1,
            "lab_dispatch",
            json!({"instance_id":"worker","requirements":requirement()}),
        );
        owner
            .approve(
                "approve-dispatch",
                dispatch["approval_id"].as_str().unwrap(),
                true,
            )
            .unwrap();
        tick(&mut owner, 3);
        let task = dispatch["task_id"].as_str().unwrap().to_owned();
        let run = owner
            .application
            .task(&TaskId::new(&task).unwrap())
            .unwrap()
            .task
            .runs()[0]
            .id
            .as_str()
            .to_owned();
        let question = ask.then(|| {
            tool(
                &mut owner,
                &harness,
                "worker",
                2,
                "lab_question",
                json!({"question":"Which dataset should be used?"}),
            )["question_id"]
                .as_str()
                .unwrap()
                .to_owned()
        });
        let submission = submit.then(|| {
            let submitted = tool(
                &mut owner,
                &harness,
                "worker",
                3,
                "lab_submit",
                json!({"adopted_revision":1,"summary":"finished","artifacts":["result.txt"],"checks":["synthetic check"],"remaining_work":[]}),
            );
            assert_eq!(submitted["applied"], true, "{submitted}");
            submitted["submission_id"].as_str().unwrap().to_owned()
        });
        Self {
            owner,
            harness,
            fixture,
            task,
            run,
            question,
            submission,
            next_worker_rpc: 100,
        }
    }

    /// Ends the direct coordinator turn; the live Fine session wakes directly.
    fn start_live_feedback(&mut self) -> (String, String) {
        self.harness.finish("main", ChannelTurnOutcome::Completed);
        tick(&mut self.owner, 3);
        self.current_live_turn()
    }

    /// Queues supplemental user material (progress-only coordinator mirror)
    /// alongside an actionable worker peer message so the live coordinator
    /// starts a fresh feedback turn carrying both.
    fn next_live_feedback(&mut self, label: &str) -> (String, String) {
        let before = self.harness.peer("main").lock().unwrap().turns.len();
        self.owner
            .send_worker(label, &self.task, &self.run, "Supplemental material")
            .unwrap();
        let rpc_id = self.next_worker_rpc;
        self.next_worker_rpc += 1;
        tool(
            &mut self.owner,
            &self.harness,
            "worker",
            rpc_id,
            "lab_send_message",
            json!({"recipient": "main", "text": format!("Follow-up update: {label}")}),
        );
        tick(&mut self.owner, 2);
        assert_eq!(
            self.harness.peer("main").lock().unwrap().turns.len(),
            before + 1
        );
        self.current_live_turn()
    }

    fn current_live_turn(&self) -> (String, String) {
        let peer = self.harness.peer("main");
        let peer = peer.lock().unwrap();
        assert!(!peer.context.as_ref().unwrap().summary_only);
        assert!(!peer.closed);
        let (turn, prompt) = peer.turns.last().unwrap().clone();
        assert!(!self.owner.conversation.turn(&turn).unwrap().summary_only);
        (turn, prompt)
    }

    /// Completes any active coordinator turns so legacy summary journal tests
    /// run with an idle live coordinator.
    fn settle_main_idle(&mut self) {
        self.harness.finish("main", ChannelTurnOutcome::Completed);
        tick(&mut self.owner, 3);
        if self.harness.peer("main").lock().unwrap().turns.len() > 1 {
            self.harness.finish("main", ChannelTurnOutcome::Completed);
            tick(&mut self.owner, 2);
        }
    }

    /// Seeds a persisted legacy SummaryOnly turn and journaled `SummaryReport`
    /// so `recover_summary_decisions()` and restart convergence are exercised
    /// end-to-end without depending on the retired SummaryOnly launch path.
    #[allow(clippy::too_many_arguments)]
    fn seed_legacy_summary(
        &mut self,
        turn_id: &str,
        observed: bool,
        turn_state: TurnState,
        turn_messages: Vec<String>,
        admitted_version: u64,
        with_answer: bool,
        with_review: bool,
    ) {
        let context = self
            .harness
            .peer("main")
            .lock()
            .unwrap()
            .context
            .clone()
            .unwrap();
        let active = matches!(
            turn_state,
            TurnState::Planned | TurnState::Writing | TurnState::Accepted | TurnState::Running
        );
        let chat_turn = ChatTurn {
            id: turn_id.into(),
            instance_id: "main".into(),
            session_id: context.session_id.clone(),
            attempt_id: context.attempt_id.clone(),
            role: MessageAuthor::Coordinator,
            task_id: None,
            run_id: None,
            revision: None,
            messages: turn_messages.clone(),
            redelivered: vec![],
            continuation_of: None,
            auto_continued_by: None,
            state: turn_state,
            native_turn_id: None,
            summary_only: true,
            last_activity_at_ms: None,
            context: None,
        };
        let db = rusqlite::Connection::open(self.fixture.root.join("private/collaboration.sqlite"))
            .unwrap();
        db.execute(
            "INSERT INTO turns(id, session, active, record, rev, ord, role) VALUES(?1, ?2, ?3, ?4, 1, 1, 'coordinator')",
            rusqlite::params![
                turn_id,
                context.session_id,
                i64::from(active),
                serde_json::to_string(&chat_turn).unwrap(),
            ],
        )
        .unwrap();
        drop(db);

        let mut questions_map = serde_json::Map::new();
        let mut decisions = Vec::new();
        if with_answer {
            let qid = self.question.clone().unwrap();
            let q_state = self.question_state();
            questions_map.insert(qid.clone(), serde_json::to_value(&q_state).unwrap());
            if observed {
                decisions.push(json!({
                    "id": format!("{turn_id}-answer-0"),
                    "question_id": qid,
                    "task_id": self.task,
                    "submission_id": null,
                    "revision": 1,
                    "outcome": null,
                    "state": "pending",
                    "detail": "答复已保存，等待登记。",
                    "action": { "Answer": "Use dataset A." },
                    "attempts": []
                }));
            }
        }
        let mut reviews_map = serde_json::Map::new();
        if with_review {
            let sub_id = self.submission.clone().unwrap();
            reviews_map.insert(
                self.task.clone(),
                json!({
                    "task_id": self.task,
                    "expected_version": admitted_version,
                    "revision": 1,
                    "submission_id": sub_id,
                    "run_id": self.run,
                    "goal": "test work",
                    "work_scope": "shared directory",
                    "deliverables": ["result.txt"],
                    "acceptance_criteria": ["verified"]
                }),
            );
            if observed {
                let review_id = format!("{turn_id}-review-0");
                let review = Review {
                    id: review_id.clone(),
                    submission_id: sub_id.clone(),
                    revision: 1,
                    outcome: ReviewResult::Accepted,
                    rationale: "The delivered report satisfies the criterion.".into(),
                    assessments: vec![Assessment {
                        criterion_index: 0,
                        verdict: Verdict::Satisfied,
                        evidence: vec![(
                            Source::ExecutorReport,
                            "[synthetic-evidence] Report lists the synthetic check.".into(),
                        )],
                    }],
                };
                decisions.push(json!({
                    "id": review_id,
                    "question_id": null,
                    "task_id": self.task,
                    "submission_id": sub_id,
                    "revision": 1,
                    "outcome": "accepted",
                    "state": "pending",
                    "detail": "验收判断已保存，等待登记。",
                    "action": { "Review": review },
                    "attempts": []
                }));
            }
        }

        let report_value = json!({
            "turn_id": turn_id,
            "status": if observed { "pending" } else { "awaiting_result" },
            "sequence": 1,
            "coordinator_id": "main",
            "summary": if observed { "已核对提交。" } else { "" },
            "detail": null,
            "context": {
                "id": format!("summary-context-{turn_id}"),
                "session_id": context.session_id,
                "attempt_id": context.attempt_id,
                "input_ids": turn_messages,
                "questions": Value::Object(questions_map),
                "reviews": Value::Object(reviews_map),
                "evidence": {},
                "material_ids": []
            },
            "result_observed": observed,
            "native_success": observed,
            "decisions": decisions
        });
        let report: SummaryReport = serde_json::from_value(report_value).unwrap();
        self.owner
            .conversation
            .decide(&format!("seed-{turn_id}"), None, &turn_id, |state| {
                state.summary_reports.insert(turn_id.into(), report.clone());
                Ok(())
            })
            .unwrap();
    }

    fn task_id(&self) -> TaskId {
        TaskId::new(&self.task).unwrap()
    }

    fn report(&self, turn: &str) -> Value {
        self.owner
            .summary_reports()
            .unwrap()
            .into_iter()
            .find(|report| report["turn_id"] == turn)
            .unwrap()
    }

    fn final_result(&self, turn: &str, outcome: ChannelTurnOutcome, result: Option<String>) {
        self.harness
            .peer("main")
            .lock()
            .unwrap()
            .events
            .push_back(ChannelEvent::FinalResult {
                turn_key: turn.into(),
                outcome,
                result,
            });
    }

    fn end(&self, turn: &str, outcome: ChannelTurnOutcome) {
        self.harness
            .peer("main")
            .lock()
            .unwrap()
            .events
            .push_back(ChannelEvent::TurnEnded {
                turn_key: turn.into(),
                outcome,
                usage: None,
            });
    }

    fn question_state(&self) -> Question {
        self.owner.state().unwrap().questions[self.question.as_ref().unwrap()].clone()
    }

    fn reviews(&self) -> usize {
        self.owner
            .application
            .task(&self.task_id())
            .unwrap()
            .task
            .reviews()
            .len()
    }

    fn accept_via_bridge(&mut self, call_id: i64) -> Value {
        let view = self.owner.application.task(&self.task_id()).unwrap();
        tool(
            &mut self.owner,
            &self.harness,
            "main",
            call_id,
            "lab_review",
            json!({
                "task_id": self.task,
                "expected_version": view.version.to_string(),
                "revision": 1,
                "submission_id": self.submission.as_deref().unwrap(),
                "outcome": "accepted",
                "rationale": "The delivered report satisfies the criterion.",
                "assessments": [{
                    "criterion_index": 0,
                    "verdict": "Satisfied",
                    "evidence": [["ExecutorReport", "Report lists the synthetic check."]]
                }]
            }),
        )
    }
}

fn decision<'a>(report: &'a Value, kind: &str) -> &'a Value {
    report["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["kind"] == kind)
        .unwrap()
}

fn assert_nothing_applied(flow: &Flow, version: Option<u64>) {
    let view = flow.owner.application.task(&flow.task_id()).unwrap();
    if let Some(version) = version {
        assert_eq!(view.version, version);
    }
    assert_eq!(view.task.status(), TaskStatus::AwaitingReview);
    assert!(view.task.reviews().is_empty());
    let question = flow.question_state();
    assert!(question.answer.is_none());
    assert!(question.answers.is_empty());
}

fn report_of(owner: &ProjectController, turn: &str) -> Value {
    owner
        .summary_reports()
        .unwrap()
        .into_iter()
        .find(|r| r["turn_id"] == turn)
        .unwrap()
}

#[test]
fn fine_summary_answers_and_accepts_without_tools_or_streamed_chat() {
    let mut flow = Flow::new(true, true);
    let original = flow.harness.peer("main");
    let used = flow.owner.state().unwrap().authorization.used_turns;
    let (turn, prompt) = flow.start_live_feedback();
    assert!(!original.lock().unwrap().closed);
    assert_eq!(
        flow.owner.state().unwrap().authorization.used_turns,
        used + 1
    );
    assert!(prompt.contains("Executor or Lab feedback has arrived"));
    assert!(prompt.contains("Which dataset should be used?"));
    assert!(prompt.contains("Lab return card:") && prompt.contains("kind=submitted"));
    assert!(flow.owner.summary_reports().unwrap().is_empty());

    // Live Fine coordinator keeps Lab bridge tools active.
    let token = flow.harness.token("main");
    let list = flow
        .owner
        .bridge(
            &token,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        )
        .unwrap()
        .unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|t| t["name"] == "lab_answer"));
    assert!(tools.iter().any(|t| t["name"] == "lab_review"));

    // Coordinator answers the question and reviews the submission via Lab tools.
    let answered = tool(
        &mut flow.owner,
        &flow.harness,
        "main",
        10,
        "lab_answer",
        json!({"id": flow.question.as_deref().unwrap(), "text": "Use dataset A."}),
    );
    assert_eq!(answered["effective"], true);
    let reviewed = flow.accept_via_bridge(11);
    assert_eq!(reviewed["reviewed"], true);

    // Dispatching follow-up work in Fine mode still requires user approval.
    let mut next_req = requirement();
    next_req["goal"] = json!("follow-up work after review");
    let proposed = tool(
        &mut flow.owner,
        &flow.harness,
        "main",
        12,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":next_req}),
    );
    assert_eq!(proposed["state"], "awaiting_approval");

    flow.end(&turn, ChannelTurnOutcome::Completed);
    tick(&mut flow.owner, 1);

    let view = flow.owner.application.task(&flow.task_id()).unwrap();
    assert_eq!(view.task.status(), TaskStatus::Completed);
    let assessment = &view.task.reviews()[0].assessments[0];
    assert_eq!(
        assessment.evidence[0].source,
        EvidenceSource::ExecutorReport
    );
    let question = flow.question_state();
    assert_eq!(question.answer.as_deref(), Some("Use dataset A."));
    assert_eq!(question.answered_by.as_deref(), Some("coordinator:main"));
    let ended = flow.owner.conversation.turn(&turn).unwrap();
    assert_eq!(ended.state, TurnState::Completed);
    for id in ended.messages {
        assert_eq!(
            flow.owner.conversation.message(&id).unwrap().delivery,
            MessageDelivery::Processed
        );
    }
    assert_eq!(
        flow.owner.state().unwrap().authorization.used_turns,
        used + 1
    );
    assert_eq!(flow.reviews(), 1);
    flow.owner.shutdown().unwrap();
}

#[test]
fn invalid_or_unbound_final_results_apply_nothing() {
    let mut flow = Flow::new(true, true);
    let version = flow
        .owner
        .application
        .task(&flow.task_id())
        .unwrap()
        .version;
    let (turn, _) = flow.start_live_feedback();
    // Arbitrary FinalResult frames on a live coordinator turn apply nothing.
    flow.final_result(
        &turn,
        ChannelTurnOutcome::Completed,
        Some(r#"{"protocol":"prismlab.summary.v1","summary":"forged"}"#.into()),
    );
    tick(&mut flow.owner, 1);
    assert!(flow.owner.summary_reports().unwrap().is_empty());

    // Invalid/unbound Lab tool calls are rejected without mutating Task or Question.
    let token = flow.harness.token("main");
    let invalid_calls = [
        (
            "unlisted question",
            "lab_answer",
            json!({"id":"question-not-listed","text":"Use dataset A."}),
        ),
        (
            "unlisted task",
            "lab_review",
            json!({"task_id":"task-not-listed","expected_version":version.to_string(),"revision":1,"submission_id":flow.submission.as_deref(),"outcome":"accepted","rationale":"ok","assessments":[{"criterion_index":0,"verdict":"Satisfied","evidence":[["ExecutorReport","checked"]]}]}),
        ),
        (
            "other submission",
            "lab_review",
            json!({"task_id":flow.task.as_str(),"expected_version":version.to_string(),"revision":1,"submission_id":"submission-other","outcome":"accepted","rationale":"ok","assessments":[{"criterion_index":0,"verdict":"Satisfied","evidence":[["ExecutorReport","checked"]]}]}),
        ),
        (
            "other revision",
            "lab_review",
            json!({"task_id":flow.task.as_str(),"expected_version":version.to_string(),"revision":2,"submission_id":flow.submission.as_deref(),"outcome":"accepted","rationale":"ok","assessments":[{"criterion_index":0,"verdict":"Satisfied","evidence":[["ExecutorReport","checked"]]}]}),
        ),
        (
            "unknown criterion",
            "lab_review",
            json!({"task_id":flow.task.as_str(),"expected_version":version.to_string(),"revision":1,"submission_id":flow.submission.as_deref(),"outcome":"accepted","rationale":"ok","assessments":[{"criterion_index":5,"verdict":"Satisfied","evidence":[["ExecutorReport","checked"]]}]}),
        ),
        (
            "empty assessments",
            "lab_review",
            json!({"task_id":flow.task.as_str(),"expected_version":version.to_string(),"revision":1,"submission_id":flow.submission.as_deref(),"outcome":"accepted","rationale":"ok","assessments":[]}),
        ),
    ];
    for (index, (label, name, arguments)) in invalid_calls.into_iter().enumerate() {
        let response = flow
            .owner
            .bridge(
                &token,
                json!({"jsonrpc":"2.0","id":100 + index,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
            )
            .unwrap()
            .unwrap();
        assert_eq!(response["result"]["isError"], true, "{label}: {response}");
        assert_nothing_applied(&flow, Some(version));
    }
    flow.owner.shutdown().unwrap();
}

#[test]
fn failed_missing_or_interrupted_native_results_leave_targets_pending() {
    let mut flow = Flow::new(true, true);
    let version = flow
        .owner
        .application
        .task(&flow.task_id())
        .unwrap()
        .version;
    let (turn, _) = flow.start_live_feedback();
    flow.end(&turn, ChannelTurnOutcome::Failed);
    tick(&mut flow.owner, 1);
    assert_eq!(
        flow.owner.conversation.turn(&turn).unwrap().state,
        TurnState::Failed
    );
    assert_nothing_applied(&flow, Some(version));

    // Coordinator turn failure enters coordinator_retry::Blocked, which holds
    // automatic worker feedback until an explicit user input resumes the lead.
    let before = flow.harness.peer("main").lock().unwrap().turns.len();
    flow.owner
        .send(
            "no-tool-calls",
            flow.owner.state().unwrap().version,
            "Continue checking pending worker results",
        )
        .unwrap();
    tick(&mut flow.owner, 2);
    assert_eq!(
        flow.harness.peer("main").lock().unwrap().turns.len(),
        before + 1
    );
    let (turn, _) = flow.current_live_turn();
    flow.end(&turn, ChannelTurnOutcome::Completed);
    tick(&mut flow.owner, 1);
    assert_eq!(
        flow.owner.conversation.turn(&turn).unwrap().state,
        TurnState::Completed
    );
    assert_nothing_applied(&flow, Some(version));

    // Completing the explicit user turn clears coordinator_retry and
    // `follow_up_lost_returns` immediately starts the next live turn for the
    // unresolved question/submission whose earlier feedback turn failed.
    assert_eq!(
        flow.harness.peer("main").lock().unwrap().turns.len(),
        before + 2
    );
    let (turn, _) = flow.current_live_turn();
    flow.owner
        .control("stop", flow.owner.state().unwrap().version, "stop")
        .unwrap();
    tick(&mut flow.owner, 1);
    assert_eq!(
        flow.owner.conversation.turn(&turn).unwrap().state,
        TurnState::Interrupted
    );
    assert_eq!(flow.owner.state().unwrap().control, LabControl::Active);
    // Stop also ends the worker; its exit fact is not a review decision.
    assert_nothing_applied(&flow, None);
    assert_eq!(flow.owner.pending_questions().unwrap().len(), 1);
    flow.owner.shutdown().unwrap();
}

#[test]
fn unknown_or_ordinary_final_frames_are_ignored_without_failing_the_tick() {
    let mut flow = Flow::new(false, false);
    let direct = flow.harness.peer("main").lock().unwrap().turns[0].0.clone();
    assert!(!flow.owner.conversation.turn(&direct).unwrap().summary_only);
    flow.final_result(
        "turn-unknown",
        ChannelTurnOutcome::Completed,
        Some("{}".into()),
    );
    flow.final_result(
        &direct,
        ChannelTurnOutcome::Completed,
        Some(r#"{"protocol":"prismlab.summary.v1"}"#.into()),
    );
    tick(&mut flow.owner, 1);
    assert!(flow.owner.summary_reports().unwrap().is_empty());
    assert_eq!(
        flow.owner.conversation.turn(&direct).unwrap().state,
        TurnState::Running
    );
    // Receipt and start alone no longer start a turn; a peer message does.
    tool(
        &mut flow.owner,
        &flow.harness,
        "worker",
        4,
        "lab_send_message",
        json!({"recipient":"main","text":"started"}),
    );
    let (turn, _) = flow.start_live_feedback();
    // A frame keyed to the feedback turn from either channel is ignored on non-summary turns.
    flow.harness
        .peer("worker")
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::FinalResult {
            turn_key: turn.clone(),
            outcome: ChannelTurnOutcome::Completed,
            result: Some(r#"{"protocol":"prismlab.summary.v1","summary":"wrong channel"}"#.into()),
        });
    flow.final_result(
        &turn,
        ChannelTurnOutcome::Completed,
        Some(r#"{"protocol":"prismlab.summary.v1","summary":"ordinary turn"}"#.into()),
    );
    tick(&mut flow.owner, 1);
    assert!(flow.owner.summary_reports().unwrap().is_empty());
    flow.end(&turn, ChannelTurnOutcome::Completed);
    tick(&mut flow.owner, 1);
    assert_eq!(
        flow.owner.conversation.turn(&turn).unwrap().state,
        TurnState::Completed
    );
    flow.owner.shutdown().unwrap();
}

#[test]
fn first_user_answer_wins_and_late_coordinator_answer_is_superseded() {
    let mut flow = Flow::new(true, true);
    flow.settle_main_idle();
    let admitted = flow
        .owner
        .application
        .task(&flow.task_id())
        .unwrap()
        .version;
    let question = flow.question.clone().unwrap();
    flow.owner
        .answer("user-first", &question, "Use dataset B.", None)
        .unwrap();
    let turn = "turn-legacy-user-wins";
    flow.seed_legacy_summary(
        turn,
        true,
        TurnState::Completed,
        vec![],
        admitted,
        true,
        true,
    );
    tick(&mut flow.owner, 1);
    let report = flow.report(turn);
    assert_eq!(report["status"], "partial", "{report}");
    let answered = decision(&report, "answer");
    assert_eq!(answered["state"], "superseded");
    assert_eq!(answered["detail"], "已有先到答复，未覆盖原答案。");
    assert_eq!(decision(&report, "review")["state"], "applied");
    let saved = flow.question_state();
    assert_eq!(saved.answer.as_deref(), Some("Use dataset B."));
    assert_eq!(saved.answered_by.as_deref(), Some("user"));
    assert_eq!(saved.answers.len(), 2);
    assert!(saved.answers[0].effective);
    assert!(!saved.answers[1].effective);
    assert_eq!(saved.answers[1].command_id, answered["id"]);
    let late = flow
        .owner
        .conversation
        .message(answered["id"].as_str().unwrap())
        .unwrap();
    assert_eq!(late.kind, MessageKind::Status);
    assert!(late.recipient.is_none());
    flow.owner.shutdown().unwrap();
}

#[test]
fn human_review_tasks_are_not_targets_and_cannot_be_reviewed_by_summary() {
    use prismlab_application::{PlanCommand, ToolSelection};
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner_factory(Box::new(SummaryFactory(harness.clone())));
    configured(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Claude,
        ControlMode::Fine,
    );
    let mut worker = owner.state().unwrap().instances["worker"].clone();
    worker.profile = Some(json!({"fixture":"human-review"}));
    owner.put_instance("worker-profile", 1, worker).unwrap();
    let mut definition = builtin_templates().remove(0).definition;
    definition.steps.truncate(1);
    definition.steps[0].review_policy = ReviewPolicy::UserRequired;
    definition.steps[0].execution.tools = ToolSelection::Selected {
        builtin_tools: vec!["Read".into()],
        mcp_servers: vec![],
        skills: vec![],
    };
    let role = definition.roles[0].role_id.clone();
    owner
        .change_plan(
            "create-plan",
            "plan",
            0,
            PlanCommand::Create {
                template_ref: None,
                definition,
                role_bindings: BTreeMap::from([(role, "worker".into())]),
            },
        )
        .unwrap();
    let task = owner
        .materialize_plan("materialize", "plan", 1)
        .unwrap()
        .tasks[0]
        .task_id
        .clone();
    let expected = owner
        .execution_preview(&task, "worker", 1)
        .unwrap()
        .expected_configuration;
    owner
        .dispatch_task_configured(
            "dispatch",
            TaskDispatchRequest {
                task_id: task.clone(),
                expected_version: 1,
                revision: 1,
                instance_id: "worker".into(),
                reason: "explicit user dispatch".into(),
            },
            expected,
        )
        .unwrap();
    tick(&mut owner, 6);
    // Delivery and start alone start no coordinator turn (F2).
    assert!(harness.0.lock().unwrap().values().all(|peer| {
        peer.lock()
            .unwrap()
            .context
            .as_ref()
            .unwrap()
            .instance
            .instance_id
            != "main"
    }));
    let submitted = tool(
        &mut owner,
        &harness,
        "worker",
        1,
        "lab_submit",
        json!({"adopted_revision":1,"summary":"finished","artifacts":["result.txt"],"checks":["synthetic check"],"remaining_work":[]}),
    );
    assert_eq!(submitted["applied"], true);
    tick(&mut owner, 2);
    let main = harness.peer("main");
    assert!(!main.lock().unwrap().context.as_ref().unwrap().summary_only);
    assert_eq!(main.lock().unwrap().turns.len(), 1);
    let id = TaskId::new(&task).unwrap();
    let view = owner.application.task(&id).unwrap();
    // Coordinator cannot bypass the human review policy even via bridge tools.
    let token = harness.token("main");
    let refused = owner
        .bridge(
            &token,
            json!({
                "jsonrpc":"2.0","id":2,"method":"tools/call",
                "params":{
                    "name":"lab_review",
                    "arguments":{
                        "task_id":task,
                        "expected_version":view.version.to_string(),
                        "revision":1,
                        "submission_id":submitted["submission_id"],
                        "outcome":"accepted",
                        "rationale":"Looks complete.",
                        "assessments":[{"criterion_index":0,"verdict":"Satisfied","evidence":[["ExecutorReport","reported"]]}]
                    }
                }
            }),
        )
        .unwrap()
        .unwrap();
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let view = owner.application.task(&id).unwrap();
    assert_eq!(view.task.status(), TaskStatus::AwaitingReview);
    assert!(view.task.reviews().is_empty());
    // The original human gate stays available to the user.
    owner
        .review_task(
            "user-accepts",
            &TaskReviewRequest {
                task_id: task.clone(),
                expected_version: view.version,
                revision: 1,
                submission_id: submitted["submission_id"].as_str().unwrap().into(),
                outcome: ReviewResult::Accepted,
                rationale: "User checked the result.".into(),
                assessments: vec![Assessment {
                    criterion_index: 0,
                    verdict: Verdict::Satisfied,
                    evidence: vec![(Source::UserConfirmation, "checked".into())],
                }],
            },
        )
        .unwrap();
    assert_eq!(
        owner.application.task(&id).unwrap().task.status(),
        TaskStatus::Completed
    );
    owner.shutdown().unwrap();
}

fn stale_after(turn_id: &str, change: impl FnOnce(&mut Flow)) -> (Flow, Value) {
    let mut flow = Flow::new(true, true);
    flow.settle_main_idle();
    let admitted = flow
        .owner
        .application
        .task(&flow.task_id())
        .unwrap()
        .version;
    change(&mut flow);
    flow.seed_legacy_summary(
        turn_id,
        true,
        TurnState::Completed,
        vec![],
        admitted,
        true,
        true,
    );
    tick(&mut flow.owner, 1);
    let report = flow.report(turn_id);
    (flow, report)
}

#[test]
fn revision_candidate_and_cancellation_make_unapplied_decisions_stale() {
    let (mut flow, report) = stale_after("turn-legacy-revised", |flow| {
        let task = flow.task.clone();
        user_task_command(
            &mut flow.owner,
            "revise",
            &task,
            Command::Revise {
                revision: 1,
                requirements: serde_json::from_value(requirement()).unwrap(),
                reason: "User changed the requirement.".into(),
            },
        );
    });
    assert_eq!(report["status"], "incomplete", "{report}");
    for kind in ["answer", "review"] {
        assert_eq!(decision(&report, kind)["state"], "stale");
        assert_eq!(
            decision(&report, kind)["detail"],
            "任务要求已修订，旧回报未应用。"
        );
    }
    assert!(flow.question_state().answer.is_none());
    assert_eq!(flow.reviews(), 0);
    flow.owner.shutdown().unwrap();

    let (mut flow, report) = stale_after("turn-legacy-resubmitted", |flow| {
        let resubmitted = tool(
            &mut flow.owner,
            &flow.harness,
            "worker",
            9,
            "lab_submit",
            json!({"adopted_revision":1,"summary":"newer","artifacts":["result-2.txt"],"checks":["second check"],"remaining_work":[]}),
        );
        assert_eq!(resubmitted["applied"], true);
    });
    assert_eq!(report["status"], "partial", "{report}");
    assert_eq!(decision(&report, "answer")["state"], "applied");
    let review = decision(&report, "review");
    assert_eq!(review["state"], "stale");
    assert_eq!(review["detail"], "候选提交已变化，旧验收判断未应用。");
    assert_eq!(flow.reviews(), 0);
    flow.owner.shutdown().unwrap();

    let (mut flow, report) = stale_after("turn-legacy-cancelled", |flow| {
        let task = flow.task.clone();
        user_task_command(
            &mut flow.owner,
            "cancel",
            &task,
            Command::Cancel {
                reason: "No longer needed.".into(),
            },
        );
    });
    assert_eq!(report["status"], "incomplete", "{report}");
    for kind in ["answer", "review"] {
        assert_eq!(decision(&report, kind)["state"], "stale");
        assert_eq!(
            decision(&report, kind)["detail"],
            "任务已取消，回报仅保留记录。"
        );
    }
    assert!(flow.question_state().answers.is_empty());
    assert_eq!(flow.reviews(), 0);
    flow.owner.shutdown().unwrap();
}

#[test]
fn paused_task_keeps_decisions_pending_and_applies_them_after_resume() {
    let (mut flow, report) = stale_after("turn-legacy-paused-task", |flow| {
        let task = flow.task.clone();
        user_task_command(
            &mut flow.owner,
            "pause-task",
            &task,
            Command::Pause {
                reason: "Hold this task.".into(),
            },
        );
    });
    assert_eq!(report["status"], "pending", "{report}");
    let turn = report["turn_id"].as_str().unwrap().to_owned();
    tick(&mut flow.owner, 2);
    assert_eq!(flow.report(&turn)["status"], "pending");
    let task = flow.task.clone();
    user_task_command(&mut flow.owner, "resume-task", &task, Command::Resume);
    tick(&mut flow.owner, 1);
    let report = flow.report(&turn);
    // Pause/resume only advances Task version; revision and candidate are unchanged.
    assert_eq!(report["status"], "applied", "{report}");
    assert_eq!(decision(&report, "answer")["state"], "applied");
    assert_eq!(decision(&report, "review")["state"], "applied");
    assert_eq!(flow.reviews(), 1);
    flow.owner.shutdown().unwrap();
}

#[test]
fn paused_lab_keeps_journaled_decisions_and_blocks_handoff_until_resume() {
    let mut flow = Flow::new(false, true);
    flow.settle_main_idle();
    let admitted = flow
        .owner
        .application
        .task(&flow.task_id())
        .unwrap()
        .version;
    flow.owner
        .control("pause", flow.owner.state().unwrap().version, "pause")
        .unwrap();
    let turn = "turn-legacy-paused-lab";
    flow.seed_legacy_summary(
        turn,
        true,
        TurnState::Completed,
        vec![],
        admitted,
        false,
        true,
    );
    tick(&mut flow.owner, 2);
    let report = flow.report(turn);
    assert_eq!(report["status"], "pending", "{report}");
    assert_eq!(decision(&report, "review")["state"], "pending");
    assert_eq!(
        decision(&report, "review")["detail"],
        "验收判断已保存，等待登记。"
    );
    assert_eq!(flow.reviews(), 0);
    let attempts = flow.harness.0.lock().unwrap().len();
    let turns = flow.harness.peer("main").lock().unwrap().turns.len();
    let used = flow.owner.state().unwrap().authorization.used_turns;
    flow.owner
        .control("resume", flow.owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut flow.owner, 2);
    let report = flow.report(turn);
    assert_eq!(report["status"], "applied", "{report}");
    assert_eq!(
        flow.owner
            .application
            .task(&flow.task_id())
            .unwrap()
            .task
            .status(),
        TaskStatus::Completed
    );
    assert_eq!(flow.harness.0.lock().unwrap().len(), attempts);
    assert_eq!(flow.harness.peer("main").lock().unwrap().turns.len(), turns);
    assert_eq!(flow.owner.state().unwrap().authorization.used_turns, used);
    flow.owner.shutdown().unwrap();
}

#[test]
fn last_authorized_summary_turn_applies_without_another_turn() {
    let mut flow = Flow::new(false, true);
    let used = flow.owner.state().unwrap().authorization.used_turns;
    flow.owner
        .authorize(
            "last-turn",
            flow.owner.state().unwrap().version,
            true,
            true,
            used + 1,
        )
        .unwrap();
    let (turn, _) = flow.start_live_feedback();
    let authorization = flow.owner.state().unwrap().authorization;
    assert_eq!(authorization.used_turns, authorization.max_turns);
    let reviewed = flow.accept_via_bridge(20);
    assert_eq!(reviewed["reviewed"], true);
    flow.end(&turn, ChannelTurnOutcome::Completed);
    tick(&mut flow.owner, 1);
    assert_eq!(
        flow.owner
            .application
            .task(&flow.task_id())
            .unwrap()
            .task
            .status(),
        TaskStatus::Completed
    );
    assert_eq!(
        flow.owner.state().unwrap().authorization.used_turns,
        used + 1
    );
    let turns = flow.harness.peer("main").lock().unwrap().turns.len();
    flow.owner
        .send(
            "after-budget",
            flow.owner.state().unwrap().version,
            "One more instruction",
        )
        .unwrap();
    tick(&mut flow.owner, 3);
    assert_eq!(flow.harness.peer("main").lock().unwrap().turns.len(), turns);
    assert_eq!(
        flow.owner
            .conversation
            .message("after-budget")
            .unwrap()
            .delivery,
        MessageDelivery::Queued
    );
    assert_eq!(
        flow.owner.state().unwrap().authorization.used_turns,
        used + 1
    );
    flow.owner.shutdown().unwrap();
}

#[test]
fn committed_effects_without_receipts_recover_once_after_restart() {
    let mut flow = Flow::new(true, true);
    flow.settle_main_idle();
    let admitted = flow
        .owner
        .application
        .task(&flow.task_id())
        .unwrap()
        .version;
    let turn = "turn-legacy-recover-receipts".to_owned();
    flow.seed_legacy_summary(
        &turn,
        true,
        TurnState::Completed,
        vec![],
        admitted,
        true,
        true,
    );
    tick(&mut flow.owner, 1);
    let report = flow.report(&turn);
    assert_eq!(report["status"], "applied");
    let ids = report["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap().to_owned())
        .collect::<Vec<_>>();
    let answer_id = decision(&report, "answer")["id"]
        .as_str()
        .unwrap()
        .to_owned();
    flow.owner
        .control(
            "pause-before-crash",
            flow.owner.state().unwrap().version,
            "pause",
        )
        .unwrap();
    let Flow {
        owner,
        harness,
        fixture,
        task,
        question,
        ..
    } = flow;
    drop(owner);
    // Crash window: App review and question answer committed, but neither
    // conversation receipt nor the answer's delivery message was saved.
    let db = rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    let text: String = db
        .query_row("SELECT state FROM lab_state", [], |r| r.get(0))
        .unwrap();
    let mut state: Value = serde_json::from_str(&text).unwrap();
    let saved = &mut state["summary_reports"][&turn];
    saved["status"] = json!("pending");
    for decision in saved["decisions"].as_array_mut().unwrap() {
        decision["state"] = json!("pending");
    }
    db.execute("UPDATE lab_state SET state=?1", [state.to_string()])
        .unwrap();
    for id in &ids {
        assert_eq!(
            db.execute(
                "DELETE FROM lab_commands WHERE id=?1",
                [format!("{id}-receipt")]
            )
            .unwrap(),
            1
        );
    }
    assert_eq!(
        db.execute("DELETE FROM messages WHERE id=?1", [&answer_id])
            .unwrap(),
        1
    );
    drop(db);
    let mut owner = fixture.owner_factory(Box::new(SummaryFactory(harness.clone())));
    let attempts = harness.0.lock().unwrap().len();
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    assert_eq!(report_of(&owner, &turn)["status"], "pending");
    tick(&mut owner, 1);
    let report = report_of(&owner, &turn);
    assert_eq!(report["status"], "applied", "{report}");
    assert_eq!(decision(&report, "review")["detail"], "已登记验收通过。");
    let view = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap();
    assert_eq!(view.task.reviews().len(), 1);
    assert_eq!(view.task.status(), TaskStatus::Completed);
    let question = &owner.state().unwrap().questions[question.as_ref().unwrap()];
    assert_eq!(question.answers.len(), 1);
    assert_eq!(question.answer.as_deref(), Some("Use dataset A."));
    let repaired = owner.conversation.message(&answer_id).unwrap();
    assert_eq!(repaired.recipient.as_deref(), Some("worker"));
    assert_eq!(repaired.delivery, MessageDelivery::Queued);
    tick(&mut owner, 2);
    assert_eq!(report_of(&owner, &turn), report);
    assert_eq!(
        harness.0.lock().unwrap().len(),
        attempts,
        "no model re-call"
    );
    drop(owner);
}

#[test]
fn reopening_settles_an_observed_summary_turn_and_fails_an_unobserved_one() {
    let mut flow = Flow::new(false, true);
    flow.settle_main_idle();
    let admitted = flow
        .owner
        .application
        .task(&flow.task_id())
        .unwrap()
        .version;
    let turn = "turn-legacy-observed".to_owned();
    let msg_id = "legacy-observed-input".to_owned();
    flow.owner
        .conversation
        .append(ChatMessage {
            id: msg_id.clone(),
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: None,
            task_id: Some(flow.task.clone()),
            run_id: Some(flow.run.clone()),
            kind: MessageKind::Status,
            text: "legacy summary input".into(),
            delivery: MessageDelivery::Accepted,
            turn_id: Some(turn.clone()),
            recipient: Some("main".into()),
            source_outbox: None,
            target_run: None,
        })
        .unwrap();
    flow.owner
        .control("pause", flow.owner.state().unwrap().version, "pause")
        .unwrap();
    flow.seed_legacy_summary(
        &turn,
        true,
        TurnState::Running,
        vec![msg_id.clone()],
        admitted,
        false,
        true,
    );
    assert_eq!(flow.report(&turn)["status"], "pending");
    assert_eq!(
        flow.owner.conversation.turn(&turn).unwrap().state,
        TurnState::Running
    );
    let Flow {
        owner,
        harness,
        fixture,
        task,
        ..
    } = flow;
    drop(owner);
    let mut owner = fixture.owner_factory(Box::new(SummaryFactory(harness.clone())));
    let reopened = owner.conversation.turn(&turn).unwrap();
    assert_eq!(reopened.state, TurnState::Completed);
    assert_eq!(
        owner.conversation.message(&msg_id).unwrap().delivery,
        MessageDelivery::Processed
    );
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 1);
    let report = report_of(&owner, &turn);
    assert_eq!(report["status"], "applied", "{report}");
    assert_eq!(
        owner
            .application
            .task(&TaskId::new(&task).unwrap())
            .unwrap()
            .task
            .status(),
        TaskStatus::Completed
    );
    drop(owner);
    drop(fixture);

    let mut flow = Flow::new(false, true);
    flow.settle_main_idle();
    let admitted = flow
        .owner
        .application
        .task(&flow.task_id())
        .unwrap()
        .version;
    let turn = "turn-legacy-unobserved".to_owned();
    flow.seed_legacy_summary(
        &turn,
        false,
        TurnState::Running,
        vec![],
        admitted,
        false,
        true,
    );
    let Flow {
        owner,
        harness,
        fixture,
        task,
        ..
    } = flow;
    drop(owner);
    let mut owner = fixture.owner_factory(Box::new(SummaryFactory(harness)));
    assert_eq!(
        owner.conversation.turn(&turn).unwrap().state,
        TurnState::Interrupted
    );
    tick(&mut owner, 1);
    let report = report_of(&owner, &turn);
    assert_eq!(report["status"], "failed");
    assert_eq!(
        report["detail"],
        "原生轮次未正常结束，无法取得最终管理回报；问题和提交仍待处理，旧输入不会重发。"
    );
    assert_eq!(
        owner.conversation.turn(&turn).unwrap().state,
        TurnState::Interrupted
    );
    let view = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap();
    assert!(view.task.reviews().is_empty());
    drop(owner);
}

#[test]
fn omitted_targets_are_unanswered_and_reports_are_incomplete_or_partial() {
    let mut flow = Flow::new(true, true);
    let (turn, _) = flow.start_live_feedback();
    flow.end(&turn, ChannelTurnOutcome::Completed);
    tick(&mut flow.owner, 1);
    assert!(flow.question_state().answer.is_none());
    assert_eq!(flow.reviews(), 0);
    let (turn, _) = flow.next_live_feedback("follow-up");
    let answered = tool(
        &mut flow.owner,
        &flow.harness,
        "main",
        30,
        "lab_answer",
        json!({"id": flow.question.as_deref().unwrap(), "text": "Use dataset A."}),
    );
    assert_eq!(answered["effective"], true);
    flow.end(&turn, ChannelTurnOutcome::Completed);
    tick(&mut flow.owner, 1);
    assert_eq!(
        flow.question_state().answer.as_deref(),
        Some("Use dataset A.")
    );
    assert_eq!(flow.reviews(), 0);
    assert_eq!(
        flow.owner
            .application
            .task(&flow.task_id())
            .unwrap()
            .task
            .status(),
        TaskStatus::AwaitingReview
    );
    flow.owner.shutdown().unwrap();
}

#[test]
fn re_included_material_is_bounded_and_keeps_target_sources() {
    let mut flow = Flow::new(true, true);
    let (first, _) = flow.start_live_feedback();
    flow.end(&first, ChannelTurnOutcome::Completed);
    tick(&mut flow.owner, 1);
    let started = flow
        .owner
        .conversation
        .messages(None, Some(&flow.task), 256)
        .unwrap()
        .items
        .into_iter()
        .find(|m| m.source_outbox.is_some() && m.text.contains("Started"))
        .unwrap();
    let mut history = |id: String, text: String| {
        let mut message = started.clone();
        message.id = id;
        message.text = text;
        message.delivery = MessageDelivery::Processed;
        flow.owner.conversation.append(message).unwrap();
    };
    for index in 0..40 {
        history(format!("history-small-{index}"), "small".into());
    }
    history("history-large".into(), "x".repeat(70 * 1024));
    for index in 0..12 {
        history(format!("history-big-{index}"), "y".repeat(8 * 1024));
    }
    let (turn, prompt) = flow.next_live_feedback("bounded");
    assert!(prompt.contains("Supplemental material"));
    assert!(!prompt.contains(&"x".repeat(1024)));
    let answered = tool(
        &mut flow.owner,
        &flow.harness,
        "main",
        40,
        "lab_answer",
        json!({"id": flow.question.as_deref().unwrap(), "text": "Use dataset A."}),
    );
    assert_eq!(answered["effective"], true);
    let reviewed = flow.accept_via_bridge(41);
    assert_eq!(reviewed["reviewed"], true);
    flow.end(&turn, ChannelTurnOutcome::Completed);
    tick(&mut flow.owner, 1);
    assert_eq!(
        flow.owner
            .application
            .task(&flow.task_id())
            .unwrap()
            .task
            .status(),
        TaskStatus::Completed
    );
    flow.owner.shutdown().unwrap();
}

#[test]
fn conversation_v2_migration_backs_up_before_the_summary_journal_format() {
    let fixture = Fixture::new();
    let path = fixture.root.join("private/conversation-v2.sqlite");
    let db = legacy_conversation(&path, 2, &["preserve"]);
    db.execute_batch("UPDATE lab_state SET state=json_remove(state,'$.summary_reports');")
        .unwrap();
    drop(db);
    let upgraded = ConversationStore::open(&path, "project").unwrap();
    let state = upgraded.state().unwrap();
    assert_eq!(state.executor_ids, vec!["preserve"]);
    assert!(state.summary_reports.is_empty());
    drop(upgraded);
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap(),
        15
    );
    let backup: String = db
        .query_row(
            "SELECT backup_path FROM conversation_migrations WHERE version=3",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(backup.contains("schema-v2-backup"));
    let image = rusqlite::Connection::open(&backup).unwrap();
    assert_eq!(
        image
            .pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
            .unwrap(),
        2
    );
    let saved: String = image
        .query_row("SELECT state FROM lab_state", [], |r| r.get(0))
        .unwrap();
    assert!(saved.contains("preserve") && !saved.contains("summary_reports"));
    drop(image);
    drop(db);
    drop(ConversationStore::open(&path, "project").unwrap());
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM conversation_migrations WHERE version=3",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    db.pragma_update(None, "user_version", 16).unwrap();
    drop(db);
    assert!(matches!(
        ConversationStore::open(&path, "project"),
        Err(CollaborationError::CorruptStore)
    ));
}

/// The worker's exit fact lands after admission. It advances the Task version
/// but changes none of the review's applicability conditions.
fn summary_after_exit_fact(turn_id: &str) -> (Flow, String, u64) {
    let mut flow = Flow::new(false, true);
    flow.settle_main_idle();
    let admitted = flow
        .owner
        .application
        .task(&flow.task_id())
        .unwrap()
        .version;
    flow.harness.finish("worker", ChannelTurnOutcome::Completed);
    flow.harness
        .peer("worker")
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }));
    tick(&mut flow.owner, 2);
    let view = flow.owner.application.task(&flow.task_id()).unwrap();
    assert!(view.version > admitted);
    assert!(view.task.runs()[0].exit.is_some());
    assert_eq!(view.task.status(), TaskStatus::AwaitingReview);
    (flow, turn_id.to_owned(), admitted)
}

/// Lab-private journal of the exact App requests executed for a review.
fn journaled_attempts(state: &LabState, turn: &str) -> Vec<(String, u64)> {
    let state = serde_json::to_value(state).unwrap();
    state["summary_reports"][turn]["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["submission_id"].is_string())
        .unwrap()["attempts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            (
                a["command_id"].as_str().unwrap().to_owned(),
                a["expected_version"].as_u64().unwrap(),
            )
        })
        .collect()
}

#[test]
fn exit_fact_after_admission_no_longer_makes_the_review_stale() {
    let (mut flow, turn, admitted) = summary_after_exit_fact("turn-legacy-exit-fact");
    let current = flow
        .owner
        .application
        .task(&flow.task_id())
        .unwrap()
        .version;
    flow.seed_legacy_summary(
        &turn,
        true,
        TurnState::Completed,
        vec![],
        admitted,
        false,
        true,
    );
    tick(&mut flow.owner, 1);
    let report = flow.report(&turn);
    assert_eq!(report["status"], "applied", "{report}");
    let review = decision(&report, "review");
    assert_eq!(review["state"], "applied");
    assert_eq!(review["detail"], "已登记验收通过。");
    assert_eq!(flow.reviews(), 1);
    assert_eq!(
        flow.owner
            .application
            .task(&flow.task_id())
            .unwrap()
            .task
            .status(),
        TaskStatus::Completed
    );
    let attempts = journaled_attempts(&flow.owner.state().unwrap(), &turn);
    assert_eq!(
        attempts,
        vec![(review["id"].as_str().unwrap().into(), current)]
    );
    assert_ne!(current, admitted);
    flow.owner.shutdown().unwrap();
}

#[test]
fn relaxed_review_receipt_recovers_after_restart_without_conflict_or_double_review() {
    let (mut flow, turn, admitted) = summary_after_exit_fact("turn-legacy-relaxed-receipt");
    flow.seed_legacy_summary(
        &turn,
        true,
        TurnState::Completed,
        vec![],
        admitted,
        false,
        true,
    );
    tick(&mut flow.owner, 1);
    let report = flow.report(&turn);
    assert_eq!(report["status"], "applied");
    let id = decision(&report, "review")["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let attempts = journaled_attempts(&flow.owner.state().unwrap(), &turn);
    assert_eq!(attempts.len(), 1);
    assert_ne!(attempts[0].1, admitted, "executed at the relaxed version");
    flow.owner
        .control(
            "pause-before-crash",
            flow.owner.state().unwrap().version,
            "pause",
        )
        .unwrap();
    let Flow {
        owner,
        harness,
        fixture,
        task,
        ..
    } = flow;
    drop(owner);
    // Crash window: the App committed the relaxed request, the receipt is lost.
    forget_receipt(&fixture, &turn, &id);
    let mut owner = fixture.owner_factory(Box::new(SummaryFactory(harness.clone())));
    let attempts_before = harness.0.lock().unwrap().len();
    assert_eq!(report_of(&owner, &turn)["status"], "pending");
    tick(&mut owner, 1);
    let recovered = report_of(&owner, &turn);
    assert_eq!(recovered["status"], "applied", "{recovered}");
    assert_eq!(decision(&recovered, "review")["state"], "applied");
    let view = owner
        .application
        .task(&TaskId::new(&task).unwrap())
        .unwrap();
    assert_eq!(view.task.reviews().len(), 1);
    assert_eq!(view.task.status(), TaskStatus::Completed);
    assert_eq!(journaled_attempts(&owner.state().unwrap(), &turn), attempts);
    tick(&mut owner, 1);
    assert_eq!(report_of(&owner, &turn), recovered);
    assert_eq!(harness.0.lock().unwrap().len(), attempts_before);
    drop(owner);
}

/// The review result is journaled while the Lab is paused, so no App request
/// exists yet. While stopped, `attempts(admitted, current)` become the review's
/// journaled requests, as if they ran and were rejected because the Task changed
/// concurrently, and the process stopped before the re-check finished.
fn reopened_with_rejected_attempts(
    turn_id: &str,
    attempts: impl FnOnce(&str, u64, u64) -> Vec<(String, u64)>,
) -> (
    Fixture,
    ProjectController,
    String,
    String,
    Vec<(String, u64)>,
) {
    let (mut flow, turn, admitted) = summary_after_exit_fact(turn_id);
    // A Task pause→resume round trip also only advances the version.
    let task = flow.task.clone();
    user_task_command(
        &mut flow.owner,
        "pause-round-trip",
        &task,
        Command::Pause {
            reason: "Hold briefly.".into(),
        },
    );
    user_task_command(&mut flow.owner, "resume-round-trip", &task, Command::Resume);
    flow.owner
        .control("pause", flow.owner.state().unwrap().version, "pause")
        .unwrap();
    flow.seed_legacy_summary(
        &turn,
        true,
        TurnState::Completed,
        vec![],
        admitted,
        false,
        true,
    );
    tick(&mut flow.owner, 1);
    let report = flow.report(&turn);
    assert_eq!(decision(&report, "review")["state"], "pending", "{report}");
    assert!(journaled_attempts(&flow.owner.state().unwrap(), &turn).is_empty());
    let id = decision(&report, "review")["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let current = flow
        .owner
        .application
        .task(&flow.task_id())
        .unwrap()
        .version;
    assert!(current > admitted + 2, "exit fact and round trip moved CAS");
    let journal = attempts(&id, admitted, current);
    let Flow {
        owner,
        harness,
        fixture,
        ..
    } = flow;
    drop(owner);
    let db = rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    let text: String = db
        .query_row("SELECT state FROM lab_state", [], |r| r.get(0))
        .unwrap();
    let mut state: Value = serde_json::from_str(&text).unwrap();
    let saved = state["summary_reports"][&turn]["decisions"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|d| d["id"] == id.as_str())
        .unwrap();
    saved["attempts"] = journal
        .iter()
        .map(|(command_id, version)| json!({"command_id":command_id,"expected_version":version}))
        .collect();
    db.execute("UPDATE lab_state SET state=?1", [state.to_string()])
        .unwrap();
    drop(db);
    let mut owner = fixture.owner_factory(Box::new(SummaryFactory(harness)));
    assert_eq!(journaled_attempts(&owner.state().unwrap(), &turn), journal);
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    (fixture, owner, turn, id, journal)
}

/// App command identities recorded for one decision, read after the owner closed.
fn app_commands(fixture: &Fixture, decision: &str) -> Vec<String> {
    let db = rusqlite::Connection::open(fixture.root.join("private/lab.sqlite")).unwrap();
    let mut query = db
        .prepare("SELECT id FROM commands WHERE id=?1 OR id LIKE ?2 ORDER BY id")
        .unwrap();
    query
        .query_map([decision.to_owned(), format!("{decision}-r%")], |r| {
            r.get::<_, String>(0)
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// Crash window after an App commit: the review's conversation receipt is lost.
fn forget_receipt(fixture: &Fixture, turn: &str, decision: &str) {
    let db = rusqlite::Connection::open(fixture.root.join("private/collaboration.sqlite")).unwrap();
    let text: String = db
        .query_row("SELECT state FROM lab_state", [], |r| r.get(0))
        .unwrap();
    let mut state: Value = serde_json::from_str(&text).unwrap();
    let saved = &mut state["summary_reports"][turn];
    saved["status"] = json!("pending");
    for entry in saved["decisions"].as_array_mut().unwrap() {
        if entry["id"] == decision {
            entry["state"] = json!("pending");
        }
    }
    db.execute("UPDATE lab_state SET state=?1", [state.to_string()])
        .unwrap();
    assert_eq!(
        db.execute(
            "DELETE FROM lab_commands WHERE id=?1",
            [format!("{decision}-receipt")]
        )
        .unwrap(),
        1
    );
}

#[test]
fn a_concurrently_rejected_review_retries_once_under_a_distinct_command_id() {
    let (fixture, mut owner, turn, id, journal) =
        reopened_with_rejected_attempts("turn-legacy-retry-once", |id, admitted, _| {
            vec![(id.into(), admitted)]
        });
    tick(&mut owner, 1);
    let report = report_of(&owner, &turn);
    assert_eq!(report["status"], "applied", "{report}");
    let review = decision(&report, "review");
    assert_eq!(review["state"], "applied");
    assert_eq!(review["detail"], "已登记验收通过。");
    let task = TaskId::new(review["task_id"].as_str().unwrap()).unwrap();
    let view = owner.application.task(&task).unwrap();
    assert_eq!(view.task.reviews().len(), 1);
    assert_eq!(view.task.status(), TaskStatus::Completed);
    let attempts = journaled_attempts(&owner.state().unwrap(), &turn);
    assert_eq!(attempts.len(), 2, "{attempts:?}");
    assert_eq!(attempts[0], journal[0], "the rejected original is kept");
    assert_eq!(attempts[1].0, format!("{id}-r1"));
    assert!(
        attempts[1].1 > journal[0].1,
        "retry uses the re-read version"
    );
    owner
        .control(
            "pause-before-crash",
            owner.state().unwrap().version,
            "pause",
        )
        .unwrap();
    drop(owner);
    assert_eq!(app_commands(&fixture, &id), vec![format!("{id}-r1")]);
    // Crash before the receipt: recovery rebuilds both journaled requests
    // exactly, so the rejected original is no idempotency conflict and the
    // committed retry is found instead of being executed again.
    forget_receipt(&fixture, &turn, &id);
    let mut owner = fixture.owner_factory(Box::new(SummaryFactory(Harness::default())));
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    assert_eq!(report_of(&owner, &turn)["status"], "pending");
    tick(&mut owner, 1);
    assert_eq!(report_of(&owner, &turn), report);
    assert_eq!(
        owner.application.task(&task).unwrap().task.reviews().len(),
        1
    );
    assert_eq!(journaled_attempts(&owner.state().unwrap(), &turn), attempts);
    drop(owner);
    assert_eq!(app_commands(&fixture, &id), vec![format!("{id}-r1")]);
}

#[test]
fn a_rejected_retry_is_final_and_no_third_review_request_is_made() {
    let (fixture, mut owner, turn, id, journal) =
        reopened_with_rejected_attempts("turn-legacy-retry-final", |id, admitted, current| {
            vec![(id.into(), admitted), (format!("{id}-r1"), current - 1)]
        });
    tick(&mut owner, 1);
    let report = report_of(&owner, &turn);
    assert_eq!(report["status"], "incomplete", "{report}");
    let review = decision(&report, "review");
    assert_eq!(review["state"], "stale");
    assert_eq!(
        review["detail"],
        "登记时任务状态再次变化，旧验收判断未应用。"
    );
    let task = TaskId::new(review["task_id"].as_str().unwrap()).unwrap();
    let view = owner.application.task(&task).unwrap();
    assert!(view.task.reviews().is_empty());
    assert_eq!(view.task.status(), TaskStatus::AwaitingReview);
    assert_eq!(journaled_attempts(&owner.state().unwrap(), &turn), journal);
    tick(&mut owner, 2);
    assert_eq!(report_of(&owner, &turn), report);
    drop(owner);
    assert!(app_commands(&fixture, &id).is_empty());
}
