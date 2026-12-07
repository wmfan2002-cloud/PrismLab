use super::*;

fn binding(task: &str, run: &str, revision: u32, source: Source) -> EvidenceBinding {
    EvidenceBinding {
        task_id: task.into(),
        run_id: run.into(),
        revision,
        source,
        submission_id: None,
    }
}

fn report() -> SummaryReport {
    SummaryReport {
        turn_id: "turn-1".into(),
        status: SummaryReportStatus::AwaitingResult,
        sequence: 7,
        coordinator_id: "main".into(),
        summary: String::new(),
        detail: None,
        context: SummaryContext {
            id: "summary-context-1".into(),
            session_id: "session-1".into(),
            attempt_id: "attempt-1".into(),
            input_ids: vec!["feedback-a".into()],
            questions: BTreeMap::from([(
                "q-1".into(),
                Question {
                    id: "q-1".into(),
                    task_id: Some("task-a".into()),
                    run_id: Some("run-a".into()),
                    instance_id: "worker".into(),
                    question: "Which dataset?".into(),
                    revision: Some(1),
                    ..Question::default()
                },
            )]),
            reviews: BTreeMap::from([(
                "task-a".into(),
                ReviewTarget {
                    task_id: "task-a".into(),
                    expected_version: 4,
                    revision: 1,
                    submission_id: "sub-a".into(),
                    run_id: "run-a".into(),
                    goal: "goal".into(),
                    work_scope: "scope".into(),
                    deliverables: vec!["result".into()],
                    acceptance_criteria: vec!["first".into(), "second".into()],
                },
            )]),
            evidence: BTreeMap::from([
                (
                    "feedback-a".into(),
                    EvidenceBinding {
                        submission_id: Some("sub-a".into()),
                        ..binding("task-a", "run-a", 1, Source::ExecutorReport)
                    },
                ),
                (
                    "feedback-lab".into(),
                    binding("task-a", "run-a", 1, Source::LabObservation),
                ),
                (
                    "feedback-other-task".into(),
                    binding("task-b", "run-a", 1, Source::LabObservation),
                ),
                (
                    "feedback-other-run".into(),
                    binding("task-a", "run-b", 1, Source::LabObservation),
                ),
                (
                    "feedback-other-revision".into(),
                    binding("task-a", "run-a", 2, Source::LabObservation),
                ),
            ]),
            material_ids: vec![],
        },
        result_observed: false,
        native_success: false,
        decisions: vec![],
    }
}

fn envelope(edit: impl FnOnce(&mut Value)) -> String {
    let mut value = json!({
        "protocol":PROTOCOL,"turn_id":"turn-1","context_id":"summary-context-1",
        "summary":"总结","answers":[{"question_id":"q-1","answer":"Use A."}],
        "reviews":[{"task_id":"task-a","submission_id":"sub-a","revision":1,
            "outcome":"accepted","rationale":"Supported.","assessments":[
                {"criterion_index":0,"verdict":"satisfied","evidence":[{"message_id":"feedback-a","detail":"report"}]},
                {"criterion_index":1,"verdict":"satisfied","evidence":[{"message_id":"feedback-lab","detail":"observed"}]}
            ]}]
    });
    edit(&mut value);
    value.to_string()
}

