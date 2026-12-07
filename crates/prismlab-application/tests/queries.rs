mod support;

use prismlab_application::*;
use prismlab_domain::TaskId;
use support::*;

#[test]
fn task_pages_are_bounded_ordered_and_reconstructed() {
    let file = FileDb::new();
    let mut app = file.app();
    assert_eq!(app.task_page(None, 1).unwrap().items.len(), 0);
    for id in ["z", "a", "m"] {
        app.execute(
            "user",
            CommandRequest {
                id: format!("create-{id}"),
                task_id: TaskId::new(id).unwrap(),
                expected_version: Some(0),
                command: create_command(),
            },
        )
        .unwrap();
    }
    let page = app.task_page(None, 2).unwrap();
    assert_eq!(page.items[0].task.id().as_str(), "a");
    assert_eq!(page.items[1].task.id().as_str(), "m");
    assert_eq!(page.next_after.as_deref(), Some("m"));
    let last = app.task_page(page.next_after.as_deref(), 2).unwrap();
    assert_eq!(last.items[0].task.id().as_str(), "z");
    assert_eq!(last.items[0].version, 1);
    assert!(last.next_after.is_none());
    assert!(app.task_page(Some("z"), 1).unwrap().items.is_empty());
    drop(app);
    assert_eq!(file.app().task_page(None, 256).unwrap().items.len(), 3);
}

#[test]
fn audit_pages_preserve_sequence_and_existing_complete_read() {
    let file = FileDb::new();
    let mut app = file.app();
    create(&mut app);
    execute(
        &mut app,
        "pause",
        Command::Pause {
            reason: "review".into(),
        },
    );
    execute(&mut app, "resume", Command::Resume);
    let first = app.audit_page(&task_id(), None, 2).unwrap();
    assert_eq!(first.items.len(), 2);
    assert_eq!(first.items[0].operation, "create");
    assert_eq!(first.items[1].operation, "pause");
    let last = app.audit_page(&task_id(), first.next_after, 2).unwrap();
    assert_eq!(last.items.len(), 1);
    assert_eq!(last.items[0].operation, "resume");
    assert!(last.next_after.is_none());
    let mut all = first.items;
    all.extend(last.items);
    assert_eq!(all, app.audit(&task_id()).unwrap());
    assert!(
        app.audit_page(&task_id(), Some(1000), 1)
            .unwrap()
            .items
            .is_empty()
    );
}

#[test]
fn invalid_page_bounds_and_missing_records_are_explicit() {
    let file = FileDb::new();
    let app = file.app();
    for limit in [0, 257, u16::MAX] {
        assert_eq!(
            app.task_page(None, limit),
            Err(ApplicationError::InvalidInput)
        );
        assert_eq!(
            app.audit_page(&task_id(), None, limit),
            Err(ApplicationError::InvalidInput)
        );
        assert_eq!(
            app.pending_fact_page(None, limit),
            Err(ApplicationError::InvalidInput)
        );
    }
    assert_eq!(
        app.task_page(Some(" "), 1),
        Err(ApplicationError::InvalidInput)
    );
    assert_eq!(
        app.audit_page(&task_id(), Some(u64::MAX), 1),
        Err(ApplicationError::InvalidInput)
    );
    assert_eq!(
        app.audit_page(&task_id(), None, 1),
        Err(ApplicationError::NotFound)
    );
}

#[test]
fn pending_fact_pages_survive_restart_without_applying_or_losing_inbox_records() {
    let file = FileDb::new();
    let mut app = file.app();
    dispatch(&mut app);
    for id in ["z", "a", "m"] {
        let result = record(
            &mut app,
            id,
            fact(FactKind::Submitted(Submission {
                id: format!("submission-{id}"),
                summary: id.into(),
                artifacts: vec!["result".into()],
                checks: vec![],
                remaining_work: vec![],
                outcome: Default::default(),
            })),
        );
        assert_eq!(result.fact, Some(FactDisposition::Pending));
    }
    drop(app);
    let app = file.app();
    let first = app.pending_fact_page(None, 2).unwrap();
    assert_eq!(
        first
            .items
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "m"]
    );
    assert_eq!(first.next_after.as_deref(), Some("m"));
    let last = app
        .pending_fact_page(first.next_after.as_deref(), 2)
        .unwrap();
    assert_eq!(last.items[0].id, "z");
    assert!(last.next_after.is_none());
    assert_eq!(last.items[0].task_id, task_id());
    assert!(app.task(&task_id()).unwrap().task.submissions().is_empty());
    assert_eq!(
        app.pending_fact_page(Some(" "), 1),
        Err(ApplicationError::InvalidInput)
    );
}
