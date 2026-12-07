use super::*;

fn prepared() -> (Fixture, FrozenToolSet, Vec<ToolResourceRef>) {
    let fixture = Fixture::new();
    fixture
        .service
        .put_resource("create", "docs", 0, mcp())
        .unwrap();
    let request = vec![selected("docs", 1, ToolResourceKind::Mcp)];
    let frozen = fixture
        .service
        .freeze_resources(&scope(), "approve", &request)
        .unwrap();
    (fixture, frozen, request)
}

#[test]
fn pinned_resource_capture_identity_cannot_alias_another_private_root() {
    let (first, original, request) = prepared();
    let second = Fixture::new();
    let mut different = mcp();
    if let ResourceInput::Mcp { args, .. } = &mut different {
        *args = ArgumentsUpdate::Set {
            value: vec!["different secret-bearing definition".into()],
        };
    }
    second
        .service
        .put_resource("create", "docs", 0, different)
        .unwrap();
    let other = second
        .service
        .freeze_resources(&scope(), "approve", &request)
        .unwrap();
    assert_eq!(other.snapshot_id, original.snapshot_id);
    assert_ne!(other.capture_id, original.capture_id);
    assert!(
        second
            .service
            .restore_frozen_resources(&scope(), &original)
            .is_err()
    );
    assert_eq!(
        second
            .service
            .restore_frozen_resources(&scope(), &other)
            .unwrap(),
        other
    );
    assert_ne!(other, original);
    assert_eq!(
        first
            .service
            .restore_frozen_resources(&scope(), &original)
            .unwrap(),
        original
    );
}

#[test]
fn pinned_resource_recreated_slot_is_a_new_capture_not_recovery_of_the_old_one() {
    let (fixture, original, request) = prepared();
    let path = snapshot_path(&fixture, &original);
    assert!(
        path.is_absolute() && path.starts_with(fixture.root.join("private/resource-snapshots"))
    );
    fs::remove_file(&path).unwrap();
    let replacement = fixture
        .service
        .freeze_resources(&scope(), "approve", &request)
        .unwrap();
    assert!(
        fixture
            .service
            .restore_frozen_resources(&scope(), &original)
            .is_err()
    );
    assert_ne!(replacement, original);
    assert_eq!(
        fixture
            .service
            .restore_frozen_resources(&scope(), &replacement)
            .unwrap(),
        replacement
    );
}

#[test]
fn pinned_resource_foreign_slots_and_mutated_safe_manifests_are_not_trusted() {
    let (fixture, frozen, _) = prepared();
    let original_path = snapshot_path(&fixture, &frozen);
    let original = fs::read(&original_path).unwrap();
    let mut foreign = frozen.clone();
    foreign.snapshot_id = "ab".repeat(32);
    assert_ne!(foreign.snapshot_id, frozen.snapshot_id);
    let foreign_path = snapshot_path(&fixture, &foreign);
    fs::write(&foreign_path, &original).unwrap();
    assert!(
        fixture
            .service
            .restore_frozen_resources(&scope(), &foreign)
            .is_err()
    );
    assert_eq!(fs::read(&foreign_path).unwrap(), original);
    for changed in 0..3 {
        let mut wrong = frozen.clone();
        match changed {
            0 => wrong.resources[0].name = "Other resource".into(),
            1 => wrong.resources[0].requirements.clear(),
            _ => wrong.resources[0].data_flow.clear(),
        }
        assert!(
            fixture
                .service
                .restore_frozen_resources(&scope(), &wrong)
                .is_err()
        );
    }
    assert_eq!(fs::read(&original_path).unwrap(), original);
}

