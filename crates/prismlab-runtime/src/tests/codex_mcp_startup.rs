use super::*;
use serde_json::json;

fn frame() -> Value {
    json!({"method":"mcpServer/startupStatus/updated","params":{
        "threadId":"thread-1","name":"research_docs","status":"ready",
        "error":"PRIVATE_ERROR","env":{"token":"PRIVATE_TOKEN"}}})
}

#[test]
fn finite_status_and_identifiers_are_the_only_observation() {
    for (status, expected) in [
        ("starting", McpStartupStatus::Starting),
        ("ready", McpStartupStatus::Ready),
        ("failed", McpStartupStatus::Failed),
        ("cancelled", McpStartupStatus::Cancelled),
    ] {
        let mut value = frame();
        value["params"]["status"] = json!(status);
        let update = McpStartupUpdate::from_notification(&value).unwrap();
        assert_eq!(update.thread.as_str(), "thread-1");
        assert_eq!(update.name, "research_docs");
        assert_eq!(update.status, expected);
    }
}

#[test]
fn unowned_and_unbounded_reports_are_dropped() {
    for (field, bad) in [
        ("threadId", Value::Null),
        ("threadId", json!("")),
        ("name", json!("")),
        ("name", json!("x".repeat(129))),
        ("name", json!("https://private.example/token")),
        ("name", json!("line\nbreak")),
        ("status", json!("future")),
    ] {
        let mut value = frame();
        value["params"][field] = bad;
        assert!(McpStartupUpdate::from_notification(&value).is_none());
    }
    let mut value = frame();
    value["id"] = json!(3);
    assert!(McpStartupUpdate::from_notification(&value).is_none());
}
