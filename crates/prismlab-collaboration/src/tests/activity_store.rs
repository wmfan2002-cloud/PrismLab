use super::*;
use crate::{ChatTurn, LabState, MessageDelivery, MessageKind, TurnState, activity::ActivityEntry};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(1);

struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "prismlab-feed-{}-{}",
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

fn open() -> (Dir, ConversationStore) {
    let dir = Dir::new();
    let store = ConversationStore::open(&dir.db(), "project").unwrap();
    (dir, store)
}

fn message(id: &str, author: MessageAuthor, recipient: Option<&str>) -> ChatMessage {
    ChatMessage {
        id: id.into(),
        sequence: 0,
        author,
        instance_id: None,
        task_id: None,
        run_id: None,
        kind: MessageKind::Text,
        text: format!("text of {id}"),
        delivery: if recipient.is_some() {
            MessageDelivery::Queued
        } else {
            MessageDelivery::Processed
        },
        turn_id: None,
        recipient: recipient.map(str::to_owned),
        source_outbox: None,
        target_run: None,
    }
}

fn turn(id: &str, instance: &str, role: MessageAuthor, run: Option<&str>) -> ChatTurn {
    ChatTurn {
        id: id.into(),
        instance_id: instance.into(),
        session_id: format!("session-{id}"),
        attempt_id: "attempt".into(),
        role,
        task_id: run.map(|_| "task-1".into()),
        run_id: run.map(str::to_owned),
        revision: run.map(|_| 1),
        messages: vec![format!("{id}-input")],
        redelivered: vec![],
        continuation_of: None,
        auto_continued_by: None,
        state: TurnState::Writing,
        native_turn_id: None,
        summary_only: false,
        last_activity_at_ms: None,
        context: None,
    }
}

/// Queues the turn's input and starts it, as the scheduler does.
fn begin(store: &mut ConversationStore, turn: &ChatTurn) {
    let mut input = message(
        &turn.messages[0],
        MessageAuthor::User,
        Some(&turn.instance_id),
    );
    input.task_id = turn.task_id.clone();
    input.run_id = turn.run_id.clone();
    store.append(input).unwrap();
    store.begin_turn(turn).unwrap();
    store
        .update_turn(&turn.id, TurnState::Running, None)
        .unwrap();
}

fn tool(turn: &ChatTurn, item: &str, completed: bool) -> ActivityRecord {
    let mut entry = ActivityEntry::new(format!("act:{}:{item}", turn.id), turn);
    entry.observe(
        "commandExecution",
        completed,
        &json!({"type":"commandExecution","command":format!("run {item}"),"status":if completed {"completed"} else {"inProgress"},"exitCode":completed.then_some(0)}),
        None,
        Some(5),
    );
    entry.snapshot().0
}

fn save(store: &mut ConversationStore, mut record: ActivityRecord) -> ActivityRecord {
    store.save_activity(&mut record, None).unwrap();
    record
}

fn query(scope: FeedScope, cursor: FeedCursor, limit: u16) -> FeedQuery {
    FeedQuery {
        scope,
        cursor,
        limit,
    }
}

fn run_scope() -> FeedScope {
    FeedScope::Run {
        task_id: "task-1".into(),
        run_id: "run-1".into(),
    }
}

fn ids(page: &FeedPage) -> Vec<String> {
    let mut ids = page
        .messages
        .iter()
        .map(|item| (item.message.sequence, item.message.id.clone()))
        .chain(
            page.turns
                .iter()
                .map(|item| (item.order, item.turn.id.clone())),
        )
        .chain(
            page.activities
                .iter()
                .map(|item| (item.order, item.id.clone())),
        )
        .collect::<Vec<_>>();
    ids.sort();
    ids.into_iter().map(|(_, id)| id).collect()
}

fn activity_clock(store: &ConversationStore, id: &str, scope: FeedScope) -> Option<u64> {
    store
        .feed(&query(scope, FeedCursor::Since(0), 500))
        .unwrap()
        .turns
        .into_iter()
        .find(|item| item.turn.id == id)
        .unwrap()
        .last_activity_at_ms
}

#[test]
fn native_activity_clock_is_monotonic_persistent_and_not_a_state_or_usage_clock() {
    let (dir, mut store) = open();
    let first = turn("clock-turn", "main", MessageAuthor::Coordinator, None);
    begin(&mut store, &first);
    store
        .connection
        .execute("UPDATE turns SET started_ms=100 WHERE id=?1", [&first.id])
        .unwrap();
    assert_eq!(
        activity_clock(&store, &first.id, FeedScope::Main),
        Some(100)
    );
    let state = store.state().unwrap();

    store.observe_turn_activity(&first.id, 200).unwrap();
    let rev = store.feed_rev().unwrap();
    store.observe_turn_activity(&first.id, 199).unwrap();
    store.observe_turn_activity(&first.id, 200).unwrap();
    assert_eq!(store.feed_rev().unwrap(), rev);
    store
        .update_turn(&first.id, TurnState::Accepted, None)
        .unwrap();
    store
        .save_turn_usage(&first.id, &json!({"input_tokens":100,"output_tokens":25}))
        .unwrap();
    store
        .append(message(
            "later-user-input",
            MessageAuthor::User,
            Some("main"),
        ))
        .unwrap();
    assert_eq!(
        activity_clock(&store, &first.id, FeedScope::Main),
        Some(200)
    );
    assert_eq!(store.state().unwrap(), state);

    store
        .update_turn(&first.id, TurnState::Completed, None)
        .unwrap();
    assert_eq!(
        activity_clock(&store, &first.id, FeedScope::Main),
        Some(200)
    );
    drop(store);
    let store = ConversationStore::open(&dir.db(), "project").unwrap();
    assert_eq!(
        activity_clock(&store, &first.id, FeedScope::Main),
        Some(200)
    );
    assert_eq!(store.turn(&first.id).unwrap().state, TurnState::Completed);
}