#[test]
fn pinned_resource_request_caps_duplicates_and_order_are_exact() {
    let fixture = Fixture::new();
    let mut all = Vec::new();
    for index in 0..33 {
        let id = format!("docs-{index}");
        let mut definition = mcp();
        if let ResourceInput::Mcp { name, .. } = &mut definition {
            *name = id.clone();
        }
        fixture
            .service
            .put_resource(&format!("create-{index}"), &id, 0, definition)
            .unwrap();
        all.push(selected(&id, 1, ToolResourceKind::Mcp));
    }
    assert!(
        fixture
            .service
            .freeze_resources(&scope(), "empty", &[])
            .is_err()
    );
    assert!(
        fixture
            .service
            .freeze_resources(&scope(), "too-many", &all)
            .is_err()
    );
    assert!(
        fixture
            .service
            .freeze_resources(&scope(), "duplicate", &[all[0].clone(), all[0].clone()])
            .is_err()
    );
    let mut alternate = all[0].clone();
    alternate.kind = ToolResourceKind::Skill;
    alternate.version = "2".into();
    assert!(
        fixture
            .service
            .freeze_resources(&scope(), "duplicate-kind", &[all[0].clone(), alternate])
            .is_err()
    );
    for invalid in ["0", "01", "-1", "18446744073709551616"] {
        let mut reference = all[0].clone();
        reference.version = invalid.into();
        assert!(
            fixture
                .service
                .freeze_resources(&scope(), "bad-version", &[reference])
                .is_err()
        );
    }
    assert_eq!(
        fixture
            .service
            .freeze_resources(&scope(), "max", &all[..32])
            .unwrap()
            .resources
            .len(),
        32
    );
    fixture
        .service
        .freeze_resources(&scope(), "two", &all[..2])
        .unwrap();
    for changed in [
        vec![all[1].clone(), all[0].clone()],
        all[..1].to_vec(),
        all[..3].to_vec(),
    ] {
        assert_eq!(
            fixture.service.freeze_resources(&scope(), "two", &changed),
            Err(AgentConfigError::CommandConflict)
        );
    }
}

#[test]
fn pinned_skill_schema_upgrade_is_explicit_and_legacy_mcp_stays_readable() {
    let fixture = Fixture::new();
    fixture
        .service
        .put_resource("mcp", "docs", 0, mcp())
        .unwrap();
    let library_path = fixture.root.join("private/resources.json");
    let old: serde_json::Value = serde_json::from_slice(&fs::read(&library_path).unwrap()).unwrap();
    assert_eq!(old["schema_version"], 1);
    assert_eq!(fixture.service.resources().unwrap().len(), 1);
    fixture
        .service
        .put_resource(
            "skill",
            "review",
            0,
            ResourceInput::Skill {
                name: "Review".into(),
                description: "Explicit import".into(),
                bundle: SkillBundle {
                    files: vec![SkillFile {
                        path: "SKILL.md".into(),
                        text: "Instructions".into(),
                    }],
                },
            },
        )
        .unwrap();
    let mut new: serde_json::Value =
        serde_json::from_slice(&fs::read(&library_path).unwrap()).unwrap();
    assert_eq!(new["schema_version"], 3);
    assert!(new["items"]["review"]["skill_import"].is_object());
    assert!(
        fixture
            .root
            .join("private/backups/resources-before-schema3-manifest.json")
            .is_file()
    );
    assert_eq!(fixture.service.resources().unwrap().len(), 2);
    new["schema_version"] = serde_json::json!(2);
    fs::write(&library_path, serde_json::to_vec(&new).unwrap()).unwrap();
    assert_eq!(
        fixture.service.resources(),
        Err(AgentConfigError::StorageUnavailable)
    );
    new["items"]["review"]
        .as_object_mut()
        .unwrap()
        .remove("skill_import");
    fs::write(&library_path, serde_json::to_vec(&new).unwrap()).unwrap();
    assert_eq!(fixture.service.resources().unwrap().len(), 2);
    new["schema_version"] = serde_json::json!(1);
    fs::write(&library_path, serde_json::to_vec(&new).unwrap()).unwrap();
    assert_eq!(
        fixture.service.resources(),
        Err(AgentConfigError::StorageUnavailable)
    );
}

fn reopen(fixture: &Fixture) -> Result<AgentConfigService, AgentConfigError> {
    AgentConfigService::open_with_acl(
        AgentConfigPaths {
            private_root: fixture.root.join("private"),
            claude_settings: fixture.root.join("native/claude.json"),
            codex_config: fixture.root.join("native/codex.toml"),
            forbidden_roots: vec![fixture.root.join("project")],
        },
        Arc::new(FakeAcl),
    )
}

#[test]
fn pinned_resource_reopen_uses_the_original_capture_not_updated_library() {
    let (fixture, frozen, request) = prepared();
    let mut next = mcp();
    if let ResourceInput::Mcp { args, .. } = &mut next {
        *args = ArgumentsUpdate::Set {
            value: vec!["changed private input".into()],
        };
    }
    fixture
        .service
        .put_resource("update", "docs", 1, next)
        .unwrap();
    let service = reopen(&fixture).unwrap();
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
        service.freeze_resources(&scope(), "new", &request),
        Err(AgentConfigError::VersionConflict)
    );
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(snapshot_path(&fixture, &frozen)).unwrap()).unwrap();
    let public = serde_json::to_string(&frozen).unwrap();
    assert!(!public.contains(record["private_digest"].as_str().unwrap()));
    assert_eq!(record["definitions"][0]["args"][1], SECRET);
}

