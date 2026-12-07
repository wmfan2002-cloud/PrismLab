use super::*;
use prismlab_application::{MaterialDraft, MaterialSource};

#[path = "material_evidence_storage.rs"]
mod storage;

fn capture(owner: &mut ProjectController, root: &std::path::Path) {
    std::fs::write(root.join("work/input.txt"), "source A").unwrap();
    owner
        .write_project_material(
            "capture",
            "input",
            None,
            MaterialDraft {
                title: "Exact source".into(),
                category: "evidence".into(),
                tags: vec![],
                content: MaterialSource::WorkspaceFile {
                    path: "input.txt".into(),
                },
                change_note: "Captured bytes".into(),
                origin: None,
                inputs: vec![],
            },
        )
        .unwrap();
}

#[test]
fn evidence_publication_rejects_same_length_authoritative_corruption() {
    let fixture = Fixture::new();
    let mut owner = fixture.owner(Harness::default());
    capture(&mut owner, &fixture.root);
    let name = owner
        .application
        .material_snapshot_file("input", "1")
        .unwrap()
        .unwrap();
    std::fs::write(
        owner.private_state().join("material-content").join(name),
        "source B",
    )
    .unwrap();
    let mut registry = ProjectRegistry::open(&fixture.root.join("registry")).unwrap();
    registry.register_existing(&owner.registration).unwrap();
    assert_eq!(
        registry.publish_material("publish", &owner, "input", "1"),
        Err(CollaborationError::MaterialSourceChanged)
    );
    assert!(registry.published_materials("project").unwrap().is_empty());
}

#[test]
fn evidence_import_rejects_replaced_bytes_with_unchanged_public_metadata() {
    let fixture = Fixture::new();
    let mut source = fixture.owner(Harness::default());
    capture(&mut source, &fixture.root);
    let mut registry = ProjectRegistry::open(&fixture.root.join("registry")).unwrap();
    registry.register_existing(&source.registration).unwrap();
    let publication = registry
        .publish_material("publish", &source, "input", "1")
        .unwrap();
    let mut content = registry
        .published_material_content("project", &publication.publication_id)
        .unwrap();
    let replacement = fixture.root.join("work/replacement.txt");
    std::fs::write(&replacement, "source B").unwrap();
    // The trusted host boundary still has to verify that the supplied bytes
    // match the exact private publication record, not just its public view.
    content.file = Some(std::fs::File::open(replacement).unwrap());
    let mut receiver = ProjectController::open_conversation(
        source.lease.clone(),
        source.registration.clone(),
        ConversationRegistration {
            project_id: "project".into(),
            conversation_id: "receiver".into(),
            name: "Receiver".into(),
        },
        "user-token".into(),
        Box::new(FakeFactory(Harness::default())),
        "http://127.0.0.1:1/api/bridge/v1".into(),
    )
    .unwrap();
    assert_eq!(
        receiver.import_published_material("import", "copied", publication, Some(content)),
        Err(CollaborationError::MaterialSourceChanged)
    );
    assert_eq!(
        receiver.material("copied", None),
        Err(CollaborationError::NotFound)
    );
}
