use super::*;
#[test]
fn evidence_v10_migration_keeps_journal_and_refuses_missing_current_table() {
    let root = std::env::temp_dir().join(crate::fresh_id("prismlab-evidence-migration-").unwrap());
    std::fs::create_dir(&root).unwrap();
    let path = root.join("conversation.sqlite");
    {
        let mut store = ConversationStore::open(&path, "project").unwrap();
        store
            .begin_tool("unfinished", &serde_json::json!({"original":true}))
            .unwrap();
        store.connection.execute_batch("DROP TABLE execution_control_records; DROP TABLE member_assignment_questions; DROP TABLE member_assignment_decisions; DROP TABLE member_assignment_sources; DROP TABLE cost_reservations; DROP TABLE run_usage_prices; DROP TABLE message_references; DROP TABLE material_evidence; DELETE FROM conversation_migrations WHERE version>=11; PRAGMA user_version=10;").unwrap();
    }
    {
        let mut store = ConversationStore::open(&path, "project").unwrap();
        assert!(
            store
                .begin_tool("unfinished", &serde_json::json!({"original":true}))
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .material_evidence(Default::default())
                .unwrap()
                .items
                .is_empty()
        );
        let backup: String = store
            .connection
            .query_row(
                "SELECT backup_path FROM conversation_migrations WHERE version=11",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let previous = rusqlite::Connection::open(backup).unwrap();
        assert_eq!(
            previous
                .pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))
                .unwrap(),
            10
        );
        assert!(
            previous
                .prepare("SELECT seq FROM material_evidence")
                .is_err()
        );
        store
            .connection
            .execute_batch("DROP TABLE material_evidence")
            .unwrap();
    }
    assert!(matches!(
        ConversationStore::open(&path, "project"),
        Err(E::CorruptStore)
    ));
    std::fs::remove_dir_all(root).unwrap();
}
