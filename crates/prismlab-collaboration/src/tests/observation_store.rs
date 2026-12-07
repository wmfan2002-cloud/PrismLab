use super::*;
use crate::{AgentRuntime, ChannelAttribution, LaunchObservation};
use rusqlite::Connection;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(1);

struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "prismlab-observation-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn db(&self) -> PathBuf {
        self.0.join("collaboration.sqlite")
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        // This unique directory and its children are created solely here.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn observation(attempt: &str, session: &str) -> AttemptObservation {
    AttemptObservation {
        observed_effort: None,
        attempt_id: attempt.into(),
        session_id: session.into(),
        instance_id: "main".into(),
        runtime: AgentRuntime::Codex,
        runtime_version: "codex-cli 0.163.0".into(),
        task_id: None,
        run_id: None,
        resumed: false,
        launch: LaunchObservation {
            requested_effort: None,
            source_kind: "direct_local".into(),
            attribution: ChannelAttribution::LabChannel,
            channel_id: Some("research".into()),
            channel_version: Some(3),
            channel_label: Some("Research".into()),
            provider_label: Some("Vendor".into()),
            protocol: Some("openai-responses".into()),
            base_host: Some("vendor.example".into()),
            channel_model: Some("model-a".into()),
            requested_model: None,
            requested_provider: None,
            registered_resume_provider: None,
            extra_headers_configured: None,
        },
        observed_at_ms: Some(10),
        confirmed: false,
        observed_model: None,
        observed_provider: None,
        confirmed_at_ms: None,
        tool_evidence: None,
        header_capture: None,
    }
}

#[test]
fn reasoning_observation_keeps_requested_observed_and_legacy_unknown_distinct() {
    let dir = Dir::new();
    let mut store = ConversationStore::open(&dir.db(), "project").unwrap();
    let mut first = observation("requested", "session");
    first.launch.requested_effort = Some("high".into());
    store.record_attempt(&first).unwrap();
    store
        .confirm_attempt_with_effort("requested", Some("model"), None, None, Some(20))
        .unwrap();
    store
        .confirm_attempt_with_effort("requested", Some("later"), None, Some("high"), Some(30))
        .unwrap();
    let mut second = observation("native", "session");
    second.resumed = true;
    store.record_attempt(&second).unwrap();
    store
        .confirm_attempt_with_effort("native", Some("model"), None, Some("low"), Some(40))
        .unwrap();
    drop(store);
    let store = ConversationStore::open(&dir.db(), "project").unwrap();
    let first = store.attempt_observation("requested").unwrap().unwrap();
    assert_eq!(first.launch.requested_effort.as_deref(), Some("high"));
    assert_eq!(
        first.observed_effort, None,
        "missing report is never filled with the request or later handshake"
    );
    let second = store.attempt_observation("native").unwrap().unwrap();
    assert_eq!(second.launch.requested_effort, None);
    assert_eq!(second.observed_effort.as_deref(), Some("low"));
    let mut old = serde_json::to_value(second).unwrap();
    old.as_object_mut().unwrap().remove("observed_effort");
    old["launch"]
        .as_object_mut()
        .unwrap()
        .remove("requested_effort");
    let decoded: AttemptObservation = serde_json::from_value(old).unwrap();
    assert_eq!(decoded.observed_effort, None);
    assert_eq!(decoded.launch.requested_effort, None);
}

