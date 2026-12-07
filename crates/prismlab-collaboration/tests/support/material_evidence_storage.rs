use super::*;
use prismlab_application::{MaterialEvidenceOwner, TextExcerptRequest, TextLineRange};

fn receiver(
    source: &ProjectController,
    registration: ConversationRegistration,
) -> ProjectController {
    ProjectController::open_conversation(
        source.lease.clone(),
        source.registration.clone(),
        registration,
        "user-token".into(),
        Box::new(FakeFactory(Harness::default())),
        "http://127.0.0.1:1/api/bridge/v1".into(),
    )
    .unwrap()
}

fn excerpt(
    owner: &ProjectController,
    id: &str,
) -> Result<prismlab_application::TextExcerpt, MaterialExcerptError> {
    material_text_excerpt(
        MaterialEvidenceOwner {
            project_id: owner.registration.project_id.clone(),
            conversation_id: owner.conversation_registration.conversation_id.clone(),
        },
        owner.material_content(id, "1").unwrap(),
        TextExcerptRequest {
            range: TextLineRange {
                start_line: 1,
                end_line: None,
            },
            cursor: None,
        },
    )
}

#[test]
fn evidence_digest_and_legacy_absence_survive_all_publication_replay_paths() {
    for mode in ["recorded", "missing", "null"] {
        let fixture = Fixture::new();
        let mut source = fixture.owner(Harness::default());
        capture(&mut source, &fixture.root);
        if mode != "recorded" {
            let db = rusqlite::Connection::open(source.lease.database_path()).unwrap();
            let expression = if mode == "missing" {
                "json_remove(record,'$.captured_digest')"
            } else {
                "json_set(record,'$.captured_digest',NULL)"
            };
            db.execute_batch(&format!(
                "UPDATE material_versions SET record={expression} WHERE material_id='input'"
            ))
            .unwrap();
        }
        let expected = source
            .application
            .material_captured_digest("input", "1")
            .unwrap();
        assert_eq!(expected.is_some(), mode == "recorded");
        let mut registry = ProjectRegistry::open(&fixture.root.join("registry")).unwrap();
        registry.register_existing(&source.registration).unwrap();
        let publication = registry
            .publish_material("publish", &source, "input", "1")
            .unwrap();
        assert!(
            serde_json::to_value(&publication)
                .unwrap()
                .get("captured_digest")
                .is_none()
        );
        drop(registry);
        let mut registry = ProjectRegistry::open(&fixture.root.join("registry")).unwrap();
        assert_eq!(
            registry
                .publish_material("publish", &source, "input", "1")
                .unwrap(),
            publication
        );
        assert_eq!(
            registry
                .publish_material("another-publish", &source, "input", "1")
                .unwrap(),
            publication
        );
        assert_eq!(
            registry.published_materials("project").unwrap(),
            vec![publication.clone()]
        );
        assert_eq!(
            registry
                .published_material("project", &publication.publication_id)
                .unwrap(),
            publication
        );
        let mut bytes = registry
            .published_material_content("project", &publication.publication_id)
            .unwrap();
        assert_eq!(bytes.expected_digest, expected);
        let mut old_read = String::new();
        std::io::Read::read_to_string(bytes.file.as_mut().unwrap(), &mut old_read).unwrap();
        assert_eq!(old_read, "source A");
        let registration = registry
            .create_conversation("project", "new-receiver", "Receiver")
            .unwrap();
        let mut target = receiver(&source, registration);
        let catalog = Arc::new(Mutex::new(registry));
        target.attach_project_catalog(catalog.clone()).unwrap();
        let imported = target
            .import_registered_material("import", "copied", &publication.publication_id)
            .unwrap();
        assert_eq!(
            target
                .application
                .material_captured_digest("copied", "1")
                .unwrap(),
            expected
        );
        let before = target
            .application
            .material_snapshot_file("copied", "1")
            .unwrap();
        assert_eq!(
            target
                .import_registered_material("import", "copied", &publication.publication_id)
                .unwrap(),
            imported
        );
        assert_eq!(
            target
                .application
                .material_snapshot_file("copied", "1")
                .unwrap(),
            before
        );
        let repeated = catalog
            .lock()
            .unwrap()
            .publish_material("republish", &target, "copied", "1")
            .unwrap();
        assert_eq!(
            catalog
                .lock()
                .unwrap()
                .published_material_content("project", &repeated.publication_id)
                .unwrap()
                .expected_digest,
            expected
        );
        if mode == "recorded" {
            assert_eq!(excerpt(&target, "copied").unwrap().text, "source A");
        } else {
            assert_eq!(
                excerpt(&target, "copied"),
                Err(MaterialExcerptError::DigestUnavailable)
            );
        }
    }
}

