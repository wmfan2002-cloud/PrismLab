use super::*;
use crate::{ChatTurn, TurnState};
use prismlab_host::{TurnErrorCategory, TurnErrorSource};
use rusqlite::Connection;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(1);
const HIDDEN: &str = crate::activity::HIDDEN;

struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "prismlab-turn-error-{}-{}",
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

fn native(message: Option<&str>) -> NativeTurnError {
    NativeTurnError {
        code: "codex_turn_failed",
        category: TurnErrorCategory::ModelUnavailable,
        source: TurnErrorSource::Native,
        message: message.map(str::to_owned),
        truncated: false,
    }
}

fn begin(store: &mut ConversationStore, id: &str, session: &str) {
    let input = format!("{id}-input");
    store
        .append(ChatMessage {
            id: input.clone(),
            sequence: 0,
            author: MessageAuthor::User,
            instance_id: None,
            task_id: None,
            run_id: None,
            kind: MessageKind::Text,
            text: "input".into(),
            delivery: MessageDelivery::Queued,
            turn_id: None,
            recipient: Some("main".into()),
            source_outbox: None,
            target_run: None,
        })
        .unwrap();
    store
        .begin_turn(&ChatTurn {
            id: id.into(),
            instance_id: "main".into(),
            session_id: session.into(),
            attempt_id: "attempt".into(),
            role: MessageAuthor::Coordinator,
            task_id: None,
            run_id: None,
            revision: None,
            messages: vec![input],
            redelivered: vec![],
            continuation_of: None,
            auto_continued_by: None,
            state: TurnState::Writing,
            native_turn_id: None,
            summary_only: false,
            last_activity_at_ms: None,
            context: None,
        })
        .unwrap();
}

#[test]
fn the_redaction_exit_hides_credentials_line_by_line() {
    let text = [
        "my-workbuddy-free: 非法模型 (invalid_request_error)",
        "Authorization: Bearer abc.def",
        "refresh token expired",
        "proxy https://user:pw@proxy.example/x failed",
        "callback https://host/cb?key=1 failed",
        "OPENAI_API_KEY=abc",
        "key sk-abcdefghijklmnopqrst rejected",
        "-----BEGIN PRIVATE KEY-----",
        "MIIEvQ",
        "-----END PRIVATE KEY-----",
        "tab\tkept\u{7}",
    ]
    .join("\n");
    let error = TurnError::from_native(&native(Some(&text)));
    let lines = error
        .message
        .as_deref()
        .unwrap()
        .lines()
        .collect::<Vec<_>>();
    assert_eq!(
        lines[0],
        "my-workbuddy-free: 非法模型 (invalid_request_error)"
    );
    assert!(lines[1..10].iter().all(|line| *line == HIDDEN), "{lines:?}");
    assert_eq!(lines[10], "tab\tkept");
    assert_eq!(
        (
            error.code.as_str(),
            error.category.as_str(),
            error.source.as_str(),
            error.truncated
        ),
        ("codex_turn_failed", "model_unavailable", "native", false)
    );
}

#[test]
fn the_display_bound_cuts_after_redaction_and_marks_truncation() {
    let text = "模型".repeat(1000);
    let error = TurnError::from_native(&native(Some(&text)));
    let message = error.message.unwrap();
    assert!(message.len() <= TURN_ERROR_MESSAGE_MAX);
    assert!(text.starts_with(&message));
    assert!(error.truncated);
    // The host's own bound is carried over.
    let mut bounded = native(Some("short"));
    bounded.truncated = true;
    assert!(TurnError::from_native(&bounded).truncated);
    // No usable text stays absent rather than an empty string.
    assert_eq!(TurnError::from_native(&native(Some(" \n "))).message, None);
    assert_eq!(TurnError::from_native(&native(None)).message, None);
}

