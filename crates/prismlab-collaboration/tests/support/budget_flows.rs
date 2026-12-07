use super::*;

fn limits(tokens: Option<u64>, cost: Option<&str>) -> ReportedBudgetLimits {
    ReportedBudgetLimits {
        tokens,
        cost_usd: cost.map(|v| Usd::parse(v).unwrap()),
        allow_unpriced: false,
        count_estimates: false,
    }
}
fn grant(owner: &mut ProjectController, command: &str, limits: ReportedBudgetLimits) {
    owner
        .authorize_reported_budget(
            command,
            owner.state().unwrap().version,
            true,
            true,
            30,
            limits,
        )
        .unwrap();
}
fn finish_usage(harness: &Harness, instance: &str, tokens: u64, cost: f64) {
    let peer = harness.peer(instance);
    let mut peer = peer.lock().unwrap();
    let turn_key = peer.turns.last().unwrap().0.clone();
    peer.events.push_back(ChannelEvent::TurnEnded { turn_key, outcome: ChannelTurnOutcome::Completed,
        usage: Some(json!({"source":"upstream","scope":"turn_total","token_coverage":"native_turn","input_includes_cache":true,"input_tokens":tokens,"output_tokens":0,"cost_usd":cost})) });
}

#[test]
fn legacy_authorization_preserves_explicit_guards_through_replay_and_restart() {
    let fixture = Fixture::new();
    let mut owner = fixture.owner(Harness::default());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    let original = limits(Some(500), Some("1.25"));
    let version = owner.state().unwrap().version;
    owner
        .authorize_reported_budget("limits", version, true, true, 30, original.clone())
        .unwrap();
    let legacy_version = owner.state().unwrap().version;
    owner
        .authorize("legacy", legacy_version, true, true, 40)
        .unwrap();
    assert_eq!(
        owner.state().unwrap().authorization.reported_budget,
        original
    );
    owner
        .authorize("legacy", legacy_version, true, true, 40)
        .unwrap();
    assert_eq!(
        owner.state().unwrap().authorization.reported_budget,
        original
    );
    assert_eq!(
        owner.authorize_reported_budget(
            "limits",
            version,
            true,
            true,
            30,
            limits(Some(501), Some("1.25"))
        ),
        Err(CollaborationError::IdempotencyConflict)
    );
    drop(owner);
    let mut owner = fixture.owner(Harness::default());
    assert_eq!(
        owner.state().unwrap().authorization.reported_budget,
        original
    );
    owner
        .authorize_reported_budget("limits", version, true, true, 30, original)
        .unwrap();
    grant(
        &mut owner,
        "clear-explicitly",
        ReportedBudgetLimits::default(),
    );
    owner
        .authorize("legacy", legacy_version, true, true, 40)
        .unwrap();
    assert_eq!(
        owner.state().unwrap().authorization.reported_budget,
        ReportedBudgetLimits::default()
    );
    owner.shutdown().unwrap();
}

#[test]
fn reported_threshold_stops_all_new_automatic_rounds_but_keeps_submission_feedback() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    grant(&mut owner, "limit", limits(Some(100), None));
    owner
        .send("start", owner.state().unwrap().version, "start")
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
    tick(&mut owner, 3);
    assert_eq!(owner.state().unwrap().authorization.used_turns, 2);
    assert_eq!(
        owner
            .conversation
            .reported_budget()
            .unwrap()
            .in_flight_turns,
        2
    );
    let submitted = tool(
        &mut owner,
        &harness,
        "worker",
        2,
        "lab_submit",
        json!({"adopted_revision":1,"summary":"finished","artifacts":["result.txt"],"checks":["check"],"remaining_work":[]}),
    );
    assert_eq!(submitted["applied"], true);
    finish_usage(&harness, "main", 20, 0.1);
    finish_usage(&harness, "worker", 80, 0.2);
    tick(&mut owner, 3);
    assert_eq!(
        owner
            .conversation
            .reported_budget()
            .unwrap()
            .reported_tokens,
        100
    );
    assert_eq!(owner.state().unwrap().authorization.used_turns, 2);
    assert!(
        !owner
            .conversation
            .pending_for("main", None, 50)
            .unwrap()
            .is_empty()
    );
    let task = owner
        .application
        .task(&TaskId::new(dispatch["task_id"].as_str().unwrap()).unwrap())
        .unwrap();
    assert_eq!(task.task.submissions().len(), 1);
    assert_eq!(task.task.status(), TaskStatus::AwaitingReview);
    grant(&mut owner, "more", limits(Some(101), None));
    tick(&mut owner, 3);
    assert_eq!(owner.state().unwrap().authorization.used_turns, 3);
    owner.shutdown().unwrap();
}