#[test]
fn run_clock_uses_its_latest_exact_turn_and_hidden_text_observations_invalidate_main() {
    let (_dir, mut store) = open();
    let old = turn(
        "old-clock",
        "worker",
        MessageAuthor::Executor,
        Some("run-1"),
    );
    begin(&mut store, &old);
    store
        .connection
        .execute("UPDATE turns SET started_ms=100 WHERE id=?1", [&old.id])
        .unwrap();
    store.observe_turn_activity(&old.id, 200).unwrap();
    store
        .update_turn(&old.id, TurnState::Completed, None)
        .unwrap();
    let current = turn(
        "current-clock",
        "worker",
        MessageAuthor::Executor,
        Some("run-1"),
    );
    begin(&mut store, &current);
    store
        .connection
        .execute("UPDATE turns SET started_ms=300 WHERE id=?1", [&current.id])
        .unwrap();
    let other = turn(
        "other-clock",
        "other-worker",
        MessageAuthor::Executor,
        Some("run-2"),
    );
    begin(&mut store, &other);
    store
        .observe_turn_activity(&other.id, u64::MAX - 1)
        .unwrap();
    // A late historical observation cannot freshen a newer turn of that Run.
    store.observe_turn_activity(&old.id, u64::MAX).unwrap();
    let page = store
        .feed(&query(FeedScope::Main, FeedCursor::Since(0), 500))
        .unwrap();
    assert_eq!(
        page.runs
            .iter()
            .find(|run| run.run_id == "run-1")
            .unwrap()
            .last_activity_at_ms,
        Some(300)
    );
    let before = store.feed_rev().unwrap();
    store.observe_turn_activity(&current.id, 400).unwrap();
    let page = store
        .feed(&query(FeedScope::Main, FeedCursor::Since(before), 500))
        .unwrap();
    assert!(page.turns.is_empty() && page.messages.is_empty() && page.activities.is_empty());
    assert_eq!(page.runs.len(), 1);
    assert_eq!(page.runs[0].run_id, "run-1");
    assert_eq!(page.runs[0].last_activity_at_ms, Some(400));
    assert_eq!(activity_clock(&store, &current.id, run_scope()), Some(400));
}

#[test]
fn legacy_turns_keep_unknown_activity_times_and_missing_clock_targets_do_not_write() {
    let (_dir, mut store) = open();
    let first = turn("legacy-clock", "main", MessageAuthor::Coordinator, None);
    begin(&mut store, &first);
    store.connection.execute(
        "UPDATE turns SET record=json_remove(record,'$.last_activity_at_ms'),started_ms=NULL WHERE id=?1",
        [&first.id],
    ).unwrap();
    assert_eq!(store.turn(&first.id).unwrap().last_activity_at_ms, None);
    assert_eq!(activity_clock(&store, &first.id, FeedScope::Main), None);
    store
        .connection
        .execute("UPDATE turns SET started_ms=50 WHERE id=?1", [&first.id])
        .unwrap();
    assert_eq!(activity_clock(&store, &first.id, FeedScope::Main), Some(50));
    let before = store.feed_rev().unwrap();
    assert_eq!(
        store.observe_turn_activity("missing", 100),
        Err(E::NotFound)
    );
    assert_eq!(store.feed_rev().unwrap(), before);
}

#[test]
fn revisions_are_monotonic_and_in_place_updates_are_read_back_by_since() {
    let (_dir, mut store) = open();
    assert_eq!(store.feed_rev().unwrap(), 0);
    let first = turn("turn-1", "main", MessageAuthor::Coordinator, None);
    begin(&mut store, &first);
    let started = store.feed_rev().unwrap();
    let text = ChatMessage {
        id: "turn-1:text".into(),
        author: MessageAuthor::Coordinator,
        turn_id: Some("turn-1".into()),
        ..message("turn-1:text", MessageAuthor::Coordinator, None)
    };
    store.assistant_text(text.clone(), true).unwrap();
    let saved = save(&mut store, tool(&first, "cmd", false));
    store
        .assistant_text(
            ChatMessage {
                text: " more".into(),
                ..text.clone()
            },
            true,
        )
        .unwrap();
    let page = store
        .feed(&query(FeedScope::Main, FeedCursor::Since(started), 500))
        .unwrap();
    assert!(!page.more && page.history_before.is_none());
    assert_eq!(page.rev, store.feed_rev().unwrap());
    let streamed = &page.messages[0];
    assert_eq!(streamed.message.text, "text of turn-1:text more");
    assert!(streamed.rev > saved.rev && streamed.observed_at_ms.is_some());
    // First-observed order is shared and never changes on update.
    assert!(streamed.message.sequence < saved.order);
    assert_eq!(page.activities[0].order, saved.order);
    let all = store
        .feed(&query(FeedScope::Main, FeedCursor::Since(0), 500))
        .unwrap();
    assert_eq!(
        ids(&all),
        ["turn-1-input", "turn-1", "turn-1:text", "act:turn-1:cmd"]
    );
    let mut revs = all
        .messages
        .iter()
        .map(|item| item.rev)
        .chain(all.turns.iter().map(|item| item.rev))
        .chain(all.activities.iter().map(|item| item.rev))
        .collect::<Vec<_>>();
    revs.sort();
    revs.dedup();
    assert_eq!(revs.len(), 4);
    assert_eq!(all.turns[0].turn.state, TurnState::Running);
    assert!(all.turns[0].started_at_ms.is_some() && all.turns[0].ended_at_ms.is_none());
    // Unchanged states write nothing and do not advance the revision.
    let before = store.feed_rev().unwrap();
    store
        .update_turn("turn-1", TurnState::Accepted, None)
        .unwrap();
    assert_eq!(store.feed_rev().unwrap(), before);
    store
        .update_turn("turn-1", TurnState::Completed, None)
        .unwrap();
    let ended = store
        .feed(&query(FeedScope::Main, FeedCursor::Since(before), 500))
        .unwrap();
    assert!(ended.turns[0].ended_at_ms.is_some());
    assert_eq!(
        ended.messages[0].message.delivery,
        MessageDelivery::Processed
    );
    assert_eq!(ended.activities[0].status, ActivityStatus::Unresolved);
    let replay = store.append(message("turn-1-input", MessageAuthor::User, Some("main")));
    assert!(replay.is_ok());
    assert_eq!(store.feed_rev().unwrap(), ended.rev);
}