#[test]
fn tool_evidence_is_additive_exact_run_scoped_and_survives_reopen() {
    use prismlab_host::{LabBridgeProjection, LaunchToolProjection, NativeToolProjection};
    use prismlab_runtime::codex::McpStartupStatus;
    let dir = Dir::new();
    let mut store = ConversationStore::open(&dir.db(), "project").unwrap();
    let mut worker = observation("a1", "worker-session");
    worker.task_id = Some("task".into());
    worker.run_id = Some("run".into());
    store.record_attempt(&worker).unwrap();
    assert_eq!(store.run_tool_evidence("task", "run").unwrap(), None);
    let projection = LaunchToolProjection {
        lab_bridge: Some(LabBridgeProjection::Configured),
        external_mcp: Some(NativeToolProjection::Inherited),
        skills: Some(NativeToolProjection::Inherited),
    };
    let before = store.feed_rev().unwrap();
    assert!(
        store
            .record_tool_projection("a1", projection, Some(10))
            .unwrap()
    );
    assert_eq!(store.feed_rev().unwrap(), before + 1);
    assert!(
        !store
            .record_tool_projection("a1", LaunchToolProjection::default(), Some(20))
            .unwrap()
    );
    assert!(
        store
            .record_mcp_startup("a1", "docs", McpStartupStatus::Starting, Some(11))
            .unwrap()
    );
    assert!(
        store
            .record_mcp_startup("a1", "docs", McpStartupStatus::Ready, Some(12))
            .unwrap()
    );
    let rev = store.feed_rev().unwrap();
    assert!(
        !store
            .record_mcp_startup("a1", "docs", McpStartupStatus::Ready, Some(13))
            .unwrap()
    );
    assert_eq!(store.feed_rev().unwrap(), rev);
    store
        .record_lab_bridge_call("a1", "turn", "lab_task_status", Some(14))
        .unwrap();
    assert!(
        !store
            .record_lab_bridge_call("a1", "later-turn", "lab_submit", Some(15))
            .unwrap()
    );
    // Replaying the old launch must not erase later observations.
    store.record_attempt(&worker).unwrap();
    let evidence = store.run_tool_evidence("task", "run").unwrap().unwrap();
    let first = &evidence.attempts[0].evidence;
    assert_eq!(first.projection.as_ref().unwrap().configuration, projection);
    assert_eq!(
        first.mcp.as_ref().unwrap().servers[0].observed_at_ms,
        Some(12)
    );
    assert_eq!(
        first.lab_bridge_first_call.as_ref().unwrap().turn_id,
        "turn"
    );
    assert_eq!(first.skills, None);
    let mut cold = worker.clone();
    cold.attempt_id = "a2".into();
    cold.resumed = true;
    store.record_attempt(&cold).unwrap();
    let mut other = worker.clone();
    other.attempt_id = "other".into();
    other.task_id = Some("other-task".into());
    store.record_attempt(&other).unwrap();
    store
        .record_mcp_startup("other", "other-docs", McpStartupStatus::Failed, Some(20))
        .unwrap();
    store
        .record_attempt(&observation("coordinator", "main"))
        .unwrap();
    store
        .record_mcp_startup(
            "coordinator",
            "main-docs",
            McpStartupStatus::Ready,
            Some(20),
        )
        .unwrap();
    drop(store);
    let store = ConversationStore::open(&dir.db(), "project").unwrap();
    let current = store.run_tool_evidence("task", "run").unwrap().unwrap();
    assert_eq!(current.attempts.len(), 2);
    assert_eq!(current.attempts[0], evidence.attempts[0]);
    assert_eq!(current.attempts[1].attempt_id, "a2");
    assert!(current.attempts[1].resumed);
    assert_eq!(
        current.attempts[1].evidence,
        crate::AttemptToolEvidence::default()
    );
    assert_eq!(store.run_tool_evidence("task", "other-run").unwrap(), None);
}

#[test]
fn historical_attempts_and_invalid_names_cannot_gain_invented_tool_facts() {
    use prismlab_runtime::codex::McpStartupStatus;
    let dir = Dir::new();
    let mut store = ConversationStore::open(&dir.db(), "project").unwrap();
    let mut old = serde_json::to_value(observation("old", "session")).unwrap();
    old.as_object_mut().unwrap().remove("tool_evidence");
    let decoded: AttemptObservation = serde_json::from_value(old).unwrap();
    assert!(decoded.tool_evidence.is_none());
    store.record_attempt(&decoded).unwrap();
    let rev = store.feed_rev().unwrap();
    assert!(
        !store
            .record_mcp_startup("missing", "docs", McpStartupStatus::Ready, None)
            .unwrap()
    );
    assert!(
        !store
            .record_tool_projection("missing", Default::default(), None)
            .unwrap()
    );
    for name in ["", "bad\nname", "https://private.example/key"] {
        assert_eq!(
            store.record_mcp_startup("old", name, McpStartupStatus::Ready, None),
            Err(E::InvalidInput)
        );
    }
    assert_eq!(store.feed_rev().unwrap(), rev);
    assert!(
        store
            .attempt_observation("old")
            .unwrap()
            .unwrap()
            .tool_evidence
            .is_none()
    );
    assert_eq!(
        store.run_tool_evidence("bad task", "run"),
        Err(E::InvalidInput)
    );
}