#[test]
fn evidence_private_publication_digest_corruption_never_degrades_to_legacy() {
    let fixture = Fixture::new();
    let mut source = fixture.owner(Harness::default());
    capture(&mut source, &fixture.root);
    let mut registry = ProjectRegistry::open(&fixture.root.join("registry")).unwrap();
    registry.register_existing(&source.registration).unwrap();
    let publication = registry
        .publish_material("publish", &source, "input", "1")
        .unwrap();
    let db = rusqlite::Connection::open(fixture.root.join("registry/projects.sqlite")).unwrap();
    let original: String = db
        .query_row("SELECT record FROM published_materials", [], |r| r.get(0))
        .unwrap();
    let original: Value = serde_json::from_str(&original).unwrap();
    for invalid in [
        json!("AB".repeat(32)),
        json!("0".repeat(63)),
        json!(7),
        json!({"bad":"digest"}),
    ] {
        let mut record = original.clone();
        record["captured_digest"] = invalid;
        db.execute(
            "UPDATE published_materials SET record=?1",
            [record.to_string()],
        )
        .unwrap();
        assert_eq!(
            registry.published_material("project", &publication.publication_id),
            Err(CollaborationError::CorruptStore)
        );
        assert!(registry.published_materials("project").is_err());
        assert!(
            registry
                .published_material_content("project", &publication.publication_id)
                .is_err()
        );
        assert!(
            registry
                .publish_material("publish", &source, "input", "1")
                .is_err()
        );
    }
    let mut non_file = original.clone();
    non_file["material"]["kind"] = json!("markdown");
    db.execute(
        "UPDATE published_materials SET record=?1",
        [non_file.to_string()],
    )
    .unwrap();
    assert_eq!(
        registry.published_material("project", &publication.publication_id),
        Err(CollaborationError::CorruptStore)
    );
    for absent in [false, true] {
        let mut legacy = original.clone();
        if absent {
            legacy.as_object_mut().unwrap().remove("captured_digest");
        } else {
            legacy["captured_digest"] = Value::Null;
        }
        db.execute(
            "UPDATE published_materials SET record=?1",
            [legacy.to_string()],
        )
        .unwrap();
        assert_eq!(
            registry
                .published_material_content("project", &publication.publication_id)
                .unwrap()
                .expected_digest,
            None
        );
    }
}

#[test]
fn evidence_inline_original_bytes_survive_legacy_publish_and_import() {
    let fixture = Fixture::new();
    let mut source = fixture.owner(Harness::default());
    let text = "\u{feff}原文\r\n🧪\n";
    source
        .write_project_material(
            "note",
            "input",
            None,
            MaterialDraft {
                title: "Inline source".into(),
                category: "evidence".into(),
                tags: vec![],
                content: MaterialSource::Markdown { text: text.into() },
                change_note: "old note".into(),
                origin: None,
                inputs: vec![],
            },
        )
        .unwrap();
    let db = rusqlite::Connection::open(source.lease.database_path()).unwrap();
    db.execute_batch("UPDATE material_versions SET record=json_remove(record,'$.captured_digest')")
        .unwrap();
    let expected = excerpt(&source, "input").unwrap();
    let mut registry = ProjectRegistry::open(&fixture.root.join("registry")).unwrap();
    registry.register_existing(&source.registration).unwrap();
    let publication = registry
        .publish_material("publish", &source, "input", "1")
        .unwrap();
    let registration = registry
        .create_conversation("project", "target", "Receiver")
        .unwrap();
    let mut target = receiver(&source, registration);
    target
        .attach_project_catalog(Arc::new(Mutex::new(registry)))
        .unwrap();
    target
        .import_registered_material("import", "copied", &publication.publication_id)
        .unwrap();
    assert_eq!(
        target
            .application
            .material_captured_digest("copied", "1")
            .unwrap(),
        None
    );
    let actual = excerpt(&target, "copied").unwrap();
    assert_eq!(actual.text, text);
    assert_eq!(
        actual.reference.content_digest,
        expected.reference.content_digest
    );
    assert_eq!(
        actual.reference.integrity_origin,
        prismlab_application::MaterialIntegrityOrigin::AuthoritativeInlineRecord
    );
}