#[test]
fn since_pages_follow_the_limit_and_resume_without_gaps() {
    let (_dir, mut store) = open();
    for n in 0..5 {
        store
            .append(message(&format!("note-{n}"), MessageAuthor::Lab, None))
            .unwrap();
    }
    let first = store
        .feed(&query(FeedScope::Main, FeedCursor::Since(0), 2))
        .unwrap();
    assert!(first.more);
    assert_eq!(ids(&first), ["note-0", "note-1"]);
    assert_eq!(first.rev, first.messages[1].rev);
    let rest = store
        .feed(&query(FeedScope::Main, FeedCursor::Since(first.rev), 3))
        .unwrap();
    assert!(!rest.more);
    assert_eq!(ids(&rest), ["note-2", "note-3", "note-4"]);
    assert_eq!(rest.rev, store.feed_rev().unwrap());
    let empty = store
        .feed(&query(FeedScope::Main, FeedCursor::Since(rest.rev), 3))
        .unwrap();
    assert!(empty.messages.is_empty() && empty.runs.is_empty() && !empty.more);
    assert_eq!(empty.rev, rest.rev);
    for limit in [0, 501] {
        assert_eq!(
            store.feed(&query(FeedScope::Main, FeedCursor::Latest, limit)),
            Err(E::InvalidInput)
        );
    }
    assert_eq!(
        store.feed(&query(
            FeedScope::Run {
                task_id: "bad id".into(),
                run_id: "run".into()
            },
            FeedCursor::Latest,
            10
        )),
        Err(E::InvalidInput)
    );
}

#[test]
fn stored_lifecycle_keeps_final_records_and_unresolved_items_of_ended_turns() {
    let (_dir, mut store) = open();
    let first = turn("turn-1", "main", MessageAuthor::Coordinator, None);
    begin(&mut store, &first);
    let open_item = save(&mut store, tool(&first, "open", false));
    let done_item = save(&mut store, tool(&first, "done", true));
    assert_eq!(open_item.status, ActivityStatus::Started);
    store
        .update_turn("turn-1", TurnState::Interrupted, None)
        .unwrap();
    assert_eq!(
        store.activity(&open_item.id).unwrap().status,
        ActivityStatus::Unresolved
    );
    assert_eq!(
        store.activity(&done_item.id).unwrap().status,
        ActivityStatus::Completed
    );
    // A late non-final frame cannot reopen it; a late final snapshot can.
    let mut late = tool(&first, "open", false);
    assert!(store.save_activity(&mut late, None).unwrap());
    assert_eq!(late.status, ActivityStatus::Unresolved);
    let mut finished = tool(&first, "open", true);
    assert!(store.save_activity(&mut finished, None).unwrap());
    assert_eq!(finished.status, ActivityStatus::Completed);
    let rev = store.feed_rev().unwrap();
    let mut again = tool(&first, "open", false);
    assert!(!store.save_activity(&mut again, None).unwrap());
    assert_eq!(again.status, ActivityStatus::Completed);
    assert_eq!(again.rev, finished.rev);
    assert_eq!(store.feed_rev().unwrap(), rev);
    // New items of an ended turn are recorded without a result.
    let after = save(&mut store, tool(&first, "late-new", false));
    assert_eq!(after.status, ActivityStatus::Unresolved);
    let second = turn("turn-2", "main", MessageAuthor::Coordinator, None);
    begin(&mut store, &second);
    let item = save(&mut store, tool(&second, "item", false));
    store
        .update_turn("turn-2", TurnState::Reconcile, None)
        .unwrap();
    assert_eq!(
        store.activity(&item.id).unwrap().status,
        ActivityStatus::Unresolved
    );
    let mut moved = tool(&second, "item", false);
    moved.turn_id = "turn-1".into();
    assert_eq!(
        store.save_activity(&mut moved, None),
        Err(E::IdempotencyConflict)
    );
    let mut orphan = tool(
        &turn("turn-x", "main", MessageAuthor::Coordinator, None),
        "x",
        false,
    );
    assert_eq!(store.save_activity(&mut orphan, None), Err(E::NotFound));
    assert_eq!(store.activity("act:none"), Err(E::NotFound));
    assert_eq!(store.activity("bad id"), Err(E::InvalidInput));
}

#[test]
fn details_are_loaded_lazily_and_bounded_by_the_turn_budget() {
    let (_dir, mut store) = open();
    let first = turn("turn-1", "main", MessageAuthor::Coordinator, None);
    begin(&mut store, &first);
    let detail = |id: &str, bytes: usize| ActivityDetailText {
        id: id.into(),
        kind: ActivityDetailKind::Diff,
        file_path: Some(format!("src/{id}.rs")),
        text: "x".repeat(bytes),
        truncated: false,
    };
    let mut big = tool(&first, "big", true);
    store
        .save_activity(&mut big, Some(&[detail("d1", 700 * 1024)]))
        .unwrap();
    assert_eq!(big.details[0].bytes, 700 * 1024);
    let mut next = tool(&first, "next", true);
    store
        .save_activity(
            &mut next,
            Some(&[detail("d1", 200 * 1024), detail("d2", 200 * 1024)]),
        )
        .unwrap();
    assert_eq!(next.details[0].bytes, 200 * 1024);
    assert!(!next.details[0].truncated);
    assert_eq!(next.details[1].bytes, TURN_DETAIL_MAX - 900 * 1024);
    assert!(next.details[1].truncated);
    let body = store.activity_detail(&next.id, "d2").unwrap();
    assert!(body.truncated && body.text.len() as u64 == next.details[1].bytes);
    assert_eq!(body.file_path.as_deref(), Some("src/d2.rs"));
    assert_eq!(store.activity(&next.id).unwrap().details, next.details);
    // The turn budget is spent: a later diff keeps its file but no text.
    let mut fresh = ActivityEntry::new("act:turn-1:edit".into(), &first);
    fresh.observe(
        "Edit",
        false,
        &json!({"type":"tool_use","input":{"file_path":"a.rs","old_string":"a","new_string":"b"}}),
        None,
        None,
    );
    let (mut edit, edit_details) = fresh.snapshot();
    store
        .save_activity(&mut edit, edit_details.as_deref())
        .unwrap();
    assert!(edit.details[0].truncated);
    assert_eq!(edit.details[0].bytes, 0);
    assert_eq!(store.activity_detail(&edit.id, "d9"), Err(E::NotFound));
    assert_eq!(
        store.activity_detail(&edit.id, "bad id"),
        Err(E::InvalidInput)
    );
    store
        .connection
        .execute("UPDATE activity_details SET kind='other' WHERE id='d2'", [])
        .unwrap();
    assert_eq!(store.activity_detail(&next.id, "d2"), Err(E::CorruptStore));
    store
        .connection
        .execute(
            "UPDATE activity_details SET kind='reasoning' WHERE id='d2'",
            [],
        )
        .unwrap();
    assert_eq!(
        store.activity_detail(&next.id, "d2").unwrap().kind,
        ActivityDetailKind::Reasoning
    );
    // A final record keeps its details; an open item's replacement set is
    // measured without its own previous set.
    assert!(
        !store
            .save_activity(&mut big, Some(&[detail("d1", 10)]))
            .unwrap()
    );
    assert_eq!(big.details[0].bytes, 700 * 1024);
    let second = turn("turn-2", "main", MessageAuthor::Coordinator, None);
    begin(&mut store, &second);
    for _ in 0..2 {
        let mut growing = tool(&second, "grow", false);
        store
            .save_activity(&mut growing, Some(&[detail("d1", 900 * 1024)]))
            .unwrap();
        assert!(!growing.details[0].truncated);
    }
}

