use super::*;
use crate::{MessageAuthor, MessageKind};

fn store() -> ConversationStore {
    let connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch(
            "CREATE TABLE messages(seq INTEGER PRIMARY KEY,recipient TEXT,delivery TEXT,record TEXT);",
        )
        .unwrap();
    for (sequence, recipient, run, delivery) in [
        (1, "other", None, MessageDelivery::Queued),
        (2, "same", Some("worker-run"), MessageDelivery::Queued),
        (3, "same", None, MessageDelivery::Processed),
        (4, "same", None, MessageDelivery::Queued),
        (8, "same", None, MessageDelivery::Queued),
        (9, "same", Some("worker-run"), MessageDelivery::Queued),
        (12, "same", None, MessageDelivery::Queued),
    ] {
        let message = ChatMessage {
            id: format!("message-{sequence}"),
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: None,
            task_id: None,
            run_id: None,
            kind: MessageKind::Status,
            text: "Queued material".into(),
            delivery,
            turn_id: None,
            recipient: Some(recipient.into()),
            source_outbox: None,
            target_run: run.map(str::to_owned),
        };
        connection
            .execute(
                "INSERT INTO messages VALUES(?1,?2,?3,?4)",
                params![
                    sequence,
                    recipient,
                    delivery_name(delivery),
                    encode(&message).unwrap()
                ],
            )
            .unwrap();
    }
    ConversationStore {
        connection,
        project: "project".into(),
        store_id: "pending-store".into(),
        reopened: false,
        lab_cache: Default::default(),
        last_activity_at_ms: Default::default(),
        activity_write_count: Default::default(),
        activity_data_version: Default::default(),
    }
}

#[test]
fn cursor_pages_keep_recipient_run_delivery_and_order_before_the_limit() {
    let store = store();
    let first = store.pending_for("same", None, 2).unwrap();
    assert_eq!(
        first.iter().map(|m| m.sequence).collect::<Vec<_>>(),
        vec![4, 8]
    );
    let second = store.pending_for_after("same", None, Some(8), 2).unwrap();
    assert_eq!(
        second.iter().map(|m| m.sequence).collect::<Vec<_>>(),
        vec![12]
    );
    assert_eq!(
        store.pending_for_after("same", None, Some(4), 1).unwrap()[0].sequence,
        8
    );
    assert_eq!(
        store
            .pending_for_after("same", Some("worker-run"), Some(2), 1)
            .unwrap()[0]
            .sequence,
        9
    );
    assert!(
        store
            .pending_for_after("same", None, Some(12), 256)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .pending_for_after("other", None, Some(1), 256)
            .unwrap()
            .is_empty()
    );
    // Reading further pages never consumes the first page.
    assert_eq!(store.pending_for("same", None, 2).unwrap(), first);
}

#[test]
fn pending_presence_uses_the_same_recipient_run_and_delivery_without_decoding_text() {
    let store = store();
    for (recipient, run) in [
        ("same", None),
        ("same", Some("worker-run")),
        ("other", None),
        ("other", Some("worker-run")),
        ("missing", None),
    ] {
        assert_eq!(
            store.has_pending_for(recipient, run).unwrap(),
            !store.pending_for(recipient, run, 1).unwrap().is_empty()
        );
    }
    store
        .connection
        .execute(
            "UPDATE messages SET record=json_set(record,'$.text',json('{}')) WHERE seq=4",
            [],
        )
        .unwrap();
    assert!(store.pending_for("same", None, 1).is_err());
    assert!(store.has_pending_for("same", None).unwrap());
    store.connection.execute("UPDATE messages SET delivery='processed' WHERE recipient='same' AND json_extract(record,'$.target_run') IS NULL", []).unwrap();
    assert!(!store.has_pending_for("same", None).unwrap());
    assert!(store.has_pending_for("same", Some("worker-run")).unwrap());
}

#[test]
fn cursor_and_page_size_bounds_are_checked_before_sql() {
    let store = store();
    for limit in [0, 257] {
        assert_eq!(store.pending_for("same", None, limit), Err(E::InvalidInput));
        assert_eq!(
            store.pending_for_after("same", None, Some(4), limit),
            Err(E::InvalidInput)
        );
    }
    for after in [i64::MAX as u64 + 1, u64::MAX] {
        assert_eq!(
            store.pending_for_after("same", None, Some(after), 1),
            Err(E::InvalidInput)
        );
    }
    assert!(
        store
            .pending_for_after("same", None, Some(i64::MAX as u64), 256)
            .unwrap()
            .is_empty()
    );
}
