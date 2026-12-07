use super::*;
use prismlab_application::{MaterialDraft, MaterialSource};

fn sibling(default: &ProjectController, id: &str, harness: Harness) -> ProjectController {
    ProjectController::open_conversation(
        default.lease.clone(),
        default.registration.clone(),
        ConversationRegistration {
            project_id: default.registration.project_id.clone(),
            conversation_id: id.into(),
            name: id.into(),
        },
        "user-token".into(),
        Box::new(FakeFactory(harness)),
        "http://127.0.0.1:1/api/bridge/v1".into(),
    )
    .unwrap()
}

fn start(owner: &mut ProjectController, text: &str) {
    configured(
        owner,
        AgentRuntime::Codex,
        AgentRuntime::Claude,
        ControlMode::Automatic,
    );
    owner
        .send("same-command", owner.state().unwrap().version, text)
        .unwrap();
    tick(owner, 3);
}

#[test]
fn conversation_teams_share_files_not_commands_messages_tokens_tasks_or_controls() {
    let fixture = Fixture::new();
    let ha = Harness::default();
    let hb = Harness::default();
    let mut a = fixture.owner(ha.clone());
    let mut b = sibling(&a, "conversation-b", hb.clone());
    assert!(a.registration == b.registration);
    assert_eq!(
        b.conversation_registration.conversation_id,
        "conversation-b"
    );
    assert!(b.state().unwrap().instances.is_empty());
    assert!(b.state().unwrap().authorization.model_calls);
    assert_eq!(b.state().unwrap().authorization.used_turns, 0);
    assert_ne!(a.private_state(), b.private_state());
    assert_ne!(a.conversation.store_id(), b.conversation.store_id());
    start(&mut a, "Only A should see this");
    start(&mut b, "Only B should see this");
    assert!(
        !hb.peer("main").lock().unwrap().turns[0]
            .1
            .contains("Only A")
    );
    assert!(
        !ha.peer("main").lock().unwrap().turns[0]
            .1
            .contains("Only B")
    );
    let ta = dispatch(&mut a, &ha);
    let tb = dispatch(&mut b, &hb);
    tick(&mut a, 3);
    tick(&mut b, 3);
    assert!(matches!(
        a.application.task(&TaskId::new(tb).unwrap()),
        Err(prismlab_application::ApplicationError::NotFound)
    ));
    assert!(matches!(
        b.application.task(&TaskId::new(ta).unwrap()),
        Err(prismlab_application::ApplicationError::NotFound)
    ));
    let context_a = ha.peer("worker").lock().unwrap().context.clone().unwrap();
    let context_b = hb.peer("worker").lock().unwrap().context.clone().unwrap();
    assert_ne!(context_a.session_id, context_b.session_id);
    assert_ne!(context_a.private_state, context_b.private_state);
    assert_eq!(context_a.project.workspace, context_b.project.workspace);
    assert!(!b.owns_bridge_token(&ha.token("main")));
    assert_eq!(
        b.bridge(
            &ha.token("main"),
            json!({"jsonrpc":"2.0","id":1,"method":"ping"})
        ),
        Err(CollaborationError::Forbidden)
    );
    a.control("pause-a", a.state().unwrap().version, "pause")
        .unwrap();
    assert_eq!(a.state().unwrap().control, LabControl::Paused);
    assert_eq!(b.state().unwrap().control, LabControl::Active);
    assert_eq!(a.state().unwrap().authorization.used_turns, 2);
    assert_eq!(b.state().unwrap().authorization.used_turns, 2);
    a.shutdown().unwrap();
    b.shutdown().unwrap();
}

#[test]
fn conversation_reopen_keeps_own_registered_native_identity_and_legacy_database() {
    let fixture = Fixture::new();
    let mut a = fixture.owner(Harness::default());
    let hb = Harness::default();
    let mut b = sibling(&a, "conversation-b", hb.clone());
    start(&mut a, "A");
    start(&mut b, "B");
    let original = b.state().unwrap().coordinator.unwrap().session_id.unwrap();
    let native = b.application.session(&original).unwrap().native_session_id;
    b.shutdown().unwrap();
    drop(b);
    let b = sibling(&a, "conversation-b", Harness::default());
    assert_eq!(b.state().unwrap().control, LabControl::Active);
    assert_eq!(
        b.state()
            .unwrap()
            .coordinator
            .unwrap()
            .session_id
            .as_deref(),
        Some(original.as_str())
    );
    assert_eq!(
        b.application.session(&original).unwrap().native_session_id,
        native
    );
    assert_eq!(
        a.private_state().join("lab.sqlite"),
        a.lease.database_path()
    );
    assert!(a.private_state().join("collaboration.sqlite").is_file());
    let other_session = a.state().unwrap().coordinator.unwrap().session_id.unwrap();
    assert!(b.application.session(&other_session).is_err());
    a.shutdown().unwrap();
}