#[test]
fn windows_hold_twenty_turns_and_page_back_through_history() {
    let (_dir, mut store) = open();
    for n in 1..=25 {
        let item = turn(
            &format!("turn-{n:02}"),
            "main",
            MessageAuthor::Coordinator,
            None,
        );
        begin(&mut store, &item);
        save(&mut store, tool(&item, "cmd", true));
        store
            .update_turn(&item.id, TurnState::Completed, None)
            .unwrap();
    }
    let latest = store
        .feed(&query(FeedScope::Main, FeedCursor::Latest, 500))
        .unwrap();
    assert_eq!(latest.rev, store.feed_rev().unwrap());
    assert!(!latest.more);
    assert_eq!(latest.turns.len(), 20);
    assert_eq!(latest.turns[0].turn.id, "turn-06");
    assert_eq!(latest.messages.len(), 20);
    assert_eq!(latest.activities.len(), 20);
    let earliest = latest.messages[0].message.sequence;
    assert_eq!(latest.history_before, Some(earliest));
    assert_eq!(latest.messages[0].message.id, "turn-06-input");
    let older = store
        .feed(&query(FeedScope::Main, FeedCursor::Before(earliest), 500))
        .unwrap();
    assert_eq!(older.turns.len(), 5);
    assert_eq!(older.turns[4].turn.id, "turn-05");
    assert_eq!(older.history_before, None);
    assert_eq!(older.rev, latest.rev);
    let small = store
        .feed(&query(FeedScope::Main, FeedCursor::Latest, 4))
        .unwrap();
    assert_eq!(
        ids(&small),
        [
            "turn-24-input",
            "turn-24",
            "act:turn-24:cmd",
            "turn-25-input",
            "turn-25",
            "act:turn-25:cmd"
        ][2..]
    );
    assert_eq!(small.history_before, Some(small.activities[0].order));
    let rest = store
        .feed(&query(
            FeedScope::Main,
            FeedCursor::Before(small.history_before.unwrap()),
            500,
        ))
        .unwrap();
    assert_eq!(rest.turns.last().unwrap().turn.id, "turn-24");
    assert_eq!(rest.turns.len(), 20);
    let (_dir, empty) = open();
    let page = empty
        .feed(&query(FeedScope::Main, FeedCursor::Latest, 500))
        .unwrap();
    assert!(page.history_before.is_none() && page.turns.is_empty());
}

#[test]
fn main_scope_excludes_executor_turn_content_and_run_bound_lab_status() {
    let (_dir, mut store) = open();
    let main = turn("turn-main", "main", MessageAuthor::Coordinator, None);
    begin(&mut store, &main);
    save(&mut store, tool(&main, "plan", true));
    let worker = turn("turn-run", "worker", MessageAuthor::Executor, Some("run-1"));
    begin(&mut store, &worker);
    let executor_tool = save(&mut store, tool(&worker, "pytest", false));
    store
        .assistant_text(
            ChatMessage {
                author: MessageAuthor::Executor,
                task_id: Some("task-1".into()),
                run_id: Some("run-1".into()),
                turn_id: Some("turn-run".into()),
                ..message("turn-run:text", MessageAuthor::Executor, None)
            },
            false,
        )
        .unwrap();
    let bound = |id: &str, recipient: Option<&str>| ChatMessage {
        kind: MessageKind::Status,
        task_id: Some("task-1".into()),
        run_id: Some("run-1".into()),
        ..message(id, MessageAuthor::Lab, recipient)
    };
    store.append(bound("run-status", None)).unwrap();
    store
        .append(bound("feedback-to-main", Some("main")))
        .unwrap();
    store
        .append(ChatMessage {
            task_id: Some("task-1".into()),
            ..message("task-note", MessageAuthor::Lab, None)
        })
        .unwrap();
    store
        .append(ChatMessage {
            task_id: Some("task-1".into()),
            run_id: Some("run-1".into()),
            ..message("routed", MessageAuthor::Executor, Some("main"))
        })
        .unwrap();
    // A delivered copy picks up the receiving turn's id; it stays a message
    // to the coordinator, not executor turn prose.
    store
        .append(ChatMessage {
            task_id: Some("task-1".into()),
            run_id: Some("run-1".into()),
            turn_id: Some("turn-main".into()),
            ..message("routed-delivered", MessageAuthor::Executor, Some("main"))
        })
        .unwrap();
    let page = store
        .feed(&query(FeedScope::Main, FeedCursor::Latest, 500))
        .unwrap();
    assert_eq!(
        ids(&page),
        [
            "turn-main-input",
            "turn-main",
            "act:turn-main:plan",
            "turn-run-input",
            "task-note",
            "routed",
            "routed-delivered"
        ]
    );
    assert_eq!(page.runs.len(), 1);
    let card = &page.runs[0];
    assert_eq!(
        (
            card.task_id.as_str(),
            card.run_id.as_str(),
            card.instance_id.as_str()
        ),
        ("task-1", "run-1", "worker")
    );
    assert_eq!(card.turn_state, Some(TurnState::Running));
    assert!(card.active_since_ms.is_some());
    assert_eq!(card.latest_activity.as_ref().unwrap().id, executor_tool.id);
    let changed = store
        .feed(&query(FeedScope::Main, FeedCursor::Since(0), 500))
        .unwrap();
    assert_eq!(ids(&changed), ids(&page));
    assert_eq!(changed.runs.len(), 1);
    let run = store
        .feed(&query(run_scope(), FeedCursor::Latest, 500))
        .unwrap();
    assert!(run.runs.is_empty());
    assert_eq!(
        ids(&run),
        [
            "turn-run-input",
            "turn-run",
            "act:turn-run:pytest",
            "turn-run:text",
            "run-status",
            "feedback-to-main",
            "task-note",
            "routed",
            "routed-delivered"
        ]
    );
    let since = store
        .feed(&query(
            run_scope(),
            FeedCursor::Since(executor_tool.rev),
            500,
        ))
        .unwrap();
    assert!(since.runs.is_empty() && since.activities.is_empty());
    assert!(
        !store
            .feed(&query(
                FeedScope::Run {
                    task_id: "task-1".into(),
                    run_id: "other".into()
                },
                FeedCursor::Latest,
                500
            ))
            .unwrap()
            .turns
            .iter()
            .any(|item| item.turn.id == "turn-run")
    );
}