#[test]
fn evidence_publication_insert_failure_has_no_reference_or_command_and_can_retry() {
    let fixture = Fixture::new();
    let mut source = fixture.owner(Harness::default());
    capture(&mut source, &fixture.root);
    let expected = source
        .application
        .material_captured_digest("input", "1")
        .unwrap();
    let mut registry = ProjectRegistry::open(&fixture.root.join("registry")).unwrap();
    registry.register_existing(&source.registration).unwrap();
    let db = rusqlite::Connection::open(fixture.root.join("registry/projects.sqlite")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_publication BEFORE INSERT ON published_materials BEGIN SELECT RAISE(ABORT,'fixture'); END").unwrap();
    assert_eq!(
        registry.publish_material("publish", &source, "input", "1"),
        Err(CollaborationError::Storage)
    );
    assert!(registry.published_materials("project").unwrap().is_empty());
    let commands: u64 = db
        .query_row("SELECT COUNT(*) FROM publication_commands", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(commands, 0);
    db.execute_batch("DROP TRIGGER fail_publication").unwrap();
    let publication = registry
        .publish_material("publish", &source, "input", "1")
        .unwrap();
    assert_eq!(
        registry
            .published_material_content("project", &publication.publication_id)
            .unwrap()
            .expected_digest,
        expected
    );
}

#[test]
fn evidence_version_insert_failure_does_not_publish_digest_or_command() {
    let fixture = Fixture::new();
    let mut source = fixture.owner(Harness::default());
    std::fs::write(fixture.root.join("work/input.txt"), "source A").unwrap();
    let db = rusqlite::Connection::open(source.lease.database_path()).unwrap();
    db.execute_batch("CREATE TRIGGER fail_capture BEFORE INSERT ON material_versions BEGIN SELECT RAISE(ABORT,'fixture'); END").unwrap();
    let draft = MaterialDraft {
        title: "Source".into(),
        category: "evidence".into(),
        tags: vec![],
        content: MaterialSource::WorkspaceFile {
            path: "input.txt".into(),
        },
        change_note: "capture".into(),
        origin: None,
        inputs: vec![],
    };
    assert_eq!(
        source.write_project_material("capture", "input", None, draft.clone()),
        Err(CollaborationError::Storage)
    );
    assert_eq!(
        source.material("input", None),
        Err(CollaborationError::NotFound)
    );
    let commands: u64 = db
        .query_row("SELECT COUNT(*) FROM material_commands", [], |r| r.get(0))
        .unwrap();
    assert_eq!(commands, 0);
    db.execute_batch("DROP TRIGGER fail_capture").unwrap();
    source
        .write_project_material("capture", "input", None, draft)
        .unwrap();
    assert!(
        source
            .application
            .material_captured_digest("input", "1")
            .unwrap()
            .is_some()
    );
    assert_eq!(excerpt(&source, "input").unwrap().text, "source A");
}

#[test]
fn evidence_file_excerpt_rejects_invalid_utf8_after_the_requested_line() {
    let fixture = Fixture::new();
    let mut source = fixture.owner(Harness::default());
    capture(&mut source, &fixture.root);
    std::fs::write(
        fixture.root.join("work/bad.txt"),
        b"readable first line\n\xff",
    )
    .unwrap();
    source
        .write_project_material(
            "bad-capture",
            "bad",
            None,
            MaterialDraft {
                title: "Invalid tail".into(),
                category: "evidence".into(),
                tags: vec![],
                content: MaterialSource::WorkspaceFile {
                    path: "bad.txt".into(),
                },
                change_note: "raw bytes".into(),
                origin: None,
                inputs: vec![],
            },
        )
        .unwrap();
    let result = material_text_excerpt(
        MaterialEvidenceOwner {
            project_id: "project".into(),
            conversation_id: "default".into(),
        },
        source.material_content("bad", "1").unwrap(),
        TextExcerptRequest {
            range: TextLineRange {
                start_line: 1,
                end_line: Some(1),
            },
            cursor: None,
        },
    );
    assert_eq!(result, Err(MaterialExcerptError::NotText));
}