#[test]
fn conversation_publications_import_saved_file_version_without_private_task_leakage() {
    let fixture = Fixture::new();
    let mut a = fixture.owner(Harness::default());
    let mut registry = ProjectRegistry::open(&fixture.root.join("registry")).unwrap();
    registry.register_existing(&a.registration).unwrap();
    let created = registry
        .create_conversation("project", "create-b", "B")
        .unwrap();
    let mut b = sibling(&a, &created.conversation_id, Harness::default());
    let path = fixture.root.join("work/results.txt");
    std::fs::write(&path, "original result").unwrap();
    let draft = MaterialDraft {
        title: "Result".into(),
        category: "Evidence".into(),
        tags: vec![],
        content: MaterialSource::WorkspaceFile {
            path: "results.txt".into(),
        },
        change_note: "v1".into(),
        origin: None,
        inputs: vec![],
    };
    a.write_project_material("write", "result", None, draft.clone())
        .unwrap();
    let published = registry
        .publish_material("publish", &a, "result", "1")
        .unwrap();
    std::fs::write(&path, "changed shared workspace").unwrap();
    a.write_project_material("write2", "result", Some(1), draft)
        .unwrap();
    assert_eq!(
        registry
            .publish_material("publish", &a, "result", "1")
            .unwrap(),
        published
    );
    assert_eq!(
        registry
            .publish_material("same-version", &a, "result", "1")
            .unwrap(),
        published
    );
    assert!(b.materials().unwrap().is_empty());
    let bytes = registry
        .published_material_content("project", &published.publication_id)
        .unwrap();
    let imported = b
        .import_published_material("import", "result-copy", published.clone(), Some(bytes))
        .unwrap();
    assert_eq!(imported.version, "1");
    assert_eq!(imported.origin, None);
    assert_eq!(imported.author.role, "user");
    assert_eq!(
        imported.shared_source.as_ref().unwrap().conversation_id,
        "default"
    );
    assert_eq!(imported.shared_source.as_ref().unwrap().version, "1");
    use std::io::Read;
    let mut text = String::new();
    b.material_content("result-copy", "1")
        .unwrap()
        .file
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    assert_eq!(text, "original result");
    assert_eq!(
        b.import_published_material("import", "result-copy", published.clone(), None)
            .unwrap(),
        imported
    );
    assert_eq!(registry.published_materials("project").unwrap().len(), 1);
    assert!(registry.published_materials("other-project").is_err());
    b.write_project_material(
        "write",
        "result",
        None,
        MaterialDraft {
            title: "B result".into(),
            category: "Evidence".into(),
            tags: vec![],
            content: MaterialSource::Markdown {
                text: "B's separate result".into(),
            },
            change_note: "v1".into(),
            origin: None,
            inputs: vec![],
        },
    )
    .unwrap();
    // Publication is Project-visible, but request IDs still belong to the
    // source conversation. B's identically named request cannot hit A's receipt.
    let own = registry
        .publish_material("publish", &b, "result", "1")
        .unwrap();
    assert_eq!(own.source_conversation_id, created.conversation_id);
    assert_eq!(
        own.material.content.text.as_deref(),
        Some("B's separate result")
    );
    assert_eq!(registry.published_materials("project").unwrap().len(), 2);
    let catalog = Arc::new(Mutex::new(registry));
    b.attach_project_catalog(catalog).unwrap();
    let stable = b
        .import_registered_material(
            "registered-import",
            "registered-copy",
            &published.publication_id,
        )
        .unwrap();
    let capture = std::fs::read_dir(
        a.registration
            .private_state
            .join("published-material-content"),
    )
    .unwrap()
    .next()
    .unwrap()
    .unwrap()
    .path();
    let unavailable = capture.with_extension("temporarily-unavailable");
    std::fs::rename(&capture, &unavailable).unwrap();
    assert_eq!(
        b.import_registered_material(
            "registered-import",
            "registered-copy",
            &published.publication_id
        )
        .unwrap(),
        stable
    );
    assert!(matches!(
        b.import_registered_material("fresh-import", "fresh-copy", &published.publication_id),
        Err(CollaborationError::MaterialContentUnavailable)
    ));
    std::fs::rename(unavailable, capture).unwrap();
}