const LEGACY_V1: &str = "CREATE TABLE lab_state(singleton INTEGER PRIMARY KEY CHECK(singleton=1),project TEXT NOT NULL,state TEXT NOT NULL); CREATE TABLE lab_commands(id TEXT PRIMARY KEY,request TEXT NOT NULL); CREATE TABLE messages(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT UNIQUE NOT NULL,task TEXT,recipient TEXT,delivery TEXT NOT NULL,record TEXT NOT NULL); CREATE INDEX message_task ON messages(task,seq); CREATE INDEX message_delivery ON messages(recipient,delivery,seq); CREATE TABLE turns(id TEXT PRIMARY KEY,session TEXT NOT NULL,active INTEGER NOT NULL,record TEXT NOT NULL); CREATE INDEX active_turns ON turns(session,active); CREATE TABLE tool_calls(id TEXT PRIMARY KEY,request TEXT NOT NULL,result TEXT); CREATE TABLE conversation_migrations(version INTEGER PRIMARY KEY,backup_path TEXT); INSERT INTO conversation_migrations VALUES(2,NULL); INSERT INTO conversation_migrations VALUES(3,NULL); PRAGMA user_version=3;";

#[test]
fn v3_stores_migrate_with_a_backup_and_keep_legacy_tool_rows_readable() {
    let dir = Dir::new();
    let path = dir.db();
    {
        let db = Connection::open(&path).unwrap();
        db.execute_batch(LEGACY_V1).unwrap();
        db.execute(
            "INSERT INTO lab_state VALUES(1,'project',?1)",
            [encode(&LabState::new("project".into())).unwrap()],
        )
        .unwrap();
        let mut input = message("legacy-input", MessageAuthor::User, Some("main"));
        input.delivery = MessageDelivery::Processed;
        input.turn_id = Some("legacy-turn".into());
        let mut old_tool = message("tool-legacy-turn:item", MessageAuthor::Coordinator, None);
        old_tool.kind = MessageKind::Tool;
        old_tool.text = "工具结束：Read".into();
        old_tool.turn_id = Some("legacy-turn".into());
        for item in [&input, &old_tool] {
            db.execute(
                "INSERT INTO messages(id,task,recipient,delivery,record) VALUES(?1,NULL,?2,'processed',?3)",
                params![item.id, item.recipient, encode(item).unwrap()],
            )
            .unwrap();
        }
        let mut old_turn = turn("legacy-turn", "main", MessageAuthor::Coordinator, None);
        old_turn.messages = vec!["legacy-input".into()];
        old_turn.state = TurnState::Completed;
        db.execute(
            "INSERT INTO turns(id,session,active,record) VALUES('legacy-turn','s',0,?1)",
            [encode(&old_turn).unwrap()],
        )
        .unwrap();
    }
    let mut store = ConversationStore::open(&path, "project").unwrap();
    let page = store
        .feed(&query(FeedScope::Main, FeedCursor::Latest, 500))
        .unwrap();
    assert_eq!(ids(&page)[..2], ["legacy-input", "legacy-turn"]);
    assert!(
        page.messages
            .iter()
            .all(|item| item.observed_at_ms.is_none())
    );
    assert_eq!(page.messages[1].message.kind, MessageKind::Tool);
    assert_eq!(page.messages[1].rev, 2);
    let legacy = &page.turns[0];
    assert_eq!((legacy.order, legacy.started_at_ms), (1, None));
    assert!(legacy.rev > 2);
    assert_eq!(page.rev, legacy.rev);
    let appended = store
        .append(message("after-upgrade", MessageAuthor::User, None))
        .unwrap();
    assert_eq!(appended.sequence, 3);
    assert_eq!(store.feed_rev().unwrap(), legacy.rev + 1);
    let backup: String = store
        .connection
        .query_row(
            "SELECT backup_path FROM conversation_migrations WHERE version=4",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(backup.contains("schema-v3-backup"));
    let image = Connection::open(&backup).unwrap();
    let version: u32 = image
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 3);
    drop(image);
    drop(store);
    drop(ConversationStore::open(&path, "project").unwrap());
    let db = Connection::open(&path).unwrap();
    db.pragma_update(None, "user_version", 16).unwrap();
    drop(db);
    assert!(matches!(
        ConversationStore::open(&path, "project"),
        Err(E::CorruptStore)
    ));
    let db = Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA user_version=4; DROP TABLE activity_details;")
        .unwrap();
    drop(db);
    assert!(matches!(
        ConversationStore::open(&path, "project"),
        Err(E::CorruptStore)
    ));
}