#[test]
fn mcp_reports_are_bounded_and_existing_servers_can_still_change() {
    use prismlab_runtime::codex::McpStartupStatus;
    let dir = Dir::new();
    let mut store = ConversationStore::open(&dir.db(), "project").unwrap();
    store
        .record_attempt(&observation("attempt", "session"))
        .unwrap();
    for i in 0..128 {
        assert!(
            store
                .record_mcp_startup(
                    "attempt",
                    &format!("server-{i}"),
                    McpStartupStatus::Starting,
                    None
                )
                .unwrap()
        );
    }
    let rev = store.feed_rev().unwrap();
    assert!(
        !store
            .record_mcp_startup("attempt", "overflow", McpStartupStatus::Ready, None)
            .unwrap()
    );
    assert_eq!(store.feed_rev().unwrap(), rev);
    assert!(
        store
            .record_mcp_startup("attempt", "server-0", McpStartupStatus::Cancelled, None)
            .unwrap()
    );
    let stored = store
        .attempt_observation("attempt")
        .unwrap()
        .unwrap()
        .tool_evidence
        .unwrap();
    assert_eq!(stored.mcp.as_ref().unwrap().servers.len(), 128);
    assert_eq!(
        stored.mcp.unwrap().servers[0].status,
        McpStartupStatus::Cancelled
    );
}

