mod support;
use prismlab_application::*;
use support::*;

fn draft() -> MaterialDraft {
    MaterialDraft {
        title: "Imported note".into(),
        category: "Evidence".into(),
        tags: vec![],
        content: MaterialSource::Markdown {
            text: "Saved source".into(),
        },
        change_note: "Explicit publication".into(),
        origin: None,
        inputs: vec![],
    }
}
fn content() -> PreparedMaterialContent {
    PreparedMaterialContent {
        view: MaterialContentView {
            media_type: "text/markdown".into(),
            byte_length: "12".into(),
            file_name: None,
            source_path: None,
            external_url: None,
            preview: "text".into(),
            text: Some("Saved source".into()),
        },
        snapshot_file: None,
        captured_digest: None,
    }
}
fn source() -> SharedMaterialSource {
    SharedMaterialSource {
        publication_id: "publication-one".into(),
        project_id: "project".into(),
        conversation_id: "source-team".into(),
        conversation_name: "Source team".into(),
        material_id: "source-note".into(),
        version: "7".into(),
        origin: Some(MaterialOrigin {
            task_id: "foreign-task".into(),
            run_id: Some("foreign-run".into()),
            revision: 3,
        }),
    }
}

#[test]
fn explicit_import_keeps_cross_team_provenance_without_rebinding_foreign_tasks() {
    let file = FileDb::new();
    let mut app = file.app();
    let imported = app
        .import_shared_material("user", "import", "local", draft(), content(), source(), 11)
        .unwrap();
    assert_eq!(imported.origin, None);
    assert_eq!(imported.inputs, vec![]);
    assert_eq!(imported.author.role, "user");
    assert_eq!(imported.shared_source, Some(source()));
    assert_eq!(
        app.shared_material_replay("user", "import", "local", &draft(), &source())
            .unwrap(),
        Some(imported.clone())
    );
    assert_eq!(
        app.import_shared_material("user", "import", "local", draft(), content(), source(), 22)
            .unwrap(),
        imported
    );
    let mut different = source();
    different.version = "8".into();
    assert_eq!(
        app.shared_material_replay("user", "import", "local", &draft(), &different),
        Err(ApplicationError::IdempotencyConflict)
    );
    assert_eq!(
        app.import_shared_material(
            "user",
            "another-command",
            "local",
            draft(),
            content(),
            source(),
            22
        ),
        Err(ApplicationError::VersionConflict)
    );
    let mut changed = draft();
    changed.change_note = "Local revision".into();
    app.write_material("user", "edit", "local", Some(1), changed, content(), 33)
        .unwrap();
    assert!(
        app.material("local", Some("2"))
            .unwrap()
            .shared_source
            .is_none()
    );
    drop(app);
    assert_eq!(
        file.app()
            .material("local", Some("1"))
            .unwrap()
            .shared_source,
        Some(source())
    );
}

#[test]
fn only_user_or_coordinator_can_import_an_explicit_same_project_publication() {
    let file = FileDb::new();
    let mut app = file.app();
    for actor in ["worker", "runtime", "dispatch", "anonymous"] {
        assert_eq!(
            app.import_shared_material(actor, "import", "local", draft(), content(), source(), 1),
            Err(ApplicationError::Forbidden)
        );
    }
    let mut wrong = source();
    wrong.project_id = "other-project".into();
    assert_eq!(
        app.import_shared_material("user", "import", "local", draft(), content(), wrong, 1),
        Err(ApplicationError::Forbidden)
    );
    let mut forged = draft();
    forged.origin = source().origin;
    assert_eq!(
        app.import_shared_material("user", "import", "local", forged, content(), source(), 1),
        Err(ApplicationError::Forbidden)
    );
    let mut invalid = source();
    invalid.version = "0".into();
    assert_eq!(
        app.import_shared_material("user", "import", "local", draft(), content(), invalid, 1),
        Err(ApplicationError::InvalidInput)
    );
    let imported = app
        .import_shared_material(
            "coordinator",
            "import",
            "local",
            draft(),
            content(),
            source(),
            1,
        )
        .unwrap();
    assert_eq!(imported.author.role, "coordinator");
    assert_eq!(imported.author.instance_id.as_deref(), Some("coordinator"));
}