#[test]
fn upstream_usage_is_nullable_partial_durable_and_incremental() {
    let (dir, mut store) = open();
    let native = turn("usage", "main", MessageAuthor::Coordinator, None);
    begin(&mut store, &native);
    assert!(store.turn_usage(&native.id).unwrap().is_none());
    assert!(matches!(store.turn_usage("missing"), Err(E::NotFound)));
    assert!(matches!(store.turn_usage(""), Err(E::InvalidInput)));
    let rev = store.feed_rev().unwrap();
    assert!(
        !store
            .save_turn_usage(
                &native.id,
                &json!({"input_tokens":-1,"output_tokens":"5","cost_usd":-0.2,"secret":"hidden"})
            )
            .unwrap()
    );
    assert_eq!(store.feed_rev().unwrap(), rev);
    assert!(matches!(
        store.save_turn_usage("missing", &json!({"input_tokens":1})),
        Err(E::NotFound)
    ));
    assert!(
        store
            .save_turn_usage(&native.id, &json!({"input_tokens":0}))
            .unwrap()
    );
    let usage = store.turn_usage(&native.id).unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(usage).unwrap(),
        json!({"source":"upstream","scope":null,"input_includes_cache":null,"input_tokens":0,"output_tokens":null,"cost_usd":null,"session_cost_usd":null,"cost_source":"unknown"})
    );
    assert!(
        store
            .save_turn_usage(
                &native.id,
                &json!({"scope":"turn_total","input_includes_cache":false,"tokens":{"input_tokens":19,"output_tokens":8},"cost_usd":0.01})
            )
            .unwrap()
    );
    let rev = store.feed_rev().unwrap();
    assert!(
        !store
            .save_turn_usage(&native.id, &json!({"scope":"turn_total","input_includes_cache":false,"input_tokens":19,"cost_usd":null}))
            .unwrap()
    );
    assert_eq!(store.feed_rev().unwrap(), rev);
    assert!(
        store
            .save_turn_usage(
                &native.id,
                &json!({"scope":"last_message","input_includes_cache":false,"input":21,"output":9,"cacheRead":77,"totalTokens":1000})
            )
            .unwrap()
    );
    let usage = store.turn_usage(&native.id).unwrap().unwrap();
    assert_eq!(
        (usage.input_tokens, usage.output_tokens, usage.cost_usd),
        (Some(21), Some(9), None)
    );
    let page = store
        .feed(&query(FeedScope::Main, FeedCursor::Since(rev), 500))
        .unwrap();
    assert_eq!(page.turns.len(), 1);
    assert_eq!(page.turns[0].turn.id, native.id);
    store
        .update_turn(&native.id, TurnState::Completed, None)
        .unwrap();
    let rev = store.feed_rev().unwrap();
    assert!(
        store
            .save_turn_usage(&native.id, &json!({"input_tokens":99}))
            .unwrap()
    );
    let rev_after = store.feed_rev().unwrap();
    assert!(rev_after > rev);
    assert!(
        !store
            .save_turn_usage(&native.id, &json!({"input_tokens":99}))
            .unwrap()
    );
    assert_eq!(store.feed_rev().unwrap(), rev_after);
    assert_eq!(store.turn(&native.id).unwrap().state, TurnState::Completed);
    let late = store.turn_usage(&native.id).unwrap().unwrap();
    assert_eq!(late.input_tokens, Some(99));
    drop(store);
    let store = ConversationStore::open(&dir.db(), "project").unwrap();
    assert_eq!(store.turn_usage(&native.id).unwrap(), Some(late));
    assert_eq!(store.turn(&native.id).unwrap().state, TurnState::Completed);
}