#[test]
fn the_coordinator_feedback_names_the_code_category_and_reason() {
    let error = TurnError::from_native(&native(Some("模型 x 不存在")));
    let text = error.feedback("exec-a", None);
    assert!(text.contains("执行者 exec-a"));
    assert!(text.contains("codex_turn_failed"));
    assert!(text.contains("model_unavailable / 模型不可用"));
    assert!(text.contains("来自原生终态，已脱敏）：\n模型 x 不存在"));
    assert!(text.contains("按用户规则与已有授权处理失败原因，再决定继续或改派。"));
    let mut truncated = error.clone();
    truncated.truncated = true;
    truncated.source = "stderr".into();
    let text = truncated.feedback("exec-a", None);
    assert!(text.contains("来自进程错误输出，已脱敏、已截断"));
    for (category, label) in [
        ("auth_required", "需要登录或认证"),
        ("quota_exceeded", "额度不足"),
        ("rate_limited", "请求过于频繁"),
        ("upstream_transient", "上游暂时不可用"),
        ("other", "其他"),
    ] {
        let mut error = error.clone();
        error.category = category.into();
        error.message = None;
        let text = error.feedback("exec-a", None);
        assert!(text.contains(label) && text.contains("原生未提供原因"));
    }
}

#[test]
fn a_reason_is_stored_once_for_an_active_turn_and_bumps_its_revision() {
    let dir = Dir::new();
    let mut store = ConversationStore::open(&dir.db(), "project").unwrap();
    begin(&mut store, "turn-1", "session-a");
    let error = TurnError::from_native(&native(Some("reason")));
    let before = store.feed_rev().unwrap();
    assert!(store.save_turn_error("turn-1", &error).unwrap());
    assert!(store.feed_rev().unwrap() > before);
    let after = store.feed_rev().unwrap();
    let other = TurnError::from_native(&native(Some("second")));
    assert!(!store.save_turn_error("turn-1", &other).unwrap());
    assert_eq!(store.feed_rev().unwrap(), after);
    assert_eq!(store.turn_error("turn-1").unwrap(), Some(error));
    assert!(store.latest_turn_failed("session-a").unwrap());
    // A later turn of the session without a reason is the latest one.
    store
        .update_turn("turn-1", TurnState::Failed, None)
        .unwrap();
    begin(&mut store, "turn-2", "session-a");
    assert!(!store.latest_turn_failed("session-a").unwrap());
    assert!(!store.latest_turn_failed("missing").unwrap());
    assert_eq!(store.turn_error("turn-2").unwrap(), None);
    // An ended turn takes no new reason.
    store
        .update_turn("turn-2", TurnState::Completed, None)
        .unwrap();
    assert!(!store.save_turn_error("turn-2", &other).unwrap());
    assert!(matches!(
        store.save_turn_error("missing", &other),
        Err(E::NotFound)
    ));
    assert!(matches!(store.turn_error("missing"), Err(E::NotFound)));
    assert!(matches!(store.turn_error(""), Err(E::InvalidInput)));
    drop(store);
    let store = ConversationStore::open(&dir.db(), "project").unwrap();
    assert!(store.turn_error("turn-1").unwrap().is_some());
}

#[test]
fn v7_databases_are_backed_up_before_the_reason_table_is_added() {
    let dir = Dir::new();
    drop(ConversationStore::open(&dir.db(), "project").unwrap());
    let db = Connection::open(dir.db()).unwrap();
    db.execute_batch(
        "DROP TABLE execution_control_records; DROP TABLE member_assignment_questions; DROP TABLE member_assignment_decisions; DROP TABLE member_assignment_sources; DROP TABLE cost_reservations; DROP TABLE run_usage_prices; DROP TABLE message_references; DROP TABLE material_evidence; DROP TABLE conversation_identity; DROP TABLE turn_errors; DELETE FROM conversation_migrations WHERE version>=8; PRAGMA user_version=7;",
    )
    .unwrap();
    drop(db);
    let store = ConversationStore::open(&dir.db(), "project").unwrap();
    let backup: String = store
        .connection
        .query_row(
            "SELECT backup_path FROM conversation_migrations WHERE version=8",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(backup.contains("schema-v7-backup"));
    let old = Connection::open(&backup).unwrap();
    assert_eq!(
        old.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        7
    );
    assert!(old.prepare("SELECT turn FROM turn_errors").is_err());
    drop(old);
    drop(store);
    // A v8 marker without its table is not silently repaired.
    let db = Connection::open(dir.db()).unwrap();
    db.execute_batch("DROP TABLE turn_errors").unwrap();
    drop(db);
    assert!(matches!(
        ConversationStore::open(&dir.db(), "project"),
        Err(E::CorruptStore)
    ));
}