#[test]
fn valid_envelope_freezes_lab_sources_and_decision_identity() {
    let (summary, decisions) = report().validate(&envelope(|_| {})).unwrap();
    assert_eq!(summary, "总结");
    assert_eq!(decisions.len(), 2);
    assert_eq!(decisions[0].id, "turn-1-answer-0");
    assert_eq!(decisions[0].state, SummaryDecisionState::Pending);
    assert!(decisions[0].action == Some(DecisionAction::Answer("Use A.".into())));
    assert_eq!(decisions[0].revision, Some(1));
    let Some(DecisionAction::Review(review)) = &decisions[1].action else {
        panic!("review action expected");
    };
    assert_eq!(decisions[1].id, "turn-1-review-0");
    assert_eq!(review.id, decisions[1].id);
    assert_eq!(review.outcome, ReviewResult::Accepted);
    assert_eq!(
        review.assessments[0].evidence,
        vec![(Source::ExecutorReport, "[feedback-a] report".into())]
    );
    assert_eq!(
        review.assessments[1].evidence,
        vec![(Source::LabObservation, "[feedback-lab] observed".into())]
    );
    for (outcome, expected) in [
        ("needs_evidence", ReviewResult::NeedsEvidence),
        ("rework", ReviewResult::Rework),
    ] {
        let text = envelope(|v| {
            v["reviews"][0]["outcome"] = json!(outcome);
            v["reviews"][0]["assessments"][0]["verdict"] = json!("not_satisfied");
            v["reviews"][0]["assessments"][1]["verdict"] = json!("uncertain");
        });
        let (_, decisions) = report().validate(&text).unwrap();
        let Some(DecisionAction::Review(review)) = &decisions[1].action else {
            panic!("review action expected");
        };
        assert_eq!(review.outcome, expected);
        assert_eq!(review.assessments[0].verdict, Verdict::NotSatisfied);
        assert_eq!(review.assessments[1].verdict, Verdict::Uncertain);
    }
}

#[test]
fn omitted_targets_are_recorded_as_unanswered_without_actions() {
    let text = envelope(|v| {
        v["answers"] = json!([]);
        v["reviews"] = json!([]);
    });
    let (_, decisions) = report().validate(&text).unwrap();
    assert!(
        decisions
            .iter()
            .all(|d| d.state == SummaryDecisionState::Unanswered && d.action.is_none())
    );
    assert_eq!(decisions[1].submission_id.as_deref(), Some("sub-a"));
    assert_eq!(decisions[1].outcome, None);
}

#[test]
fn any_unbound_or_malformed_part_invalidates_the_whole_report() {
    type Edit = fn(&mut Value);
    let edits: [(&str, Edit); 24] = [
        ("unknown top-level", |v| v["extra"] = json!(1)),
        ("unknown answer field", |v| {
            v["answers"][0]["confidence"] = json!(1)
        }),
        ("unknown review field", |v| {
            v["reviews"][0]["expected_version"] = json!("4")
        }),
        ("unknown assessment field", |v| {
            v["reviews"][0]["assessments"][0]["note"] = json!("x")
        }),
        ("self-asserted source", |v| {
            v["reviews"][0]["assessments"][0]["evidence"][0]["source"] = json!("LabObservation")
        }),
        ("missing answers", |v| {
            v.as_object_mut().unwrap().remove("answers");
        }),
        ("wrong protocol", |v| {
            v["protocol"] = json!("prismlab.summary.v0")
        }),
        ("wrong turn", |v| v["turn_id"] = json!("turn-2")),
        ("wrong context", |v| {
            v["context_id"] = json!("summary-context-2")
        }),
        ("blank summary", |v| v["summary"] = json!("")),
        ("blank answer", |v| v["answers"][0]["answer"] = json!("  ")),
        ("unlisted question", |v| {
            v["answers"][0]["question_id"] = json!("q-2")
        }),
        ("duplicate question", |v| {
            let answer = v["answers"][0].clone();
            v["answers"] = json!([answer.clone(), answer]);
        }),
        ("unlisted task", |v| {
            v["reviews"][0]["task_id"] = json!("task-b")
        }),
        ("duplicate task", |v| {
            let review = v["reviews"][0].clone();
            v["reviews"] = json!([review.clone(), review]);
        }),
        ("other submission", |v| {
            v["reviews"][0]["submission_id"] = json!("sub-b")
        }),
        ("other revision", |v| v["reviews"][0]["revision"] = json!(2)),
        ("unknown outcome", |v| {
            v["reviews"][0]["outcome"] = json!("complete")
        }),
        ("blank rationale", |v| {
            v["reviews"][0]["rationale"] = json!("")
        }),
        ("criterion out of range", |v| {
            v["reviews"][0]["assessments"][1]["criterion_index"] = json!(2)
        }),
        ("duplicate criterion", |v| {
            v["reviews"][0]["assessments"][1]["criterion_index"] = json!(0)
        }),
        ("evidence of another task", |v| {
            v["reviews"][0]["assessments"][0]["evidence"][0]["message_id"] =
                json!("feedback-other-task")
        }),
        ("evidence of another run", |v| {
            v["reviews"][0]["assessments"][0]["evidence"][0]["message_id"] =
                json!("feedback-other-run")
        }),
        ("evidence of another revision", |v| {
            v["reviews"][0]["assessments"][0]["evidence"][0]["message_id"] =
                json!("feedback-other-revision")
        }),
    ];
    for (label, edit) in edits {
        assert!(
            matches!(report().validate(&envelope(edit)), Err(E::InvalidInput)),
            "{label}"
        );
    }
    let valid = envelope(|_| {});
    for (label, text) in [
        (
            "blank evidence",
            envelope(|v| v["reviews"][0]["assessments"][0]["evidence"][0]["detail"] = json!(" ")),
        ),
        (
            "unlisted evidence",
            envelope(|v| {
                v["reviews"][0]["assessments"][0]["evidence"][0]["message_id"] = json!("feedback-z")
            }),
        ),
        ("prose", format!("Result: {valid}")),
        ("trailing object", format!("{valid}{valid}")),
        ("not json", "accepted".into()),
        ("array", format!("[{valid}]")),
        (
            "duplicate key",
            valid.replacen(
                "\"summary\":\"总结\"",
                "\"summary\":\"总结\",\"summary\":\"再次\"",
                1,
            ),
        ),
        ("oversized", format!("{}{valid}", " ".repeat(RESULT_LIMIT))),
    ] {
        assert!(
            matches!(report().validate(&text), Err(E::InvalidInput)),
            "{label}"
        );
    }
    // Surrounding JSON whitespace and Markdown JSON fences stay valid envelopes.
    assert!(report().validate(&format!("\n{valid}\n")).is_ok());
    assert!(report().validate(&format!("```json\n{valid}\n```")).is_ok());
}