#[test]
fn v5_usage_migration_backs_up_before_adding_its_private_projection_table() {
    let (dir, store) = open();
    drop(store);
    let path = dir.db();
    let db = Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE execution_control_records; DROP TABLE member_assignment_questions; DROP TABLE member_assignment_decisions; DROP TABLE member_assignment_sources; DROP TABLE cost_reservations; DROP TABLE run_usage_prices; DROP TABLE message_references; DROP TABLE material_evidence; DROP TABLE conversation_identity; DROP TABLE turn_errors; DROP TABLE attempt_observations; DROP TABLE turn_usage; DROP INDEX activity_approval; ALTER TABLE activities DROP COLUMN approval_id; DELETE FROM conversation_migrations WHERE version>=6; PRAGMA user_version=5;").unwrap();
    drop(db);
    let store = ConversationStore::open(&path, "project").unwrap();
    let backup: String = store
        .connection
        .query_row(
            "SELECT backup_path FROM conversation_migrations WHERE version=6",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(backup.contains("schema-v5-backup"));
    let old = Connection::open(&backup).unwrap();
    assert_eq!(
        old.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        5
    );
    assert!(old.prepare("SELECT turn FROM turn_usage").is_err());
    drop(old);
    drop(store);
    let db = Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE turn_usage").unwrap();
    drop(db);
    assert!(matches!(
        ConversationStore::open(&path, "project"),
        Err(E::CorruptStore)
    ));
}

#[test]
fn reasoning_details_survive_restart_without_consuming_the_diff_turn_budget() {
    let (dir, mut store) = open();
    let native = turn("reasoning", "main", MessageAuthor::Coordinator, None);
    begin(&mut store, &native);
    let mut existing = tool(&native, "diffs", true);
    let big = ActivityDetailText {
        id: "d1".into(),
        kind: ActivityDetailKind::Diff,
        file_path: None,
        text: "x".repeat(TURN_DETAIL_MAX as usize - 100),
        truncated: false,
    };
    store.save_activity(&mut existing, Some(&[big])).unwrap();
    let id = "act:reasoning:reasoning:thought";
    let mut entry = ActivityEntry::new(id.into(), &native);
    entry.reasoning(&"safe line\n".repeat(5000), true, false, Some(1));
    let (mut record, details) = entry.snapshot();
    store
        .save_activity(&mut record, details.as_deref())
        .unwrap();
    assert!(
        record.details[0].bytes > 100
            && record.details[0].bytes <= 32 * 1024
            && record.details[0].truncated
    );
    let detail = store.activity_detail(id, "reasoning").unwrap();
    assert!(detail.text.len() > 100 && detail.text.len() <= 32 * 1024 && detail.truncated);
    let output = record.output.as_ref().unwrap();
    assert_eq!(
        format!(
            "{}{}{}",
            output.head,
            crate::activity::REASONING_OMISSION,
            output.tail
        ),
        detail.text
    );
    let preview = output.preview(8 * 1024);
    assert!(!preview.is_empty());
    assert!(detail.text.contains(&preview));
    let mut last_diff = tool(&native, "last-diff", true);
    let last = ActivityDetailText {
        id: "d1".into(),
        kind: ActivityDetailKind::Diff,
        file_path: None,
        text: "y".repeat(200),
        truncated: false,
    };
    store.save_activity(&mut last_diff, Some(&[last])).unwrap();
    assert_eq!(last_diff.details[0].bytes, 100);
    assert!(last_diff.details[0].truncated);
    drop(store);
    let store = ConversationStore::open(&dir.db(), "project").unwrap();
    assert_eq!(store.activity_detail(id, "reasoning").unwrap(), detail);
    assert_eq!(store.activity(id).unwrap(), record);
}

#[test]
fn usage_metadata_separates_scopes_and_unknown_input_cache_semantics() {
    let (_dir, mut store) = open();
    let native = turn("scopes", "main", MessageAuthor::Coordinator, None);
    begin(&mut store, &native);
    let save = |store: &mut ConversationStore, value: serde_json::Value| {
        store.save_turn_usage(&native.id, &value).unwrap();
        store.turn_usage(&native.id).unwrap().unwrap()
    };
    save(
        &mut store,
        json!({"scope":"last_request","input_includes_cache":true,"input_tokens":100,"output_tokens":10,"cost_usd":0.1}),
    );
    let partial = save(
        &mut store,
        json!({"scope":"last_request","output_tokens":11}),
    );
    assert_eq!(
        (partial.input_tokens, partial.input_includes_cache),
        (Some(100), Some(true))
    );
    let unknown_cache = save(
        &mut store,
        json!({"scope":"last_request","input_tokens":80}),
    );
    assert_eq!(unknown_cache.input_includes_cache, None);
    assert_eq!(unknown_cache.output_tokens, Some(11));
    let changed = save(
        &mut store,
        json!({"scope":"last_message","input_includes_cache":false,"input":20,"cost_usd":0.02}),
    );
    assert_eq!(changed.scope, Some(crate::UsageScope::LastMessage));
    assert_eq!(changed.output_tokens, None);
    let unknown = save(&mut store, json!({"scope":"future_scope","input_tokens":3}));
    assert_eq!(
        (unknown.scope, unknown.output_tokens, unknown.cost_usd),
        (None, None, None)
    );
    let still_unknown = save(&mut store, json!({"output_tokens":5}));
    assert_eq!(still_unknown.input_tokens, None);
    let turn_total = save(
        &mut store,
        json!({"scope":"turn_total","input_includes_cache":false,"tokens":{"input_tokens":10},"cost_usd":0.5}),
    );
    assert_eq!(turn_total.scope, Some(crate::UsageScope::TurnTotal));
    let changed_cache = save(
        &mut store,
        json!({"scope":"turn_total","input_includes_cache":true,"output_tokens":9}),
    );
    assert_eq!(changed_cache.input_tokens, None);
    assert_eq!(changed_cache.input_includes_cache, Some(true));
}

#[test]
fn permission_projection_uses_an_index_and_does_not_visit_unrelated_history() {
    let (_dir, mut store) = open();
    let native = turn("indexed", "main", MessageAuthor::Coordinator, None);
    begin(&mut store, &native);
    let mut record = tool(&native, "current", false);
    record.approval_id = Some("current-approval".into());
    store.save_activity(&mut record, None).unwrap();
    let plan: Vec<String> = store
        .connection
        .prepare(&format!("EXPLAIN QUERY PLAN {APPROVAL_ACTIVITY_QUERY}"))
        .unwrap()
        .query_map(["current-approval"], |row| row.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        plan.iter()
            .any(|line| line.contains("activity_approval") && line.contains("approval_id=?")),
        "{plan:?}"
    );
    assert!(!plan.iter().any(|line| line.contains("SCAN a")), "{plan:?}");
    // A deliberately undecodable unrelated historical record proves this
    // decision neither scans nor decodes another approval's activity rows.
    store.connection.execute("INSERT INTO activities(id,rev,ord,turn,role,status,record,approval_id) VALUES('unrelated',0,0,?1,'coordinator','started','not-json','another-approval')", [&native.id]).unwrap();
    let approval = Approval {
        id: "current-approval".into(),
        task_id: None,
        instance_id: "main".into(),
        kind: "Bash".into(),
        summary: "echo safe".into(),
        payload: json!({"turn":native.id}),
        decision: None,
    };
    store
        .decide("add-current", None, &"add", |state| {
            state.approvals.insert(approval.id.clone(), approval);
            Ok(())
        })
        .unwrap();
    assert_eq!(
        store.activity(&record.id).unwrap().status,
        ActivityStatus::AwaitingApproval
    );
    let before = store.feed_rev().unwrap();
    store
        .decide("unrelated-decision", None, &"nothing", |_| Ok(()))
        .unwrap();
    assert_eq!(store.feed_rev().unwrap(), before);
    store
        .decide("allow-current", None, &true, |state| {
            state
                .approvals
                .get_mut("current-approval")
                .unwrap()
                .decision = Some(true);
            Ok(())
        })
        .unwrap();
    assert_eq!(
        store.activity(&record.id).unwrap().status,
        ActivityStatus::Started
    );
    let column: Option<String> = store
        .connection
        .query_row(
            "SELECT approval_id FROM activities WHERE id=?1",
            [&record.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(column, record.approval_id);
}

#[test]
fn incomplete_v6_draft_is_rejected_without_a_silent_schema_rewrite() {
    let (dir, store) = open();
    drop(store);
    let db = Connection::open(dir.db()).unwrap();
    db.execute_batch(
        "DROP INDEX activity_approval; ALTER TABLE activities DROP COLUMN approval_id;",
    )
    .unwrap();
    drop(db);
    assert!(matches!(
        ConversationStore::open(&dir.db(), "project"),
        Err(E::CorruptStore)
    ));
    let db = Connection::open(dir.db()).unwrap();
    assert!(db.prepare("SELECT approval_id FROM activities").is_err());
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        15
    );
}

#[test]
fn observation_loss_closes_display_streams_neutrally_but_keeps_tools_unresolved() {
    let (_dir, mut store) = open();
    let native = turn("lost", "main", MessageAuthor::Coordinator, None);
    begin(&mut store, &native);
    let mut thought = ActivityEntry::new("act-reasoning:lost:item".into(), &native);
    thought.reasoning("visible\nheld last line", true, false, Some(1));
    let (mut thought_record, details) = thought.snapshot();
    store
        .save_activity(&mut thought_record, details.as_deref())
        .unwrap();
    let mut plan = ActivityEntry::new("act-plan:lost".into(), &native);
    plan.update_plan(
        &[prismlab_host::ChannelPlanStep {
            text: "pending".into(),
            status: prismlab_host::ChannelPlanStepStatus::Pending,
        }],
        Some(1),
    );
    let mut plan_record = plan.snapshot().0;
    store.save_activity(&mut plan_record, None).unwrap();
    let tool = save(&mut store, tool(&native, "tool", false));
    store
        .update_turn(&native.id, TurnState::Reconcile, None)
        .unwrap();
    let thought = store.activity(&thought_record.id).unwrap();
    assert_eq!(thought.status, ActivityStatus::Completed);
    let detail = store.activity_detail(&thought.id, "reasoning").unwrap();
    assert!(detail.text.contains("visible"));
    assert!(!detail.text.contains("held last line"));
    assert_eq!(thought.details[0].bytes, detail.text.len() as u64);
    let plan = store.activity(&plan_record.id).unwrap();
    assert_eq!(plan.status, ActivityStatus::Completed);
    assert_eq!(plan.plan.unwrap()[0].status, crate::PlanStepStatus::Pending);
    assert_eq!(
        store.activity(&tool.id).unwrap().status,
        ActivityStatus::Unresolved
    );
}
fn session_turn(id: &str, session: &str, attempt: &str) -> ChatTurn {
    let mut turn = turn(id, "main", MessageAuthor::Coordinator, None);
    turn.session_id = session.into();
    turn.attempt_id = attempt.into();
    turn
}

fn claude_cost(
    store: &mut ConversationStore,
    turn: &str,
    session_cost: Option<f64>,
) -> crate::TurnUsage {
    store
        .save_turn_usage(
            turn,
            &json!({"source":"upstream","scope":"turn_total","input_includes_cache":false,
                "tokens":{"input_tokens":1200,"output_tokens":300},
                "cost_usd":null,"session_cost_usd":session_cost}),
        )
        .unwrap();
    store.turn_usage(turn).unwrap().unwrap()
}

#[test]
fn a_session_cumulative_cost_becomes_the_turn_cost() {
    let (_dir, mut store) = open();
    let mut costs = vec![];
    for (id, session, attempt, cumulative) in [
        // The session's first turn starts from 0.
        ("a", "lab-s", "attempt-1", Some(0.258)),
        ("b", "lab-s", "attempt-1", Some(0.271)),
        // A resumed attempt continues the restored running total.
        ("c", "lab-s", "attempt-2", Some(0.283)),
        // A turn with no cost report leaves a gap, so the next cumulative total
        // cannot be attributed as a single-turn cost.
        ("d", "lab-s", "attempt-2", None),
        ("e", "lab-s", "attempt-2", Some(0.324)),
        // Below the snapshot: counter regression leaves turn cost unknown while
        // preserving session_cost_usd and the ledger's trusted lower bound.
        ("f", "lab-s", "attempt-3", Some(0.05)),
        ("g", "lab-s", "attempt-3", Some(0.06)),
        // Another Lab session has its own baseline.
        ("h", "lab-t", "attempt-1", Some(0.324)),
    ] {
        let turn = session_turn(id, session, attempt);
        begin(&mut store, &turn);
        let usage = claude_cost(&mut store, id, cumulative);
        assert_eq!(usage.session_cost_usd, cumulative, "{id}");
        assert_eq!(
            (usage.input_tokens, usage.output_tokens),
            (Some(1200), Some(300))
        );
        costs.push(usage.cost_usd);
        // Re-saving the same report does not move the snapshot it used.
        assert_eq!(
            claude_cost(&mut store, id, cumulative).cost_usd,
            usage.cost_usd
        );
        store
            .update_turn(id, crate::TurnState::Completed, None)
            .unwrap();
    }
    assert_eq!(
        costs,
        [
            Some(0.258),
            Some(0.013),
            Some(0.012),
            None,
            None,
            None,
            None,
            Some(0.324)
        ]
    );
    assert_eq!(
        store.reported_budget().unwrap().reported_cost_usd,
        crate::Usd::parse("0.648").unwrap()
    );
    // A reported turn cost is kept as is.
    let turn = session_turn("explicit", "lab-s", "attempt-3");
    begin(&mut store, &turn);
    store
        .save_turn_usage(
            "explicit",
            &json!({"scope":"turn_total","cost_usd":0.5,"session_cost_usd":9.0}),
        )
        .unwrap();
    let usage = store.turn_usage("explicit").unwrap().unwrap();
    assert_eq!(
        (usage.cost_usd, usage.session_cost_usd),
        (Some(0.5), Some(9.0))
    );
}

#[test]
fn a_running_total_beside_last_message_tokens_is_never_made_a_turn_cost() {
    // ACP (OpenCode): last-message tokens plus the session's running cost.
    let (_dir, mut store) = open();
    for (id, total) in [("acp-1", 0.02), ("acp-2", 0.05)] {
        let turn = session_turn(id, "lab-acp", "attempt-1");
        begin(&mut store, &turn);
        store
            .save_turn_usage(
                id,
                &json!({"source":"upstream","scope":"last_message","input_includes_cache":false,
                    "input":120,"output":7,"session_cost_usd":total}),
            )
            .unwrap();
        let usage = store.turn_usage(id).unwrap().unwrap();
        assert_eq!(
            (
                usage.scope,
                usage.input_tokens,
                usage.cost_usd,
                usage.session_cost_usd
            ),
            (
                Some(crate::UsageScope::LastMessage),
                Some(120),
                None,
                Some(total)
            ),
            "{id}"
        );
        store
            .update_turn(id, crate::TurnState::Completed, None)
            .unwrap();
    }
    // A running total alone is still a report.
    let turn = session_turn("acp-3", "lab-acp", "attempt-1");
    begin(&mut store, &turn);
    store
        .save_turn_usage(
            "acp-3",
            &json!({"source":"upstream","scope":"last_message","session_cost_usd":0.07}),
        )
        .unwrap();
    let usage = store.turn_usage("acp-3").unwrap().unwrap();
    assert_eq!(
        (usage.input_tokens, usage.cost_usd, usage.session_cost_usd),
        (None, None, Some(0.07))
    );
}

#[test]
fn stored_turn_totals_from_before_the_session_field_are_session_totals() {
    let (_dir, mut store) = open();
    let old = session_turn("old", "lab-s", "attempt-1");
    begin(&mut store, &old);
    // Written by an earlier build: Claude's running total stored as cost_usd.
    store
        .connection
        .execute(
            "INSERT INTO turn_usage(turn,record) VALUES('old',?1)",
            [
                json!({"source":"upstream","scope":"turn_total","input_includes_cache":false,
                "input_tokens":1,"output_tokens":2,"cost_usd":0.3})
                .to_string(),
            ],
        )
        .unwrap();
    let usage = store.turn_usage("old").unwrap().unwrap();
    assert_eq!(
        (usage.cost_usd, usage.session_cost_usd),
        (Some(0.3), Some(0.3))
    );
    store
        .update_turn("old", crate::TurnState::Completed, None)
        .unwrap();
    let next = session_turn("next", "lab-s", "attempt-1");
    begin(&mut store, &next);
    assert_eq!(
        claude_cost(&mut store, "next", Some(0.35)).cost_usd,
        Some(0.05)
    );
    store
        .update_turn("next", crate::TurnState::Completed, None)
        .unwrap();
    // Other scopes keep their cost: it never was a running total.
    let pi = session_turn("pi", "lab-p", "attempt-1");
    begin(&mut store, &pi);
    store
        .connection
        .execute(
            "INSERT INTO turn_usage(turn,record) VALUES('pi',?1)",
            [
                json!({"source":"upstream","scope":"last_message","input_includes_cache":false,
                "input_tokens":1,"output_tokens":2,"cost_usd":0.3})
                .to_string(),
            ],
        )
        .unwrap();
    let usage = store.turn_usage("pi").unwrap().unwrap();
    assert_eq!((usage.cost_usd, usage.session_cost_usd), (Some(0.3), None));
}