#[test]
fn fine_summary_round_obeys_the_same_reported_guard() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner_factory(Box::new(SummaryFactory(harness.clone())));
    configured(
        &mut owner,
        AgentRuntime::Claude,
        AgentRuntime::Claude,
        ControlMode::Fine,
    );
    grant(&mut owner, "limit", limits(Some(30), None));
    owner
        .send("start", owner.state().unwrap().version, "start")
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
        .approve("approval", dispatch["approval_id"].as_str().unwrap(), true)
        .unwrap();
    tick(&mut owner, 3);
    worker_reports(&mut owner, &harness, 2);
    finish_usage(&harness, "main", 20, 0.1);
    finish_usage(&harness, "worker", 10, 0.1);
    tick(&mut owner, 3);
    assert_eq!(owner.state().unwrap().authorization.used_turns, 2);
    assert!(owner.summary_reports().unwrap().is_empty());
    grant(&mut owner, "more", limits(Some(31), None));
    tick(&mut owner, 3);
    assert_eq!(owner.state().unwrap().authorization.used_turns, 3);
    let main = harness.peer("main");
    let main = main.lock().unwrap();
    assert!(!main.context.as_ref().unwrap().summary_only);
    assert_eq!(main.turns.len(), 2);
    drop(main);
    owner.shutdown().unwrap();
}

#[test]
fn unknown_usage_needs_explicit_metric_removal_and_extra_budget_does_not_resume() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    grant(&mut owner, "cost-limit", limits(None, Some("1")));
    owner
        .send("start", owner.state().unwrap().version, "start")
        .unwrap();
    tick(&mut owner, 3);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    owner
        .send("queued", owner.state().unwrap().version, "kept queued")
        .unwrap();
    grant(&mut owner, "more-money", limits(None, Some("100")));
    tick(&mut owner, 2);
    assert_eq!(owner.state().unwrap().authorization.used_turns, 1);
    assert_eq!(
        owner.conversation.reported_budget().unwrap().blockers,
        [BudgetBlocker::CostUsageUnknown]
    );
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    grant(&mut owner, "clear", ReportedBudgetLimits::default());
    tick(&mut owner, 2);
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    assert_eq!(owner.state().unwrap().authorization.used_turns, 1);
    assert_eq!(
        owner.conversation.message("queued").unwrap().delivery,
        MessageDelivery::Queued
    );
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 2);
    assert_eq!(owner.state().unwrap().authorization.used_turns, 2);
    owner.shutdown().unwrap();
}

#[test]
fn cold_recovery_cannot_bypass_unknown_reported_usage() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    grant(&mut owner, "limit", limits(Some(100), None));
    owner
        .send("start", owner.state().unwrap().version, "start")
        .unwrap();
    tick(&mut owner, 3);
    let session = owner
        .state()
        .unwrap()
        .coordinator
        .unwrap()
        .session_id
        .unwrap();
    harness
        .peer("main")
        .lock()
        .unwrap()
        .events
        .push_back(ChannelEvent::ProcessExited(ProcessExit {
            success: true,
            code: Some(0),
        }));
    tick(&mut owner, 2);
    assert_eq!(
        owner
            .conversation
            .reported_budget()
            .unwrap()
            .unknown_token_turns,
        1
    );
    let version = owner.state().unwrap().version;
    assert_eq!(
        owner.recover("legacy-recover", version, &session, true, true),
        Err(CollaborationError::BudgetUsageUnknown)
    );
    assert_eq!(
        owner.recover_session(
            "recover",
            version,
            SessionRecoveryRequest {
                session_id: session,
                action: RecoveryAction::ResumeOriginal,
                process_stopped: true,
                effects_checked: true,
                reason: "synthetic prior process is gone".into()
            }
        ),
        Err(CollaborationError::BudgetUsageUnknown)
    );
    assert_eq!(owner.state().unwrap().version, version);
    owner.shutdown().unwrap();
}

#[test]
fn unpriced_codex_turn_blocks_other_runtime_until_user_opts_in_without_resuming_pause() {
    let fixture = Fixture::new();
    let harness = Harness::default();
    let mut owner = fixture.owner(harness.clone());
    configured(
        &mut owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    grant(&mut owner, "cost-limit", limits(None, Some("1")));
    owner
        .send("start", owner.state().unwrap().version, "start")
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
    tick(&mut owner, 3);
    assert_eq!(owner.state().unwrap().authorization.used_turns, 2);
    harness.finish("main", ChannelTurnOutcome::Completed);
    tick(&mut owner, 2);
    let status = owner.conversation.reported_budget().unwrap();
    assert_eq!(status.blockers, [BudgetBlocker::CostUsageUnknown]);
    assert_eq!(
        status.unpriced_sources[0].runtime,
        Some(AgentRuntime::Codex)
    );
    finish_usage(&harness, "worker", 2, 0.01);
    tick(&mut owner, 2);
    owner
        .send_worker(
            "worker-next",
            dispatch["task_id"].as_str().unwrap(),
            dispatch["run_id"].as_str().unwrap(),
            "continue",
        )
        .unwrap();
    tick(&mut owner, 2);
    assert_eq!(harness.peer("worker").lock().unwrap().turns.len(), 1);
    owner
        .control("pause", owner.state().unwrap().version, "pause")
        .unwrap();
    let mut allow = limits(None, Some("1"));
    allow.allow_unpriced = true;
    grant(&mut owner, "allow-unpriced", allow);
    tick(&mut owner, 2);
    assert_eq!(owner.state().unwrap().control, LabControl::Paused);
    assert_eq!(harness.peer("worker").lock().unwrap().turns.len(), 1);
    owner
        .control("resume", owner.state().unwrap().version, "resume")
        .unwrap();
    tick(&mut owner, 3);
    assert_eq!(harness.peer("worker").lock().unwrap().turns.len(), 2);
    owner.shutdown().unwrap();
}
