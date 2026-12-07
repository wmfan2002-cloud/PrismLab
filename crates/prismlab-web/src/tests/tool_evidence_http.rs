use super::*;
use prismlab_collaboration::{
    AgentRuntime, AttemptObservation, AttemptToolEvidence, LabBridgeCall, LaunchObservation,
};
use prismlab_host::{LabBridgeProjection, LaunchToolProjection, NativeToolProjection};
use prismlab_runtime::codex::McpStartupStatus;

#[tokio::test]
async fn task_run_http_keeps_selection_projection_native_report_and_call_separate() {
    let fixture = Fixture::new();
    let mut app = Application::new(fixture.database(), SeedPolicy);
    seed_run(&mut app, "tools");
    seed_run(&mut app, "legacy");
    drop(app);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    let (_, before) = request(&server, "GET", "/api/v1/tasks/tools", Value::Null).await;
    assert!(before["runs"][0]["tool_evidence"].is_null());
    {
        let mut owner = server.state.owned.lock().unwrap();
        let observation = AttemptObservation {
            observed_effort: None,
            attempt_id: "tool-attempt".into(),
            session_id: "worker-session".into(),
            instance_id: "worker".into(),
            runtime: AgentRuntime::Codex,
            runtime_version: "synthetic-1".into(),
            task_id: Some("tools".into()),
            run_id: Some("run-tools".into()),
            resumed: false,
            launch: LaunchObservation::default(),
            observed_at_ms: Some(1),
            confirmed: true,
            observed_model: None,
            observed_provider: None,
            confirmed_at_ms: Some(2),
            tool_evidence: Some(AttemptToolEvidence {
                lab_bridge_first_call: Some(LabBridgeCall {
                    tool: "lab_task_status".into(),
                    turn_id: "turn".into(),
                    observed_at_ms: Some(5),
                }),
                ..Default::default()
            }),
            header_capture: None,
        };
        owner.conversation.record_attempt(&observation).unwrap();
        owner
            .conversation
            .record_tool_projection(
                "tool-attempt",
                LaunchToolProjection {
                    lab_bridge: Some(LabBridgeProjection::Configured),
                    external_mcp: Some(NativeToolProjection::Inherited),
                    skills: Some(NativeToolProjection::Inherited),
                },
                Some(2),
            )
            .unwrap();
        owner
            .conversation
            .record_mcp_startup("tool-attempt", "docs", McpStartupStatus::Ready, Some(4))
            .unwrap();
        let mut newer = observation.clone();
        newer.attempt_id = "cold-attempt".into();
        newer.resumed = true;
        newer.tool_evidence = None;
        owner.conversation.record_attempt(&newer).unwrap();
        let mut coordinator = observation;
        coordinator.attempt_id = "main-attempt".into();
        coordinator.task_id = None;
        coordinator.run_id = None;
        owner.conversation.record_attempt(&coordinator).unwrap();
    }
    let (status, detail) = request(&server, "GET", "/api/v1/tasks/tools", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let run = &detail["runs"][0];
    assert_eq!(
        run["execution_snapshot"],
        before["runs"][0]["execution_snapshot"]
    );
    let attempts = run["tool_evidence"]["attempts"].as_array().unwrap();
    assert_eq!(attempts.len(), 2);
    assert_eq!(
        attempts[0]["projection"],
        json!({"source":"lab_launch","lab_bridge":"configured","external_mcp":"inherited","skills":"inherited","observed_at_ms":2})
    );
    assert_eq!(
        attempts[0]["mcp"],
        json!({"source":"codex_startup_status","coverage":"reported_only","servers":[{"name":"docs","status":"ready","observed_at_ms":4}]})
    );
    assert!(attempts[0]["skills"].is_null());
    assert_eq!(
        attempts[0]["lab_bridge_first_call"]["tool"],
        "lab_task_status"
    );
    assert_eq!(attempts[1]["attempt_id"], "cold-attempt");
    assert_eq!(attempts[1]["resumed"], true);
    for field in ["projection", "mcp", "skills", "lab_bridge_first_call"] {
        assert!(
            attempts[1][field].is_null(),
            "new attempt must not borrow {field}"
        );
    }
    let (_, legacy) = request(&server, "GET", "/api/v1/tasks/legacy", Value::Null).await;
    assert!(legacy["runs"][0]["tool_evidence"].is_null());
}

#[tokio::test]
async fn pi_skills_http_preserves_listed_empty_failure_and_unknown_attempts() {
    use prismlab_host::{
        NativeSkillEntry, NativeSkillScope, NativeSkillsFailure, NativeSkillsReport,
    };
    let fixture = Fixture::new();
    let mut app = Application::new(fixture.database(), SeedPolicy);
    seed_run(&mut app, "pi-skills");
    drop(app);
    let server = LocalServer::bind(fixture.config()).await.unwrap();
    {
        let mut owner = server.state.owned.lock().unwrap();
        for (attempt, report) in [
            (
                "listed",
                Some(NativeSkillsReport::Reported {
                    entries: vec![NativeSkillEntry {
                        name: "review".into(),
                        scope: Some(NativeSkillScope::Project),
                        origin: None,
                    }],
                    truncated: true,
                }),
            ),
            (
                "empty",
                Some(NativeSkillsReport::Reported {
                    entries: vec![],
                    truncated: false,
                }),
            ),
            (
                "failed",
                Some(NativeSkillsReport::Failed {
                    reason: NativeSkillsFailure::InvalidResponse,
                }),
            ),
            ("unknown", None),
        ] {
            owner
                .conversation
                .record_attempt(&AttemptObservation {
                    observed_effort: None,
                    attempt_id: attempt.into(),
                    session_id: "pi-session".into(),
                    instance_id: "worker".into(),
                    runtime: AgentRuntime::Catalog("pi".into()),
                    runtime_version: "synthetic".into(),
                    task_id: Some("pi-skills".into()),
                    run_id: Some("run-pi-skills".into()),
                    resumed: attempt != "listed",
                    launch: LaunchObservation::default(),
                    observed_at_ms: Some(1),
                    confirmed: true,
                    observed_model: None,
                    observed_provider: None,
                    confirmed_at_ms: Some(2),
                    tool_evidence: None,
                    header_capture: None,
                })
                .unwrap();
            if let Some(report) = report {
                owner
                    .conversation
                    .record_pi_skills(attempt, report, Some(3))
                    .unwrap();
            }
        }
    }
    let (status, detail) = request(&server, "GET", "/api/v1/tasks/pi-skills", Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    let attempts = detail["runs"][0]["tool_evidence"]["attempts"]
        .as_array()
        .unwrap();
    assert_eq!(attempts.len(), 4);
    assert_eq!(
        attempts[0]["skills"],
        json!({"source":"pi_get_commands","coverage":"command_catalog","observed_at_ms":3,"status":"reported","entries":[{"name":"review","scope":"project","origin":null}],"truncated":true})
    );
    assert_eq!(attempts[1]["skills"]["status"], "reported");
    assert_eq!(attempts[1]["skills"]["entries"], json!([]));
    assert_eq!(attempts[1]["skills"]["truncated"], false);
    assert_eq!(
        attempts[2]["skills"],
        json!({"source":"pi_get_commands","coverage":"command_catalog","observed_at_ms":3,"status":"failed","reason":"invalid_response"})
    );
    assert!(attempts[3]["skills"].is_null());
    assert!(
        attempts
            .iter()
            .all(|attempt| attempt["lab_bridge_first_call"].is_null())
    );
}