#[test]
fn pi_skills_persist_unknown_empty_and_failed_per_attempt_without_reusing_history() {
    use prismlab_host::{NativeSkillsFailure, NativeSkillsReport};
    let dir = Dir::new();
    let mut store = ConversationStore::open(&dir.db(), "project").unwrap();
    let mut record = observation("first", "pi-session");
    record.runtime = AgentRuntime::Catalog("pi".into());
    record.task_id = Some("task".into());
    record.run_id = Some("run".into());
    store.record_attempt(&record).unwrap();
    assert!(store.run_tool_evidence("task", "run").unwrap().is_none());
    let empty = NativeSkillsReport::Reported {
        entries: vec![],
        truncated: false,
    };
    let rev = store.feed_rev().unwrap();
    assert!(
        store
            .record_pi_skills("first", empty.clone(), Some(30))
            .unwrap()
    );
    assert_eq!(store.feed_rev().unwrap(), rev + 1);
    let failure = NativeSkillsReport::Failed {
        reason: NativeSkillsFailure::Timeout,
    };
    assert!(
        !store
            .record_pi_skills("first", failure.clone(), Some(40))
            .unwrap()
    );
    assert_eq!(store.feed_rev().unwrap(), rev + 1);
    record.attempt_id = "cold".into();
    record.resumed = true;
    store.record_attempt(&record).unwrap();
    let unknown = store.run_tool_evidence("task", "run").unwrap().unwrap();
    assert!(unknown.attempts[1].evidence.skills.is_none());
    assert!(
        store
            .record_pi_skills("cold", failure.clone(), Some(50))
            .unwrap()
    );
    assert!(
        !store
            .record_pi_skills("missing", empty.clone(), Some(60))
            .unwrap()
    );
    assert_eq!(
        store.record_pi_skills("bad attempt", empty, None),
        Err(E::InvalidInput)
    );
    drop(store);
    let store = ConversationStore::open(&dir.db(), "project").unwrap();
    let records = store.run_tool_evidence("task", "run").unwrap().unwrap();
    let first =
        serde_json::to_value(records.attempts[0].evidence.skills.as_ref().unwrap()).unwrap();
    assert_eq!(
        first,
        serde_json::json!({"source":"pi_get_commands","coverage":"command_catalog","observed_at_ms":30,"status":"reported","entries":[],"truncated":false})
    );
    assert_eq!(
        records.attempts[1].evidence.skills.as_ref().unwrap().report,
        failure
    );
    assert!(
        store
            .run_tool_evidence("other-task", "run")
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_v6_store_is_backed_up_and_its_older_attempts_read_as_unobserved() {
    let dir = Dir::new();
    drop(ConversationStore::open(&dir.db(), "project").unwrap());
    let db = Connection::open(dir.db()).unwrap();
    db.execute_batch(
        "DROP TABLE execution_control_records; DROP TABLE member_assignment_questions; DROP TABLE member_assignment_decisions; DROP TABLE member_assignment_sources; DROP TABLE cost_reservations; DROP TABLE run_usage_prices; DROP TABLE message_references; DROP TABLE material_evidence; DROP TABLE conversation_identity; DROP TABLE turn_errors; DROP TABLE attempt_observations; DELETE FROM conversation_migrations WHERE version>=7; PRAGMA user_version=6;",
    )
    .unwrap();
    drop(db);
    let mut store = ConversationStore::open(&dir.db(), "project").unwrap();
    let backup: String = store
        .connection
        .query_row(
            "SELECT backup_path FROM conversation_migrations WHERE version=7",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(backup.contains("schema-v6-backup"));
    let image = Connection::open(&backup).unwrap();
    assert_eq!(
        image
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        6
    );
    assert!(
        image
            .prepare("SELECT seq FROM attempt_observations")
            .is_err()
    );
    drop(image);
    // An attempt launched before v7 has no observation: unknown, not guessed.
    assert_eq!(store.attempt_observation("attempt-before").unwrap(), None);
    store
        .confirm_attempt("attempt-before", Some("model"), None, Some(1))
        .unwrap();
    assert_eq!(store.attempt_observation("attempt-before").unwrap(), None);
    store
        .record_attempt(&observation("attempt-after", "session"))
        .unwrap();
    store
        .record_attempt(&observation("attempt-later", "session"))
        .unwrap();
    store
        .record_attempt(&observation("attempt-other", "other"))
        .unwrap();
    let ids: Vec<_> = store
        .attempt_observations("session")
        .unwrap()
        .into_iter()
        .map(|record| record.attempt_id)
        .collect();
    assert_eq!(ids, ["attempt-after", "attempt-later"]);
    store
        .confirm_attempt("attempt-after", Some("line\nbreak"), Some("prismlab"), None)
        .unwrap();
    let confirmed = store.attempt_observation("attempt-after").unwrap().unwrap();
    assert!(confirmed.confirmed);
    assert_eq!(
        confirmed.observed_model, None,
        "an unbounded value is dropped"
    );
    assert_eq!(confirmed.observed_provider.as_deref(), Some("prismlab"));
    assert_eq!(confirmed.confirmed_at_ms, None);
    // Reopening a v7 store does not migrate or back up again.
    drop(store);
    let store = ConversationStore::open(&dir.db(), "project").unwrap();
    assert_eq!(
        store
            .connection
            .query_row(
                "SELECT count(*) FROM conversation_migrations WHERE version=7",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
        1
    );
    assert_eq!(store.attempt_observations("session").unwrap().len(), 2);
    assert_eq!(
        store.attempt_observations("bad id with spaces"),
        Err(E::InvalidInput)
    );
    drop(store);
    // A v7 store without its table is refused rather than recreated.
    let db = Connection::open(dir.db()).unwrap();
    db.execute_batch("DROP TABLE attempt_observations;")
        .unwrap();
    drop(db);
    assert!(matches!(
        ConversationStore::open(&dir.db(), "project"),
        Err(E::CorruptStore)
    ));
}