#[test]
fn conversation_coordinator_publication_tools_import_then_select_deliver_and_adopt_explicitly() {
    let fixture = Fixture::new();
    let ha = Harness::default();
    let hb = Harness::default();
    let mut a = fixture.owner(ha.clone());
    let mut registry = ProjectRegistry::open(&fixture.root.join("registry")).unwrap();
    registry.register_existing(&a.registration).unwrap();
    let created = registry
        .create_conversation("project", "create-b", "B")
        .unwrap();
    let mut b = sibling(&a, &created.conversation_id, hb.clone());
    let catalog = Arc::new(Mutex::new(registry));
    a.attach_project_catalog(catalog.clone()).unwrap();
    b.attach_project_catalog(catalog).unwrap();
    start(&mut a, "Prepare a publication");
    start(&mut b, "Consume only explicit handoffs");
    let context = hb.peer("main").lock().unwrap().turns[0].1.clone();
    assert!(context.contains(&created.conversation_id));
    assert!(context.contains("share the workspace files, not private conversation state"));
    a.write_project_material(
        "note",
        "plan",
        None,
        MaterialDraft {
            title: "Source plan".into(),
            category: "Plan".into(),
            tags: vec![],
            content: MaterialSource::Markdown {
                text: "Original plan".into(),
            },
            change_note: "v1".into(),
            origin: None,
            inputs: vec![],
        },
    )
    .unwrap();
    let publication = tool(
        &mut a,
        &ha,
        "main",
        71,
        "lab_publish_material",
        json!({"material_id":"plan","version":"1"}),
    );
    let listed = tool(&mut b, &hb, "main", 72, "lab_project_materials", json!({}));
    assert_eq!(
        listed["items"][0]["publication_id"],
        publication["publication_id"]
    );
    let imported = tool(
        &mut b,
        &hb,
        "main",
        73,
        "lab_import_material",
        json!({"publication_id":publication["publication_id"],"material_id":"local-plan"}),
    );
    assert_eq!(imported["author"]["role"], "coordinator");
    assert_eq!(imported["origin"], Value::Null);
    assert_eq!(b.application.task_page(None, 20).unwrap().items.len(), 0);
    assert_eq!(b.state().unwrap().authorization.used_turns, 1);
    let sent = tool(
        &mut b,
        &hb,
        "main",
        74,
        "lab_dispatch",
        json!({"instance_id":"worker","requirements":requirement(),"inputs":[{"material_id":"local-plan","version":"1"}]}),
    );
    tick(&mut b, 3);
    let task = sent["task_id"].as_str().unwrap();
    let selected = b.task_materials(task).unwrap();
    assert!(selected.runs[0].inputs[0].delivered_turn_id.is_some());
    assert!(selected.runs[0].inputs[0].adopted_turn_id.is_none());
    let read = tool(
        &mut b,
        &hb,
        "worker",
        75,
        "lab_material_read",
        json!({"material_id":"local-plan","version":"1"}),
    );
    assert_eq!(read["material"]["content"]["text"], "Original plan");
    assert!(
        b.task_materials(task).unwrap().runs[0].inputs[0]
            .adopted_turn_id
            .is_none()
    );
    tool(
        &mut b,
        &hb,
        "worker",
        76,
        "lab_material_adopt",
        json!({"inputs":[{"material_id":"local-plan","version":"1"}]}),
    );
    assert!(
        b.task_materials(task).unwrap().runs[0].inputs[0]
            .adopted_turn_id
            .is_some()
    );
    assert!(
        !tool_descriptions(MessageAuthor::Executor)
            .iter()
            .any(|tool| tool["name"] == "lab_project_materials")
    );
    a.shutdown().unwrap();
    b.shutdown().unwrap();
}