#[test]
fn pinned_resource_corrupt_and_missing_records_never_fall_back_to_live() {
    let (fixture, frozen, request) = prepared();
    let path = snapshot_path(&fixture, &frozen);
    let original = fs::read(&path).unwrap();
    for bytes in [
        b"{truncated".to_vec(),
        {
            let mut record: serde_json::Value = serde_json::from_slice(&original).unwrap();
            record["definitions"][0]["env"]["API_KEY"] = serde_json::json!("changed secret");
            serde_json::to_vec(&record).unwrap()
        },
        {
            let mut record: serde_json::Value = serde_json::from_slice(&original).unwrap();
            record["schema_version"] = serde_json::json!(77);
            serde_json::to_vec(&record).unwrap()
        },
    ] {
        fs::write(&path, &bytes).unwrap();
        assert!(
            fixture
                .service
                .restore_frozen_resources(&scope(), &frozen)
                .is_err()
        );
        assert!(
            fixture
                .service
                .freeze_resources(&scope(), "approve", &request)
                .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }
    assert!(
        path.is_absolute() && path.starts_with(fixture.root.join("private/resource-snapshots"))
    );
    fs::remove_file(&path).unwrap();
    assert_eq!(
        fixture.service.restore_frozen_resources(&scope(), &frozen),
        Err(AgentConfigError::NotFound)
    );
}

#[test]
fn pinned_resource_hardlinks_are_rejected_on_read_and_root_reopen() {
    let (fixture, frozen, _) = prepared();
    fs::hard_link(
        snapshot_path(&fixture, &frozen),
        fixture.root.join("linked-record.json"),
    )
    .unwrap();
    assert_eq!(
        fixture.service.restore_frozen_resources(&scope(), &frozen),
        Err(AgentConfigError::UnsafePath)
    );
    assert!(reopen(&fixture).is_err());
}

#[test]
fn pinned_resource_failed_publication_returns_no_handle_and_exact_retry_recovers() {
    let fixture = Fixture::new();
    fixture
        .service
        .put_resource("create", "docs", 0, mcp())
        .unwrap();
    let blocked = fixture.root.join("private/resource-snapshots");
    fs::write(&blocked, "occupied parent").unwrap();
    let request = vec![selected("docs", 1, ToolResourceKind::Mcp)];
    assert!(
        fixture
            .service
            .freeze_resources(&scope(), "approve", &request)
            .is_err()
    );
    assert_eq!(fs::read_to_string(&blocked).unwrap(), "occupied parent");
    assert!(blocked.is_absolute() && blocked == fixture.root.join("private/resource-snapshots"));
    fs::remove_file(&blocked).unwrap();
    fs::create_dir(&blocked).unwrap();
    fs::write(
        blocked.join(".prismlab-config-interrupted.tmp"),
        "partial private bytes",
    )
    .unwrap();
    let frozen = fixture
        .service
        .freeze_resources(&scope(), "approve", &request)
        .unwrap();
    assert!(snapshot_path(&fixture, &frozen).is_file());
    assert_eq!(
        fixture
            .service
            .restore_frozen_resources(&scope(), &frozen)
            .unwrap(),
        frozen
    );
}

#[test]
fn pinned_resource_http_headers_and_package_content_stay_out_of_safe_manifests() {
    let fixture = Fixture::new();
    fixture
        .service
        .put_resource(
            "create",
            "remote",
            0,
            ResourceInput::Mcp {
                name: "Remote docs".into(),
                description: "No connection in this test".into(),
                transport: McpTransport::Http,
                command: None,
                url: Some("https://mcp.example.com/service".into()),
                args: ArgumentsUpdate::Clear,
                env: BTreeMap::new(),
                headers: BTreeMap::from([(
                    "Authorization".into(),
                    SecretUpdate::Set {
                        value: SECRET.into(),
                    },
                )]),
                allow_private_network: false,
            },
        )
        .unwrap();
    let frozen = fixture
        .service
        .freeze_resources(
            &scope(),
            "approve",
            &[selected("remote", 1, ToolResourceKind::Mcp)],
        )
        .unwrap();
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(snapshot_path(&fixture, &frozen)).unwrap()).unwrap();
    assert_eq!(record["definitions"][0]["headers"]["Authorization"], SECRET);
    let public = serde_json::to_string(&frozen).unwrap();
    for private in [SECRET, "Authorization", "mcp.example.com", "private_digest"] {
        assert!(!public.contains(private));
    }
    assert!(
        frozen.resources[0]
            .requirements
            .contains(&prismlab_application::ResourceRequirement::ConnectNetwork)
    );
}
