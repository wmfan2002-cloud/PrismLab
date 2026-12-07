use super::*;

#[path = "snapshot_failures.rs"]
mod snapshot_failures;
use prismlab_application::{FrozenToolSet, ToolResourceKind, ToolResourceRef, ToolResourceScope};

fn scope() -> ToolResourceScope {
    ToolResourceScope {
        project_id: "project".into(),
        conversation_id: "conversation".into(),
    }
}
fn selected(id: &str, version: u64, kind: ToolResourceKind) -> ToolResourceRef {
    ToolResourceRef {
        resource_id: id.into(),
        version: version.to_string(),
        kind,
    }
}
fn snapshot_path(fixture: &Fixture, frozen: &FrozenToolSet) -> PathBuf {
    fixture
        .root
        .join("private/resource-snapshots")
        .join(format!("{}.json", frozen.snapshot_id))
}

#[test]
fn pinned_resource_snapshot_replays_real_private_values_after_library_delete_and_corruption() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    service.put_resource("create", "docs", 0, mcp()).unwrap();
    let request = vec![selected("docs", 1, ToolResourceKind::Mcp)];
    let frozen = service
        .freeze_resources(&scope(), "approve", &request)
        .unwrap();
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(snapshot_path(&fixture, &frozen)).unwrap()).unwrap();
    assert_eq!(record["definitions"][0]["args"][1], SECRET);
    assert_eq!(record["definitions"][0]["env"]["API_KEY"], SECRET);
    assert!(!serde_json::to_string(&frozen).unwrap().contains(SECRET));
    assert!(!format!("{frozen:?}").contains(SECRET));
    service.delete_resource("delete", "docs", 1).unwrap();
    fs::write(
        fixture.root.join("private/resources.json"),
        "corrupt live library",
    )
    .unwrap();
    assert_eq!(
        service
            .freeze_resources(&scope(), "approve", &request)
            .unwrap(),
        frozen
    );
    assert_eq!(
        service.restore_frozen_resources(&scope(), &frozen).unwrap(),
        frozen
    );
    assert_eq!(
        fs::read_to_string(fixture.root.join("native/codex.toml")).unwrap(),
        "model = 'keep'\n"
    );
    assert!(!fixture.root.join("project").exists());
}

#[test]
fn pinned_resource_commands_bind_scope_kind_version_and_entire_request() {
    let fixture = Fixture::new();
    let service = &fixture.service;
    service.put_resource("create", "docs", 0, mcp()).unwrap();
    let request = vec![selected("docs", 1, ToolResourceKind::Mcp)];
    let frozen = service
        .freeze_resources(&scope(), "approve", &request)
        .unwrap();
    for changed in [
        vec![selected("docs", 2, ToolResourceKind::Mcp)],
        vec![selected("docs", 1, ToolResourceKind::Skill)],
        vec![selected("other", 1, ToolResourceKind::Mcp)],
    ] {
        assert_eq!(
            service.freeze_resources(&scope(), "approve", &changed),
            Err(AgentConfigError::CommandConflict)
        );
    }
    let mut other = scope();
    other.conversation_id = "other".into();
    assert!(service.restore_frozen_resources(&other, &frozen).is_err());
    let separate = service
        .freeze_resources(&other, "approve", &request)
        .unwrap();
    assert_ne!(separate.snapshot_id, frozen.snapshot_id);
    assert_eq!(
        service.freeze_resources(
            &scope(),
            "new-approval",
            &[selected("docs", 2, ToolResourceKind::Mcp)]
        ),
        Err(AgentConfigError::VersionConflict)
    );
}

#[test]
fn pinned_skill_snapshot_has_exact_package_bytes_and_explicit_unverified_metadata() {
    let fixture = Fixture::new();
    let body = "---\nname: review\ndescription: Review\n---\nPrivate instructions.";
    fixture
        .service
        .put_resource(
            "create",
            "review",
            0,
            ResourceInput::Skill {
                name: "Review".into(),
                description: "Explicit package".into(),
                bundle: SkillBundle {
                    files: vec![SkillFile {
                        path: "SKILL.md".into(),
                        text: body.into(),
                    }],
                },
            },
        )
        .unwrap();
    let views = fixture.service.resources().unwrap();
    assert!(matches!(
        &views[0].definition,
        ResourceDefinitionView::Skill {
            native_format_verified: false,
            ..
        }
    ));
    assert!(!serde_json::to_string(&views).unwrap().contains(body));
    let frozen = fixture
        .service
        .freeze_resources(
            &scope(),
            "approve",
            &[selected("review", 1, ToolResourceKind::Skill)],
        )
        .unwrap();
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(snapshot_path(&fixture, &frozen)).unwrap()).unwrap();
    assert_eq!(record["definitions"][0]["bundle"]["files"][0]["text"], body);
    assert_eq!(frozen.resources[0].reference.kind, ToolResourceKind::Skill);
    assert!(!serde_json::to_string(&frozen).unwrap().contains(body));
    assert_eq!(
        fixture
            .service
            .restore_frozen_resources(&scope(), &frozen)
            .unwrap(),
        frozen
    );
}