fn with_states(states: &[SummaryDecisionState]) -> SummaryReport {
    let mut report = report();
    report.status = SummaryReportStatus::Pending;
    report.decisions = states
        .iter()
        .enumerate()
        .map(|(index, state)| SummaryDecision {
            id: format!("turn-1-answer-{index}"),
            question_id: Some("q-1".into()),
            task_id: None,
            submission_id: None,
            revision: None,
            outcome: None,
            state: *state,
            detail: String::new(),
            action: None,
            attempts: vec![],
        })
        .collect();
    report.finish_status();
    report
}

#[test]
fn report_status_reflects_only_actually_applied_decisions() {
    use SummaryDecisionState as D;
    use SummaryReportStatus as S;
    for (states, expected) in [
        (vec![], S::Applied),
        (vec![D::Applied, D::Applied], S::Applied),
        (vec![D::Applied, D::Pending], S::Pending),
        (vec![D::Applied, D::Superseded], S::Partial),
        (vec![D::Applied, D::Unanswered], S::Partial),
        (vec![D::Stale, D::Rejected], S::Incomplete),
        (vec![D::Superseded], S::Incomplete),
        (vec![D::Unanswered], S::Incomplete),
    ] {
        assert_eq!(with_states(&states).status, expected, "{states:?}");
    }
    for terminal in [S::Invalid, S::Failed] {
        let mut report = with_states(&[D::Applied]);
        report.status = terminal;
        report.finish_status();
        assert_eq!(report.status, terminal);
    }
}

#[test]
fn projection_prompt_and_recovery_never_expose_private_journal() {
    let mut report = report();
    assert_eq!(report.recovered_turn_state(), None);
    report.result_observed = true;
    assert_eq!(report.recovered_turn_state(), Some(TurnState::Failed));
    report.native_success = true;
    assert_eq!(report.recovered_turn_state(), Some(TurnState::Completed));
    let (summary, decisions) = report.validate(&envelope(|_| {})).unwrap();
    report.summary = summary;
    report.decisions = decisions;
    report.finish_status();
    assert!(report.pending() && report.final_observed());
    assert_eq!(format!("{report:?}"), "SummaryReport(<redacted>)");
    let projection = report.projection();
    assert_eq!(projection["sequence"], "7");
    assert_eq!(projection["status"], "pending");
    assert_eq!(projection["decisions"][0]["kind"], "answer");
    assert_eq!(projection["decisions"][1]["kind"], "review");
    assert_eq!(projection["decisions"][1]["outcome"], "accepted");
    let text = projection.to_string();
    for private in [
        "summary-context-1",
        "Use A.",
        "feedback-a",
        "expected_version",
    ] {
        assert!(!text.contains(private), "{private}");
    }
    let material = ChatMessage {
        id: "feedback-old".into(),
        sequence: 3,
        author: MessageAuthor::Lab,
        instance_id: Some("worker".into()),
        task_id: Some("task-a".into()),
        run_id: Some("run-a".into()),
        kind: MessageKind::Status,
        text: "OLD-FACT".into(),
        delivery: MessageDelivery::Processed,
        turn_id: None,
        recipient: Some("main".into()),
        source_outbox: Some(1),
        target_run: None,
    };
    let prompt = report.prompt(&[material]);
    let context: Value = serde_json::from_str(
        prompt
            .trim()
            .strip_prefix("Summary decision context (fixed Lab scope): ")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(context["context_id"], "summary-context-1");
    assert_eq!(context["questions"][0]["question_id"], "q-1");
    assert_eq!(
        context["reviews"][0]["acceptance_criteria"][1],
        json!({"criterion_index":1,"criterion":"second"})
    );
    assert_eq!(
        context["previously_delivered_material"][0]["content"],
        "OLD-FACT"
    );
    assert_eq!(context["evidence"].as_array().unwrap().len(), 5);
    assert!(!prompt.contains("expected_version") && !prompt.contains("attempt-1"));
    for outcome in [
        Some(Outcome::Accepted),
        Some(Outcome::NeedsEvidence),
        Some(Outcome::Rework),
        None,
    ] {
        assert!(!review_detail(outcome).is_empty());
    }
}

/// A Project owner with one Task awaiting review and no native channels.
/// Field order is drop order: the owner closes its stores before cleanup.
struct Reviewing {
    owner: ProjectController,
    report: SummaryReport,
    _root: TempRoot,
}

struct TempRoot(std::path::PathBuf);
impl Drop for TempRoot {
    fn drop(&mut self) {
        // Remove only this test's own uniquely named root.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug)]
struct NoChannels;
impl crate::ChannelFactory for NoChannels {
    fn availability(&self, _: &crate::AgentInstance) -> crate::Availability {
        crate::Availability {
            availability: "available",
            detail: None,
        }
    }
    fn start(&mut self, _: &crate::ChannelContext) -> Result<Box<dyn crate::NativeChannel>, E> {
        Err(E::Unsupported)
    }
}

fn worker() -> crate::WorkerAssignment {
    crate::WorkerAssignment {
        task_id: "task-a".into(),
        run_id: "run-a".into(),
        instance_id: "worker".into(),
        revision: 1,
        authorization_id: "auth-a".into(),
        session_id: None,
    }
}

fn submit(owner: &mut ProjectController, id: &str) {
    owner
        .record_worker_fact(
            &worker(),
            id,
            FactKind::Submitted(prismlab_application::Submission {
                id: id.into(),
                summary: "done".into(),
                artifacts: vec!["result".into()],
                checks: vec!["checked".into()],
                remaining_work: vec![],
                outcome: Default::default(),
            }),
        )
        .unwrap();
}

fn version(owner: &ProjectController) -> u64 {
    owner
        .application
        .task(&TaskId::new("task-a").unwrap())
        .unwrap()
        .version
}

fn reviewing(label: &str) -> Reviewing {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let root = std::env::temp_dir().join(format!(
        "prismlab-summary-unit-{label}-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    for dir in ["work", "private"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    let mut owner = ProjectController::open(
        prismlab_host::WorkspaceLease::acquire(
            &root.join("work"),
            &root.join("private"),
            prismlab_domain::ProjectId::new("project").unwrap(),
        )
        .unwrap(),
        "Test".into(),
        "user-token".into(),
        Box::new(NoChannels),
        "http://127.0.0.1:1/api/bridge/v1".into(),
    )
    .unwrap();
    for id in ["main", "worker"] {
        owner
            .put_instance(
                &format!("instance-{id}"),
                0,
                crate::AgentInstance {
                    reasoning_effort: None,
                    service_tier: None,
                    fast_mode: None,
                    ultracode: None,
                    reasoning_native_reset: false,
                    instance_id: id.into(),
                    version: 0,
                    label: id.into(),
                    runtime: crate::AgentRuntime::Claude,
                    model: None,
                    role_description: None,
                    profile: None,
                },
            )
            .unwrap();
    }
    owner
        .select_coordinator(
            "select",
            owner.state().unwrap().version,
            "main",
            vec!["worker".into()],
            crate::ControlMode::Fine,
        )
        .unwrap();
    for (id, command) in [
        (
            "create",
            Command::Create {
                coordinator: Some("main".into()),
                requirements: prismlab_application::Requirements {
                    goal: "goal".into(),
                    work_scope: "scope".into(),
                    deliverables: vec!["result".into()],
                    acceptance_criteria: vec!["verified".into()],
                    fine_rules: None,
                },
            },
        ),
        (
            "grant",
            Command::Authorize {
                authorization: "auth-a".into(),
                revision: 1,
                instance: "worker".into(),
                target: prismlab_application::Target::NewRun,
            },
        ),
        (
            "dispatch",
            Command::Dispatch {
                run: "run-a".into(),
                authorization: "auth-a".into(),
                retry: None,
            },
        ),
    ] {
        let version = owner
            .application
            .task(&TaskId::new("task-a").unwrap())
            .map(|v| v.version)
            .unwrap_or(0);
        owner
            .application
            .execute(
                "user-token",
                CommandRequest {
                    id: id.into(),
                    task_id: TaskId::new("task-a").unwrap(),
                    expected_version: Some(version),
                    command,
                },
            )
            .unwrap();
    }
    for (id, kind) in [
        ("delivered", FactKind::Delivery),
        ("started", FactKind::Started),
        (
            "adopted",
            FactKind::Adoption {
                authorization: "auth-a".into(),
            },
        ),
    ] {
        owner.record_worker_fact(&worker(), id, kind).unwrap();
    }
    submit(&mut owner, "sub-a");
    let mut report = report();
    report.context.questions.clear();
    report
        .context
        .reviews
        .get_mut("task-a")
        .unwrap()
        .expected_version = version(&owner);
    report
        .context
        .reviews
        .get_mut("task-a")
        .unwrap()
        .acceptance_criteria = vec!["verified".into()];
    let (summary, decisions) = report
        .validate(&envelope(|v| {
            v["answers"] = json!([]);
            v["reviews"][0]["assessments"]
                .as_array_mut()
                .unwrap()
                .truncate(1);
        }))
        .unwrap();
    report.summary = summary;
    report.decisions = decisions;
    report.result_observed = true;
    report.native_success = true;
    report.finish_status();
    let saved = report.clone();
    owner
        .conversation
        .decide("seed-report", None, &"seed", |s| {
            s.summary_reports.insert(saved.turn_id.clone(), saved);
            Ok(())
        })
        .unwrap();
    Reviewing {
        owner,
        report,
        _root: TempRoot(root),
    }
}

impl Reviewing {
    fn decision(&self) -> SummaryDecision {
        self.report.decisions[0].clone()
    }
    fn review(&self) -> Review {
        match self.decision().action {
            Some(DecisionAction::Review(review)) => review,
            _ => panic!("review action expected"),
        }
    }
    fn attempts(&self) -> Vec<(String, u64)> {
        self.owner.state().unwrap().summary_reports["turn-1"].decisions[0]
            .attempts
            .iter()
            .map(|a| (a.command_id.clone(), a.expected_version))
            .collect()
    }
    /// Executes as if the Task changed concurrently after this version was read.
    fn execute_at(&mut self, version: u64, retry: bool) -> (SummaryDecisionState, String) {
        let credential = self.owner.task_action_credential(Some("main")).unwrap();
        let (report, decision, review) = (self.report.clone(), self.decision(), self.review());
        self.owner
            .execute_summary_review(&report, &decision, &review, &credential, version, retry)
            .unwrap()
            .unwrap()
    }
    fn reviews(&self) -> usize {
        self.owner
            .application
            .task(&TaskId::new("task-a").unwrap())
            .unwrap()
            .task
            .reviews()
            .len()
    }
}

#[test]
fn concurrent_version_change_is_rechecked_and_retried_once_with_a_new_command_id() {
    let mut fixture = reviewing("retry");
    let current = version(&fixture.owner);
    let (state, detail) = fixture.execute_at(current - 1, true);
    assert_eq!(state, SummaryDecisionState::Applied, "{detail}");
    assert_eq!(fixture.reviews(), 1);
    assert_eq!(
        fixture.attempts(),
        vec![
            ("turn-1-review-0".into(), current - 1),
            ("turn-1-review-0-r1".into(), current)
        ]
    );
    // Recovery rebuilds exactly the journaled requests and finds the retry.
    let saved = fixture.owner.state().unwrap().summary_reports["turn-1"].clone();
    let decision = saved.decisions[0].clone();
    let review = fixture.review();
    let recovered = fixture
        .owner
        .apply_summary_review(&saved, &decision, &review)
        .unwrap()
        .unwrap();
    assert_eq!(recovered.0, SummaryDecisionState::Applied);
    assert_eq!(fixture.reviews(), 1);
}

#[test]
fn a_second_conflict_or_changed_candidate_is_stale_without_looping() {
    let mut fixture = reviewing("second-conflict");
    let current = version(&fixture.owner);
    let (state, detail) = fixture.execute_at(current - 1, false);
    assert_eq!(state, SummaryDecisionState::Stale);
    assert_eq!(detail, "登记时任务状态再次变化，旧验收判断未应用。");
    assert_eq!(fixture.reviews(), 0);
    assert_eq!(fixture.attempts().len(), 1);

    let mut fixture = reviewing("candidate");
    submit(&mut fixture.owner, "sub-b");
    let current = version(&fixture.owner);
    let (state, detail) = fixture.execute_at(current - 1, true);
    assert_eq!(state, SummaryDecisionState::Stale);
    assert_eq!(detail, "候选提交已变化，旧验收判断未应用。");
    assert_eq!(fixture.reviews(), 0);
    assert_eq!(fixture.attempts().len(), 1);
}

#[test]
fn an_unrun_journaled_attempt_is_reused_for_the_same_version() {
    let mut fixture = reviewing("reuse");
    let current = version(&fixture.owner);
    let (report, decision) = (fixture.report.clone(), fixture.decision());
    let (index, first) = fixture
        .owner
        .journal_review_attempt(&report, &decision, current)
        .unwrap()
        .unwrap();
    assert_eq!((index, first.command_id.as_str()), (0, "turn-1-review-0"));
    // Crash before the App command ran: the same request is journaled again.
    let (state, _) = fixture.execute_at(current, true);
    assert_eq!(state, SummaryDecisionState::Applied);
    assert_eq!(
        fixture.attempts(),
        vec![("turn-1-review-0".into(), current)]
    );
    assert_eq!(fixture.reviews(), 1);
}

#[test]
fn the_original_request_and_one_retry_are_the_only_attempts_across_passes() {
    let mut fixture = reviewing("bounded");
    let current = version(&fixture.owner);
    let (report, decision) = (fixture.report.clone(), fixture.decision());
    // An earlier pass journaled the original request, then its re-check had
    // to wait (or the process stopped) while the Task version moved on.
    fixture
        .owner
        .journal_review_attempt(&report, &decision, current - 2)
        .unwrap()
        .unwrap();
    // The next pass may only use the single retry; its conflict is final.
    let (state, detail) = fixture.execute_at(current - 1, true);
    assert_eq!(state, SummaryDecisionState::Stale);
    assert_eq!(detail, REVIEW_CHANGED);
    let both = vec![
        ("turn-1-review-0".to_owned(), current - 2),
        ("turn-1-review-0-r1".to_owned(), current - 1),
    ];
    assert_eq!(fixture.attempts(), both);
    // Even at the true current version no third request is journaled or run.
    assert!(
        fixture
            .owner
            .journal_review_attempt(&report, &decision, current)
            .unwrap()
            .is_none()
    );
    let (state, detail) = fixture.execute_at(current, true);
    assert_eq!(
        (state, detail.as_str()),
        (SummaryDecisionState::Stale, REVIEW_CHANGED)
    );
    assert_eq!(fixture.attempts(), both);
    assert_eq!(fixture.reviews(), 0);
    // A journaled version still maps to its own exact request and index.
    let (index, retry) = fixture
        .owner
        .journal_review_attempt(&report, &decision, current - 1)
        .unwrap()
        .unwrap();
    assert_eq!(
        (index, retry.command_id.as_str()),
        (1, "turn-1-review-0-r1")
    );
}

#[test]
fn shutdown_and_lab_pause_wait_while_a_changed_coordinator_is_stale() {
    let mut fixture = reviewing("gates");
    let (report, decision, review) = (fixture.report.clone(), fixture.decision(), fixture.review());
    let apply = |owner: &mut ProjectController| {
        owner
            .apply_summary_review(&report, &decision, &review)
            .unwrap()
    };
    fixture.owner.shutdown_requested = true;
    assert_eq!(apply(&mut fixture.owner), None);
    fixture.owner.shutdown_requested = false;
    let store = &mut fixture.owner.conversation;
    store
        .decide("pause", None, &"pause", |s| {
            s.control = LabControl::Paused;
            Ok(())
        })
        .unwrap();
    assert_eq!(apply(&mut fixture.owner), None);
    fixture
        .owner
        .conversation
        .decide("unbind", None, &"unbind", |s| {
            s.control = LabControl::Active;
            s.coordinator = None;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        apply(&mut fixture.owner),
        Some((
            SummaryDecisionState::Stale,
            "主控归属已变化，旧回报未应用。".into()
        ))
    );
    // Waiting and stale checks never journal or run an App request.
    assert!(fixture.attempts().is_empty());
    assert_eq!(fixture.reviews(), 0);
}

#[test]
fn summary_admission_refuses_inactive_unauthorized_or_exhausted_labs() {
    let mut fixture = reviewing("admission");
    let turn = crate::ChatTurn {
        id: "turn-new".into(),
        instance_id: "main".into(),
        session_id: "session-new".into(),
        attempt_id: "attempt-new".into(),
        role: MessageAuthor::Coordinator,
        task_id: None,
        run_id: None,
        revision: None,
        messages: vec!["message-new".into()],
        redelivered: vec![],
        continuation_of: None,
        auto_continued_by: None,
        state: TurnState::Writing,
        native_turn_id: None,
        summary_only: true,
        last_activity_at_ms: None,
        context: None,
    };
    let mut admitted = report();
    admitted.turn_id = "turn-new".into();
    let store = &mut fixture.owner.conversation;
    let mut ordinary = turn.clone();
    ordinary.summary_only = false;
    assert_eq!(
        store.begin_summary_turn(&ordinary, admitted.clone()),
        Err(E::InvalidInput)
    );
    assert_eq!(
        store.begin_summary_turn(&turn, report()),
        Err(E::InvalidInput)
    );
    store
        .decide(
            "disable-authorization",
            None,
            &"disable-authorization",
            |s| {
                s.authorization.native_config = false;
                s.authorization.model_calls = false;
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(
        store.begin_summary_turn(&turn, admitted.clone()),
        Err(E::AuthorizationRequired)
    );
    store
        .decide("authorize-last", None, &"authorize", |s| {
            s.authorization.native_config = true;
            s.authorization.model_calls = true;
            s.authorization.max_turns = 1;
            s.authorization.used_turns = 1;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        store.begin_summary_turn(&turn, admitted.clone()),
        Err(E::BudgetExhausted)
    );
    store
        .decide("pause", None, &"pause", |s| {
            s.control = LabControl::Paused;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        store.begin_summary_turn(&turn, admitted),
        Err(E::InvalidTransition)
    );
    assert!(store.turn("turn-new").is_err());
}
