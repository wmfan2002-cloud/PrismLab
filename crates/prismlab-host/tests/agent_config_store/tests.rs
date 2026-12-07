use super::*;
use crate::NativeRuntime;

struct FailSecondPiWrite {
    armed: std::sync::atomic::AtomicBool,
    copies: AtomicU64,
}
impl AclBackend for FailSecondPiWrite {
    fn secure_private_directory(&self, _: &std::path::Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
    fn copy_acl(&self, _: &std::path::Path, _: &std::path::Path) -> Result<(), AgentConfigError> {
        if self.armed.load(Ordering::SeqCst) && self.copies.fetch_add(1, Ordering::SeqCst) == 1 {
            return Err(AgentConfigError::StorageUnavailable);
        }
        Ok(())
    }
}

fn pi_fixture(acl: Arc<dyn AclBackend>) -> Fixture {
    let mut fixture = Fixture::new();
    let paths = fixture.service.paths.clone();
    let settings = fixture.root.join("pi/settings.json");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(
        &settings,
        "{\"defaultProvider\":\"mine\",\"defaultModel\":\"a\",\"enabledModels\":[]}",
    )
    .unwrap();
    fs::write(
        settings.with_file_name("models.json"),
        "{\"providers\":{\"mine\":{\"apiKey\":\"old\"}}}",
    )
    .unwrap();
    fixture.service = AgentConfigService::open_with_targets(
        paths,
        BTreeMap::from([(ConfigRuntime::Pi, settings)]),
        acl,
    )
    .unwrap();
    let mut channel = input();
    channel.protocol = ApiProtocol::OpenaiChat;
    channel.auth = ApiAuthentication::Bearer;
    fixture
        .service
        .put_channel("save", "pi", 0, channel)
        .unwrap();
    fixture
}

fn pi_preview(
    fixture: &Fixture,
    action: NativeConfigAction,
    expected_version: u64,
) -> NativeConfigPreview {
    fixture
        .service
        .preview(NativePreviewRequest {
            runtime: ConfigRuntime::Pi,
            expected_version,
            action,
        })
        .unwrap()
}

#[test]
fn pi_second_write_failure_rolls_back_only_its_first_write_and_releases_pending() {
    for restoring in [false, true] {
        let acl = Arc::new(FailSecondPiWrite {
            armed: std::sync::atomic::AtomicBool::new(false),
            copies: AtomicU64::new(0),
        });
        let fixture = pi_fixture(acl.clone());
        let apply = NativeConfigAction::Apply {
            channel_id: "pi".into(),
            channel_version: 1,
        };
        let preview = pi_preview(&fixture, apply, 0);
        let settings = fixture.service.target(ConfigRuntime::Pi).unwrap();
        if restoring {
            fixture
                .service
                .confirm("initial", &preview.preview_id, 0, true)
                .unwrap();
        }
        let before_settings = fs::read(settings).unwrap();
        let before_models = fs::read(settings.with_file_name("models.json")).unwrap();
        let preview = if restoring {
            pi_preview(&fixture, NativeConfigAction::Restore, 1)
        } else {
            preview
        };
        acl.armed.store(true, Ordering::SeqCst);
        acl.copies.store(0, Ordering::SeqCst);
        assert_eq!(
            fixture.service.confirm(
                "interrupted",
                &preview.preview_id,
                preview.expected_version,
                true
            ),
            Err(AgentConfigError::StorageUnavailable)
        );
        assert_eq!(fs::read(settings).unwrap(), before_settings);
        assert_eq!(
            fs::read(settings.with_file_name("models.json")).unwrap(),
            before_models
        );
        assert!(
            !fixture
                .service
                .applied(ConfigRuntime::Pi)
                .unwrap()
                .pending_write
        );
        assert!(matches!(
            fixture.service.operation("interrupted").unwrap(),
            AgentConfigOperation::NativeAborted { .. }
        ));
        fixture
            .service
            .put_channel("other", "other", 0, input())
            .unwrap();
        // Empty scope means unrestricted in Pi; applying a channel preserves it.
        assert!(
            fs::read_to_string(settings)
                .unwrap()
                .contains("\"enabledModels\":[]")
        );
    }
}

#[test]
fn pi_crash_after_one_file_requires_previewed_rollback_and_preserves_external_edits() {
    for externally_changed in [false, true] {
        let fixture = pi_fixture(Arc::new(FakeAcl));
        let settings = fixture
            .service
            .target(ConfigRuntime::Pi)
            .unwrap()
            .to_owned();
        let old_settings = fs::read(&settings).unwrap();
        let old_models = fs::read(settings.with_file_name("models.json")).unwrap();
        let preview = pi_preview(
            &fixture,
            NativeConfigAction::Apply {
                channel_id: "pi".into(),
                channel_version: 1,
            },
            0,
        );
        let prepared = fixture
            .service
            .previews
            .lock()
            .unwrap()
            .remove(&preview.preview_id)
            .unwrap();
        let mut applied = fixture.service.load_applied().unwrap();
        fixture
            .service
            .stage_write(&mut applied, &prepared, "crashed")
            .unwrap();
        let files = PiDocuments::parse(prepared.after.as_deref()).unwrap();
        fs::write(
            settings.with_file_name("models.json"),
            files.models.unwrap(),
        )
        .unwrap();
        let reopened = AgentConfigService::open_with_targets(
            fixture.service.paths.clone(),
            fixture.service.additional_targets.clone(),
            Arc::new(FakeAcl),
        )
        .unwrap();
        assert!(reopened.applied(ConfigRuntime::Pi).unwrap().pending_write);
        if externally_changed {
            fs::write(&settings, "{\"userChanged\":true}").unwrap();
            assert!(matches!(
                reopened.preview(NativePreviewRequest {
                    runtime: ConfigRuntime::Pi,
                    expected_version: 0,
                    action: NativeConfigAction::Rollback
                }),
                Err(AgentConfigError::ConfigDrift(_))
            ));
            assert_eq!(
                fs::read_to_string(&settings).unwrap(),
                "{\"userChanged\":true}"
            );
        } else {
            let p = reopened
                .preview(NativePreviewRequest {
                    runtime: ConfigRuntime::Pi,
                    expected_version: 0,
                    action: NativeConfigAction::Rollback,
                })
                .unwrap();
            assert_eq!(
                reopened.confirm_for(
                    "undo",
                    &p.preview_id,
                    0,
                    false,
                    ConfigRuntime::Pi,
                    NativeActionKind::Rollback
                ),
                Err(AgentConfigError::ConfirmationRequired)
            );
            reopened
                .confirm_for(
                    "undo",
                    &p.preview_id,
                    0,
                    true,
                    ConfigRuntime::Pi,
                    NativeActionKind::Rollback,
                )
                .unwrap();
            assert_eq!(fs::read(&settings).unwrap(), old_settings);
            assert_eq!(
                fs::read(settings.with_file_name("models.json")).unwrap(),
                old_models
            );
            assert!(!reopened.applied(ConfigRuntime::Pi).unwrap().pending_write);
            assert!(matches!(
                reopened.operation("crashed").unwrap(),
                AgentConfigOperation::NativeAborted { .. }
            ));
            reopened.put_channel("other", "other", 0, input()).unwrap();
        }
    }
}
use std::{
    fs,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct FakeAcl;

impl AclBackend for FakeAcl {
    fn secure_private_directory(&self, _: &std::path::Path) -> Result<(), AgentConfigError> {
        Ok(())
    }

    fn copy_acl(&self, _: &std::path::Path, _: &std::path::Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
}

struct Fixture {
    root: PathBuf,
    service: AgentConfigService,
}

impl Fixture {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "prismlab-agent-config-store-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("project")).unwrap();
        let service = AgentConfigService::open_with_acl(
            AgentConfigPaths {
                private_root: root.join("private"),
                claude_settings: root.join("claude/settings.json"),
                codex_config: root.join("codex/config.toml"),
                forbidden_roots: vec![root.join("project")],
            },
            Arc::new(FakeAcl),
        )
        .unwrap();
        Self { root, service }
    }

    fn stage(
        &self,
        action: NativeConfigAction,
        expected_version: u64,
        command: &str,
    ) -> PreparedWrite {
        let preview = self
            .service
            .preview(NativePreviewRequest {
                runtime: NativeRuntime::Claude,
                expected_version,
                action,
            })
            .unwrap();
        let prepared = self
            .service
            .previews
            .lock()
            .unwrap()
            .remove(&preview.preview_id)
            .unwrap();
        let mut applied = self.service.load_applied().unwrap();
        self.service
            .stage_write(&mut applied, &prepared, command)
            .unwrap();
        prepared
    }

    fn seed(&self) {
        self.service
            .put_channel("save-alpha", "alpha", 0, input())
            .unwrap();
    }

    fn publish(&self, prepared: &PreparedWrite) {
        let target = &prepared.preview.target_path;
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        match &prepared.after {
            Some(bytes) => fs::write(target, bytes).unwrap(),
            None => {
                if target.exists() {
                    fs::remove_file(target).unwrap();
                }
            }
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let (Ok(root), Ok(parent)) = (
            fs::canonicalize(&self.root),
            fs::canonicalize(std::env::temp_dir()),
        ) && root.parent() == Some(parent.as_path())
            && root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("prismlab-agent-config-store-")
        {
            let _ = fs::remove_dir_all(root);
        }
    }
}

fn input() -> ChannelInput {
    ChannelInput {
        name: "synthetic".into(),
        preset_id: None,
        provider_label: "synthetic".into(),
        protocol: ApiProtocol::AnthropicMessages,
        base_url: "https://synthetic.example/api".into(),
        auth: ApiAuthentication::XApiKey,
        key: SecretUpdate::Set {
            value: "synthetic-secret-not-a-real-key".into(),
        },
        models: vec![],
        headers: Default::default(),
        http_proxy: None,
        default_model: Some("synthetic-model".into()),
        allow_loopback_http: false,
    }
}

fn apply() -> NativeConfigAction {
    NativeConfigAction::Apply {
        channel_id: "alpha".into(),
        channel_version: 1,
    }
}

#[test]
fn unchanged_channels_preserve_the_stored_record_and_do_not_overflow_the_revision() {
    let fixture = Fixture::new();
    fixture.seed();
    let before = fixture.service.load_channels().unwrap();
    let saved = serde_json::to_value(&before.channels["alpha"]).unwrap();
    let mut same = input();
    same.key = SecretUpdate::Keep;
    fixture
        .service
        .put_channel("unchanged", "alpha", 1, same)
        .unwrap();
    let mut file = fixture.service.load_channels().unwrap();
    assert_eq!(
        serde_json::to_value(&file.channels["alpha"]).unwrap(),
        saved
    );
    assert!(file.commands.contains_key("unchanged"));

    let mut changed = input();
    changed.allow_loopback_http = true;
    let receipt = fixture
        .service
        .put_channel("changed-policy", "alpha", 1, changed.clone())
        .unwrap();
    assert_eq!(receipt.channel.version, 2);
    file = fixture.service.load_channels().unwrap();
    assert!(file.channels["alpha"].allow_loopback_http);
    file.channels.get_mut("alpha").unwrap().view.version = u64::MAX;
    fixture.service.save_channels(&file).unwrap();
    assert_eq!(
        fixture
            .service
            .put_channel("same-max-version", "alpha", u64::MAX, changed.clone())
            .unwrap()
            .channel
            .version,
        u64::MAX
    );
    changed.name = "changed".into();
    assert_eq!(
        fixture
            .service
            .put_channel("changed-overflow", "alpha", u64::MAX, changed)
            .unwrap_err(),
        AgentConfigError::StorageUnavailable
    );
    assert!(
        !fixture
            .service
            .load_channels()
            .unwrap()
            .commands
            .contains_key("changed-overflow")
    );
}

#[test]
fn legacy_applied_records_and_views_default_released_identity_to_none() {
    let fixture = Fixture::new();
    let mut record = AppliedRecord::empty(
        ConfigRuntime::Claude,
        fixture.service.paths.claude_settings.clone(),
    );
    record.version = 1;
    record.status = AppliedStatus::Released;
    let mut legacy = serde_json::to_value(&record).unwrap();
    legacy
        .as_object_mut()
        .unwrap()
        .remove("released_channel_id");
    let mut file = AppliedFile::default();
    file.records
        .insert("claude".into(), serde_json::from_value(legacy).unwrap());
    fixture.service.save_applied(&file).unwrap();
    let reopened =
        AgentConfigService::open_with_acl(fixture.service.paths.clone(), Arc::new(FakeAcl))
            .unwrap();
    let view = reopened.applied(NativeRuntime::Claude).unwrap();
    assert_eq!(view.status, AppliedStatus::Released);
    assert_eq!(view.released_channel_id, None);
    let mut legacy_view = serde_json::to_value(&view).unwrap();
    legacy_view
        .as_object_mut()
        .unwrap()
        .remove("released_channel_id");
    assert_eq!(
        serde_json::from_value::<AppliedConfigView>(legacy_view).unwrap(),
        view
    );
}

#[test]
fn pending_before_replace_is_not_replayed() {
    let fixture = Fixture::new();
    fixture.seed();
    let _prepared = fixture.stage(apply(), 0, "apply-before-crash");
    assert!(
        fixture
            .service
            .applied(NativeRuntime::Claude)
            .unwrap()
            .pending_write
    );
    assert!(!fixture.service.paths.claude_settings.exists());
    assert_eq!(fixture.service.recover_pending().unwrap(), None);
    let view = fixture.service.applied(NativeRuntime::Claude).unwrap();
    assert_eq!(view.version, 0);
    assert!(!view.pending_write);
    assert!(!fixture.service.paths.claude_settings.exists());
}

#[test]
fn startup_reconciles_unpublished_pending_without_writing_native_configuration() {
    let fixture = Fixture::new();
    fixture.seed();
    let prepared = fixture.stage(apply(), 0, "before-startup");
    let reopened =
        AgentConfigService::open_with_acl(fixture.service.paths.clone(), Arc::new(FakeAcl))
            .unwrap();
    assert_eq!(reopened.applied(NativeRuntime::Claude).unwrap().version, 0);
    assert!(
        !reopened
            .applied(NativeRuntime::Claude)
            .unwrap()
            .pending_write
    );
    assert!(reopened.pending_notifications().unwrap().is_empty());
    assert!(!fixture.service.paths.claude_settings.exists());
    assert_eq!(
        reopened.confirm("before-startup", &prepared.preview.preview_id, 0, true),
        Err(AgentConfigError::PreviewExpired)
    );
    reopened
        .preview(NativePreviewRequest {
            runtime: NativeRuntime::Claude,
            expected_version: 0,
            action: apply(),
        })
        .unwrap();
}

#[test]
fn failed_backup_never_publishes_native_configuration() {
    let fixture = Fixture::new();
    fixture.seed();
    let preview = fixture
        .service
        .preview(NativePreviewRequest {
            runtime: NativeRuntime::Claude,
            expected_version: 0,
            action: apply(),
        })
        .unwrap();
    let backups = fixture.service.paths.private_root.join("backups");
    fs::remove_dir(&backups).unwrap();
    fs::write(&backups, b"synthetic obstruction, not a directory").unwrap();
    assert!(
        fixture
            .service
            .confirm("backup-failed", &preview.preview_id, 0, true)
            .is_err()
    );
    assert!(!fixture.service.paths.claude_settings.exists());
    assert!(fixture.service.load_applied().unwrap().pending.is_none());
}

#[test]
fn pending_after_replace_completes_receipt_and_reopen_replays_only_receipt() {
    let fixture = Fixture::new();
    fixture.seed();
    let prepared = fixture.stage(apply(), 0, "apply-after-crash");
    let pending = fixture.service.load_applied().unwrap().pending.unwrap();
    let backup = pending.command.receipt.backup_id.as_ref().unwrap();
    assert!(
        fixture
            .service
            .paths
            .private_root
            .join("backups")
            .join(backup)
            .exists()
    );
    fixture.publish(&prepared);
    let reopened =
        AgentConfigService::open_with_acl(fixture.service.paths.clone(), Arc::new(FakeAcl))
            .unwrap();
    assert_eq!(reopened.recover_pending().unwrap(), None);
    let receipt = reopened.pending_notifications().unwrap().pop().unwrap();
    assert_eq!(receipt, pending.command.receipt);
    assert_eq!(receipt.applied_version, 1);
    assert_eq!(receipt.status, AppliedStatus::Managed);
    let before = fs::read(&fixture.service.paths.claude_settings).unwrap();
    assert_eq!(
        reopened
            .confirm(
                "apply-after-crash",
                &prepared.preview.preview_id,
                999,
                false
            )
            .unwrap(),
        receipt
    );
    assert_eq!(
        fs::read(&fixture.service.paths.claude_settings).unwrap(),
        before
    );
    assert_eq!(reopened.recover_pending().unwrap(), None);
}

#[test]
fn mixed_pending_or_invalid_target_is_preserved_and_blocked() {
    let fixture = Fixture::new();
    fixture.seed();
    let _prepared = fixture.stage(apply(), 0, "mixed");
    fs::create_dir_all(fixture.service.paths.claude_settings.parent().unwrap()).unwrap();
    let bytes =
        br#"{"model":"different","env":{"ANTHROPIC_API_KEY":"synthetic-secret-not-a-real-key"}}"#;
    fs::write(&fixture.service.paths.claude_settings, bytes).unwrap();
    assert!(matches!(
        fixture.service.recover_pending(),
        Err(AgentConfigError::ConfigDrift(_))
    ));
    assert_eq!(
        fs::read(&fixture.service.paths.claude_settings).unwrap(),
        bytes
    );
    assert!(
        fixture
            .service
            .applied(NativeRuntime::Claude)
            .unwrap()
            .pending_write
    );
    fs::write(
        &fixture.service.paths.claude_settings,
        b"invalid synthetic config",
    )
    .unwrap();
    assert!(matches!(
        fixture.service.recover_pending(),
        Err(AgentConfigError::ConfigDrift(_))
    ));
}

#[test]
fn pending_deletion_after_restore_is_reconciled_without_recreating_file() {
    let fixture = Fixture::new();
    fixture.seed();
    let preview = fixture
        .service
        .preview(NativePreviewRequest {
            runtime: NativeRuntime::Claude,
            expected_version: 0,
            action: apply(),
        })
        .unwrap();
    fixture
        .service
        .confirm("first-apply", &preview.preview_id, 0, true)
        .unwrap();
    let prepared = fixture.stage(NativeConfigAction::Restore, 1, "restore-crash");
    assert!(prepared.after.is_none());
    fixture.publish(&prepared);
    let receipt = fixture.service.recover_pending().unwrap().unwrap();
    assert_eq!(receipt.status, AppliedStatus::Restored);
    assert!(!fixture.service.paths.claude_settings.exists());
}

#[test]
fn pending_rejects_untrusted_recovery_path_and_other_mutations() {
    let fixture = Fixture::new();
    fixture.seed();
    let _prepared = fixture.stage(apply(), 0, "pending");
    let mut file = fixture.service.load_applied().unwrap();
    file.pending.as_mut().unwrap().next_record.target_path =
        fixture.root.join("project/never-write.json");
    fixture.service.save_applied(&file).unwrap();
    assert!(matches!(
        fixture.service.preview(NativePreviewRequest {
            runtime: NativeRuntime::Claude,
            expected_version: 0,
            action: apply()
        }),
        Err(AgentConfigError::ConfigDrift(paths)) if paths == vec!["$targets".to_owned()]
    ));
    assert!(matches!(
        fixture.service.put_channel("second", "other", 0, input()),
        Err(AgentConfigError::ConfigDrift(paths)) if paths == vec!["$targets".to_owned()]
    ));
    assert_eq!(
        fixture.service.recover_pending(),
        Err(AgentConfigError::ConfigDrift(vec!["$targets".into()]))
    );
    assert!(!fixture.root.join("project/never-write.json").exists());
}

#[test]
fn expired_preview_and_wrong_cas_never_publish() {
    let mut fixture = Fixture::new();
    fixture.seed();
    fixture.service.preview_lifetime = Duration::ZERO;
    let preview = fixture
        .service
        .preview(NativePreviewRequest {
            runtime: NativeRuntime::Claude,
            expected_version: 0,
            action: apply(),
        })
        .unwrap();
    assert_eq!(
        fixture
            .service
            .confirm("expired", &preview.preview_id, 0, true),
        Err(AgentConfigError::PreviewExpired)
    );
    fixture.service.preview_lifetime = Duration::from_secs(120);
    let preview = fixture
        .service
        .preview(NativePreviewRequest {
            runtime: NativeRuntime::Claude,
            expected_version: 0,
            action: apply(),
        })
        .unwrap();
    assert_eq!(
        fixture
            .service
            .confirm("wrong-version", &preview.preview_id, 1, true),
        Err(AgentConfigError::VersionConflict)
    );
    assert!(!fixture.service.paths.claude_settings.exists());
}

#[test]
fn previews_are_bounded_and_debug_is_redacted() {
    let fixture = Fixture::new();
    fixture.seed();
    for _ in 0..MAX_PREVIEWS {
        fixture
            .service
            .preview(NativePreviewRequest {
                runtime: NativeRuntime::Claude,
                expected_version: 0,
                action: apply(),
            })
            .unwrap();
    }
    assert!(matches!(
        fixture.service.preview(NativePreviewRequest {
            runtime: NativeRuntime::Claude,
            expected_version: 0,
            action: apply()
        }),
        Err(AgentConfigError::Busy)
    ));
    let stored = fixture.service.load_channels().unwrap();
    assert!(!format!("{:?}", stored.channels["alpha"]).contains("synthetic-secret"));
    assert!(!format!("{:?}", fixture.service).contains("synthetic-secret"));
}

#[test]
fn version_overflow_and_field_masks_do_not_reveal_values() {
    assert_eq!(
        increment(u64::MAX),
        Err(AgentConfigError::StorageUnavailable)
    );
    let value = FieldValue::plain(json!(
        "https://synthetic-user:synthetic-password@example.invalid/?key=synthetic-key"
    ));
    let diff = field_diff(&removal(&["env", "ANTHROPIC_BASE_URL"]), Some(&value));
    assert_eq!(diff.before, FieldDisplay::Masked);
    assert!(!format!("{diff:?}").contains("synthetic-key"));
    for field in [
        path(&["env", "ANTHROPIC_BASE_URL"]),
        path(&["model_providers", "prismlab", "base_url"]),
    ] {
        let value = FieldValue::plain(json!(
            "https://example.invalid/v1?credential=synthetic-url-credential"
        ));
        let diff = field_diff(
            &FieldEdit {
                path: field,
                value: None,
                sensitive: false,
            },
            Some(&value),
        );
        assert_eq!(diff.before, FieldDisplay::Masked);
        assert!(
            !serde_json::to_string(&diff)
                .unwrap()
                .contains("synthetic-url-credential")
        );
    }
}

#[test]
fn preview_masks_declared_secrets_and_case_insensitive_sensitive_field_names() {
    let before = FieldValue::plain(json!("synthetic-old-private-value"));
    for name in [
        "apiKey",
        "APIKEY",
        "Secret",
        "password",
        "PaSsWoRd",
        "Token",
        "AUTH",
        "Credential",
    ] {
        let edit = setting(&["env", name], json!("synthetic-new-private-value"));
        assert!(!edit.sensitive);
        let diff = field_diff(&edit, Some(&before));
        assert_eq!(diff.before, FieldDisplay::Masked, "{name}");
        assert_eq!(diff.after, FieldDisplay::Masked, "{name}");
        let public = serde_json::to_string(&diff).unwrap();
        assert!(!public.contains("synthetic-old-private-value"));
        assert!(!public.contains("synthetic-new-private-value"));
    }
    let edit = secret_setting(&["env", "opaque"], json!("synthetic-new-private-value"));
    let diff = field_diff(&edit, Some(&before));
    assert_eq!(diff.before, FieldDisplay::Masked);
    assert_eq!(diff.after, FieldDisplay::Masked);
    let removal = secret_removal(&["env", "opaque"]);
    let diff = field_diff(&removal, Some(&before));
    assert_eq!(diff.before, FieldDisplay::Masked);
    assert_eq!(diff.after, FieldDisplay::Absent);
    let public = field_diff(&setting(&["model"], json!("visible-model")), None);
    assert_eq!(public.after, FieldDisplay::Value(json!("visible-model")));
    let before_flag = FieldValue::plain(json!(true));
    for edit in [
        setting(
            &["model_providers", "prismlab", "requires_openai_auth"],
            json!(false),
        ),
        secret_setting(&["env", "AUTH_ENABLED"], json!(false)),
    ] {
        let diff = field_diff(&edit, Some(&before_flag));
        assert_eq!(diff.before, FieldDisplay::Value(json!(true)));
        assert_eq!(diff.after, FieldDisplay::Value(json!(false)));
    }
    let composite = setting(&["env", "AUTH"], json!({"token":"synthetic-nested-secret"}));
    assert_eq!(field_diff(&composite, None).after, FieldDisplay::Masked);
}

#[test]
fn native_channel_writers_explicitly_mark_set_and_removed_credentials() {
    let fixture = Fixture::new();
    fixture.seed();
    let mut channel = fixture
        .service
        .load_channels()
        .unwrap()
        .channels
        .remove("alpha")
        .unwrap();
    for (runtime, protocol, auth, credential_names) in [
        (
            NativeRuntime::Claude,
            ApiProtocol::AnthropicMessages,
            ApiAuthentication::XApiKey,
            vec!["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"],
        ),
        (
            NativeRuntime::Claude,
            ApiProtocol::AnthropicMessages,
            ApiAuthentication::Bearer,
            vec!["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"],
        ),
        (
            NativeRuntime::Codex,
            ApiProtocol::OpenaiResponses,
            ApiAuthentication::Bearer,
            vec!["experimental_bearer_token"],
        ),
        (
            NativeRuntime::Codex,
            ApiProtocol::OpenaiResponses,
            ApiAuthentication::None,
            vec!["experimental_bearer_token"],
        ),
    ] {
        channel.view.protocol = protocol;
        channel.view.auth = auth;
        let record = AppliedRecord::empty(
            runtime.into(),
            fixture.service.target(runtime.into()).unwrap().into(),
        );
        let doc = NativeDocument::parse(runtime, None).unwrap();
        let edits = channel_edits(runtime.into(), &channel, &doc, &record).unwrap();
        for name in credential_names {
            let edit = edits
                .iter()
                .find(|edit| edit.path.last().unwrap() == name)
                .unwrap();
            assert!(edit.sensitive, "{name}");
        }
        assert!(
            !edits
                .iter()
                .find(|edit| edit.path == path(&["model"]))
                .unwrap()
                .sensitive
        );
    }
}

#[test]
fn restore_previews_keep_persisted_sensitivity_and_support_legacy_records() {
    for (name, sensitive) in [
        ("opaque", true),
        ("apiKey", false),
        ("Secret", false),
        ("password", false),
    ] {
        let fixture = Fixture::new();
        let target = &fixture.service.paths.claude_settings;
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(
            target,
            serde_json::to_vec(&json!({"env":{(name):"synthetic-last-private-value"}})).unwrap(),
        )
        .unwrap();
        let mut record = AppliedRecord::empty(ConfigRuntime::Claude, target.clone());
        record.version = 1;
        record.status = AppliedStatus::Managed;
        record.fields.push(OwnedField {
            path: path(&["env", name]),
            original: Some(FieldValue::plain(json!("synthetic-first-private-value"))),
            last: Some(FieldValue::plain(json!("synthetic-last-private-value"))),
            sensitive,
        });
        let mut file = AppliedFile::default();
        file.records.insert("claude".into(), record);
        let mut saved = serde_json::to_value(&file).unwrap();
        if !sensitive {
            saved["records"]["claude"]["fields"][0]
                .as_object_mut()
                .unwrap()
                .remove("sensitive");
        }
        io::write_private(
            &fixture.service.paths.private_root.join("applied.json"),
            &serde_json::to_vec(&saved).unwrap(),
        )
        .unwrap();
        let reopened =
            AgentConfigService::open_with_acl(fixture.service.paths.clone(), Arc::new(FakeAcl))
                .unwrap();
        let preview = reopened
            .preview(NativePreviewRequest {
                runtime: NativeRuntime::Claude,
                expected_version: 1,
                action: NativeConfigAction::Restore,
            })
            .unwrap();
        assert_eq!(preview.changes.len(), 1);
        assert_eq!(preview.changes[0].before, FieldDisplay::Masked);
        assert_eq!(preview.changes[0].after, FieldDisplay::Masked);
        let public = serde_json::to_string(&preview).unwrap();
        assert!(!public.contains("synthetic-first-private-value"));
        assert!(!public.contains("synthetic-last-private-value"));
    }
    let legacy: FieldEdit = serde_json::from_value(json!({
        "path":["env","apiKey"],
        "value":{"value":"synthetic-private-value","raw_toml":null}
    }))
    .unwrap();
    assert!(!legacy.sensitive);
    assert_eq!(field_diff(&legacy, None).after, FieldDisplay::Masked);
}

#[test]
fn default_constructor_keeps_path_validation_before_any_acl_work() {
    let fixture = Fixture::new();
    let mut paths = fixture.service.paths.clone();
    paths.private_root = PathBuf::from("untrusted-relative-path");
    assert!(matches!(
        AgentConfigService::open(paths),
        Err(AgentConfigError::UnsafePath)
    ));
}

#[test]
fn restricted_endpoints_preserve_paths_and_accept_explicit_loopback_only() {
    for (value, host) in [
        ("https://provider.example/v1/custom", "provider.example"),
        ("https://EXAMPLE.test:8443/a%20b", "example.test"),
        ("https://[::1]:443/v1", "::1"),
        ("http://127.0.0.1:43123/v1", "127.0.0.1"),
        ("http://localhost/v1", "localhost"),
        ("http://[::1]/v1", "::1"),
    ] {
        assert_eq!(validation::endpoint_host(value, true).unwrap(), host);
    }
    for value in [
        "",
        "https://",
        "file:///tmp/config",
        "http://provider.example",
        "https://u:p@provider.example",
        "https://provider.example/?token=x",
        "https://provider.example/#x",
        "https://provider.example/\\bad",
        "https://provider.example/\n",
        "https://provider.example/a b",
        "https://éxample.test",
        "https://-a.test",
        "https://a..test",
        "https://a-.test",
        "https://example.test:",
        "https://example.test:0",
        "https://example.test:65536",
        "https://example.test:bad",
        "https://[not-ip]/v1",
        "https://[::1]bad/v1",
        "https://example.test/%",
        "https://example.test/%GG",
        "https://example.test/%0a",
        "https://example.test/%40",
    ] {
        assert!(validation::endpoint_host(value, true).is_err(), "{value}");
    }
    assert!(validation::endpoint_host("http://127.0.0.1/v1", false).is_err());
}

#[test]
fn invalid_channel_fields_and_secrets_are_rejected() {
    for invalid in ["", "bad.id", "bad/id", "with space", "\n"] {
        assert!(validation::identifier(invalid).is_err());
    }
    assert!(validation::identifier(&"x".repeat(97)).is_err());
    let secret = Some("synthetic-key");
    let mut channel = input();
    assert!(validation::channel(&channel, secret).is_ok());
    channel.name = " ".into();
    assert!(validation::channel(&channel, secret).is_err());
    channel = input();
    channel.preset_id = Some("bad/id".into());
    assert!(validation::channel(&channel, secret).is_err());
    channel = input();
    channel.default_model = Some("bad\nmodel".into());
    assert!(validation::channel(&channel, secret).is_err());
    channel = input();
    channel.auth = ApiAuthentication::None;
    assert!(validation::channel(&channel, secret).is_err());
    assert!(validation::channel(&channel, None).is_ok());
    channel = input();
    for secret in [None, Some(""), Some(" key "), Some("bad\nkey")] {
        assert!(validation::channel(&channel, secret).is_err());
    }
    let model = super::super::ChannelModel {
        id: "m".into(),
        label: None,
        origin: super::super::ModelOrigin::Manual,
        observed_at: None,
        ..Default::default()
    };
    channel.models = vec![model.clone(), model.clone()];
    assert!(validation::channel(&channel, secret).is_err());
    channel.models = vec![model.clone(); 5001];
    assert!(validation::channel(&channel, secret).is_err());
    channel.models = vec![model];
    channel.models[0].label = Some("\n".into());
    assert!(validation::channel(&channel, secret).is_err());
    channel.models[0].label = None;
    channel.models[0].observed_at = Some("\n".into());
    assert!(validation::channel(&channel, secret).is_err());
}

#[test]
fn every_error_has_a_stable_nonempty_description() {
    for error in [
        AgentConfigError::InvalidInput("invalid synthetic input"),
        AgentConfigError::InvalidNativeConfiguration,
        AgentConfigError::UnsupportedProtocol,
        AgentConfigError::ProviderIdConflict,
        AgentConfigError::ConfigDrift(vec!["env.ANTHROPIC_API_KEY".into()]),
        AgentConfigError::StorageUnavailable,
        AgentConfigError::UnsafePath,
        AgentConfigError::PathOverlap,
        AgentConfigError::VersionConflict,
        AgentConfigError::PreviewExpired,
        AgentConfigError::PreviewStale,
        AgentConfigError::ConfirmationRequired,
        AgentConfigError::CommandConflict,
        AgentConfigError::ActiveChannel,
        AgentConfigError::NotFound,
        AgentConfigError::Busy,
        AgentConfigError::UnsupportedSchema,
    ] {
        assert!(!error.to_string().is_empty());
        assert!(!error.to_string().contains("ANTHROPIC_API_KEY"));
    }
    let raw = std::io::Error::other("synthetic-secret-in-original-os-error");
    assert!(
        !AgentConfigError::from(raw)
            .to_string()
            .contains("synthetic-secret")
    );
}

#[test]
fn grok_build_applies_masks_imports_and_restores_toml_losslessly() {
    let fixture = Fixture::new();
    let paths = fixture.service.paths.clone();
    let grok_config = fixture.root.join("grok/config.toml");
    fs::create_dir_all(grok_config.parent().unwrap()).unwrap();
    let original = concat!(
        "# user note\n",
        "[models]\n",
        "default = \"grok-4\"\n",
        "\n",
        "[model.\"custom/mine\"]\n",
        "model = \"mine-v1\"\n",
        "base_url = \"https://mine.example/v1\"\n",
        "api_backend = \"chat_completions\"\n",
    );
    fs::write(&grok_config, original).unwrap();
    let service = AgentConfigService::open_with_targets(
        paths,
        BTreeMap::from([(ConfigRuntime::GrokBuild, grok_config.clone())]),
        fixture.service.acl.clone(),
    )
    .unwrap();
    let mut channel = input();
    channel.protocol = ApiProtocol::OpenaiChat;
    channel.auth = ApiAuthentication::Bearer;
    channel.base_url = "https://relay.example/v1".into();
    channel.default_model = Some("deepseek/v4".into());
    channel.models = vec![super::super::ChannelModel {
        id: "deepseek/v4".into(),
        label: Some("DeepSeek V4".into()),
        origin: super::super::ModelOrigin::Manual,
        observed_at: None,
        ..Default::default()
    }];
    service
        .put_channel("save-grok", "grok-ch", 0, channel)
        .unwrap();

    let preview = service
        .preview(NativePreviewRequest {
            runtime: ConfigRuntime::GrokBuild,
            expected_version: 0,
            action: NativeConfigAction::Apply {
                channel_id: "grok-ch".into(),
                channel_version: 1,
            },
        })
        .unwrap();
    let grok_diff = preview
        .changes
        .iter()
        .find(|diff| diff.path == "model.prismlab/deepseek/v4")
        .expect("grok model diff");
    match &grok_diff.after {
        FieldDisplay::Value(value) => {
            assert_eq!(value["model"], "deepseek/v4");
            assert_eq!(value["base_url"], "https://relay.example/v1");
            assert_eq!(value["api_backend"], "chat_completions");
            assert_eq!(value["api_key"], "[REDACTED]");
            assert!(!value.to_string().contains("sk-test-channel-key-1234"));
        }
        other => panic!("expected redacted preview object, got {other:?}"),
    }
    service
        .confirm("apply-grok", &preview.preview_id, 0, true)
        .unwrap();

    let after = fs::read_to_string(&grok_config).unwrap();
    assert!(after.contains("# user note"));
    assert!(after.contains("[model.\"custom/mine\"]"));
    assert!(after.contains("[model.\"prismlab/deepseek/v4\"]"));
    assert!(after.contains("default = \"prismlab/deepseek/v4\""));
    assert!(after.contains("campaigns = false"));

    service
        .check_native_configuration(ConfigRuntime::GrokBuild, "grok-ch", 1)
        .unwrap();
    let drafts = service
        .native_channel_drafts(ConfigRuntime::GrokBuild)
        .unwrap();
    assert!(drafts.drafts.iter().any(|draft| {
        draft.base_url == "https://relay.example/v1"
            && draft.default_model.as_deref() == Some("deepseek/v4")
    }));

    let restore = service
        .preview(NativePreviewRequest {
            runtime: ConfigRuntime::GrokBuild,
            expected_version: 1,
            action: NativeConfigAction::Restore,
        })
        .unwrap();
    service
        .confirm("restore-grok", &restore.preview_id, 1, true)
        .unwrap();
    let restored = fs::read_to_string(&grok_config).unwrap();
    assert!(restored.contains("# user note"));
    assert!(restored.contains("[model.\"custom/mine\"]"));
    assert!(restored.contains("default = \"grok-4\""));
    assert!(!restored.contains("prismlab/deepseek/v4"));
}

#[test]
fn dsh_applies_paired_yaml_preserves_magpie_and_records_and_restores_losslessly() {
    let fixture = Fixture::new();
    let paths = fixture.service.paths.clone();
    let dsh_home = fixture.root.join("dsh");
    let patch_path = dsh_home.join("profiles/acp/cordis.patch.yml");
    let creds_path = dsh_home.join(".credentials.yaml");
    fs::create_dir_all(patch_path.parent().unwrap()).unwrap();
    let original_patch = concat!(
        "# user patch\n",
        "- id: llm-pi-ai # magpie\n",
        "  name: \"@deepseek-ai/dsh-llm-pi-ai\"\n",
        "  config:\n",
        "    providers:\n",
        "      magpie:\n",
        "        displayName: Magpie\n",
        "        apiKeyEnv: MAGPIE_GATEWAY_KEY\n",
        "        api: openai-completions\n",
        "        baseURL: http://127.0.0.1:3435/v1\n",
        "        models:\n",
        "          - id: auto/deepseek-v4.1-flash\n",
        "            name: DeepSeek V4.1 Flash\n",
        "- id: agent-default-model # magpie\n",
        "  config:\n",
        "    provider: magpie\n",
        "    model: \"auto/deepseek-v4.1-flash\"\n",
    );
    let original_creds = concat!(
        "version: 1\n",
        "refs:\n",
        "  MAGPIE_GATEWAY_KEY: sk-magpie-keep\n",
        "records:\n",
        "  deepseek-account-platform/default:\n",
        "    kind: token\n",
        "    payload:\n",
        "      version: 1\n",
        "      token: oauth-keep\n",
    );
    fs::write(&patch_path, original_patch).unwrap();
    fs::write(&creds_path, original_creds).unwrap();
    let service = AgentConfigService::open_with_target_files(
        paths,
        BTreeMap::from([(ConfigRuntime::Dsh, patch_path.clone())]),
        BTreeMap::from([(ConfigRuntime::Dsh, creds_path.clone())]),
        fixture.service.acl.clone(),
    )
    .unwrap();

    let mut channel = input();
    channel.protocol = ApiProtocol::OpenaiChat;
    channel.auth = ApiAuthentication::Bearer;
    channel.base_url = "https://relay.example/v1".into();
    channel.default_model = Some("deepseek-chat".into());
    channel.models = vec![super::super::ChannelModel {
        id: "deepseek-chat".into(),
        label: Some("DeepSeek Chat".into()),
        origin: super::super::ModelOrigin::Manual,
        observed_at: None,
        ..Default::default()
    }];
    service
        .put_channel("save-dsh", "dsh-ch", 0, channel)
        .unwrap();

    let preview = service
        .preview(NativePreviewRequest {
            runtime: ConfigRuntime::Dsh,
            expected_version: 0,
            action: NativeConfigAction::Apply {
                channel_id: "dsh-ch".into(),
                channel_version: 1,
            },
        })
        .unwrap();
    assert!(preview.changes.iter().any(|diff| {
        diff.path == "models.refs.PRISMLAB_API_KEY" && matches!(diff.after, FieldDisplay::Masked)
    }));
    let dsh_provider_diff = preview
        .changes
        .iter()
        .find(|diff| diff.path == "settings.providers.prismlab")
        .expect("dsh provider diff");
    match &dsh_provider_diff.after {
        FieldDisplay::Value(value) => {
            assert_eq!(value["displayName"], "PrismLab");
            assert_eq!(value["baseURL"], "https://relay.example/v1");
            assert_eq!(value["models"][0]["id"], "deepseek-chat");
        }
        other => panic!("expected safe DSH provider preview, got {other:?}"),
    }
    service
        .confirm("apply-dsh", &preview.preview_id, 0, true)
        .unwrap();

    let after_patch = fs::read_to_string(&patch_path).unwrap();
    let after_creds = fs::read_to_string(&creds_path).unwrap();
    assert!(after_patch.contains("# user patch"));
    assert!(after_patch.contains("displayName: Magpie"));
    assert!(after_patch.contains("displayName: PrismLab"));
    assert!(after_patch.contains("- id: acp"));
    assert!(after_patch.contains("provider: prismlab"));
    assert!(after_patch.contains("model: deepseek-chat"));
    assert!(after_creds.contains("MAGPIE_GATEWAY_KEY: sk-magpie-keep"));
    assert!(after_creds.contains("PRISMLAB_API_KEY:"));
    assert!(after_creds.contains("token: oauth-keep"));

    service
        .check_native_configuration(ConfigRuntime::Dsh, "dsh-ch", 1)
        .unwrap();
    let drafts = service.native_channel_drafts(ConfigRuntime::Dsh).unwrap();
    assert!(drafts.drafts.iter().any(|draft| {
        draft.base_url == "https://relay.example/v1"
            && draft.default_model.as_deref() == Some("deepseek-chat")
            && draft.auth_observed == super::super::AuthObserved::Present
    }));

    let restore = service
        .preview(NativePreviewRequest {
            runtime: ConfigRuntime::Dsh,
            expected_version: 1,
            action: NativeConfigAction::Restore,
        })
        .unwrap();
    service
        .confirm("restore-dsh", &restore.preview_id, 1, true)
        .unwrap();

    let restored_patch = fs::read_to_string(&patch_path).unwrap();
    let restored_creds = fs::read_to_string(&creds_path).unwrap();
    assert!(restored_patch.contains("displayName: Magpie"));
    assert!(!restored_patch.contains("displayName: PrismLab"));
    assert!(!restored_patch.contains("- id: acp"));
    assert!(restored_patch.contains("provider: magpie"));
    assert_eq!(restored_creds, original_creds);
}

#[test]
fn channel_model_effort_and_fast_metadata_propagates_to_native_writers() {
    let fixture = Fixture::new();
    let paths = fixture.service.paths.clone();
    let claude_path = paths.claude_settings.clone();
    let pi_settings = fixture.root.join("pi/settings.json");
    let pi_models = fixture.root.join("pi/models.json");
    let opencode_path = fixture.root.join("opencode/opencode.json");
    let kimi_path = fixture.root.join("kimi/config.toml");
    let copilot_settings = fixture.root.join("copilot/settings.json");
    let copilot_models = fixture.root.join("copilot/providers.json");
    let droid_path = fixture.root.join("droid/settings.json");
    let grok_path = fixture.root.join("grok/config.toml");
    let dsh_patch = fixture.root.join("dsh/cordis.patch.yml");
    let dsh_creds = fixture.root.join("dsh/.credentials.yaml");

    let service = AgentConfigService::open_with_target_files(
        paths,
        BTreeMap::from([
            (ConfigRuntime::Pi, pi_settings.clone()),
            (ConfigRuntime::OpenCode, opencode_path.clone()),
            (ConfigRuntime::Kimi, kimi_path.clone()),
            (ConfigRuntime::Copilot, copilot_settings.clone()),
            (ConfigRuntime::Droid, droid_path.clone()),
            (ConfigRuntime::GrokBuild, grok_path.clone()),
            (ConfigRuntime::Dsh, dsh_patch.clone()),
        ]),
        BTreeMap::from([
            (ConfigRuntime::Pi, pi_models.clone()),
            (ConfigRuntime::Copilot, copilot_models.clone()),
            (ConfigRuntime::Dsh, dsh_creds.clone()),
        ]),
        fixture.service.acl.clone(),
    )
    .unwrap();

    // Anthropic channel with dotted non-Claude model + max effort + fast_offered
    let mut anthropic_channel = input();
    anthropic_channel.protocol = ApiProtocol::AnthropicMessages;
    anthropic_channel.auth = ApiAuthentication::XApiKey;
    anthropic_channel.default_model = Some("auto/deepseek-v4.1-flash[1m]".into());
    anthropic_channel.models = vec![super::super::ChannelModel {
        id: "auto/deepseek-v4.1-flash[1m]".into(),
        label: Some("DeepSeek V4.1".into()),
        origin: super::super::ModelOrigin::Remote,
        reasoning: Some(true),
        reasoning_efforts: Some(vec!["low".into(), "high".into(), "max".into()]),
        default_effort: Some("high".into()),
        fast_offered: Some(true),
        context_window: Some(256_000),
        max_output_tokens: Some(32_768),
        ..Default::default()
    }];
    service
        .put_channel("save-ant", "ant-meta", 0, anthropic_channel)
        .unwrap();
    let claude_preview = service
        .preview(NativePreviewRequest {
            runtime: ConfigRuntime::Claude,
            expected_version: 0,
            action: NativeConfigAction::Apply {
                channel_id: "ant-meta".into(),
                channel_version: 1,
            },
        })
        .unwrap();
    service
        .confirm("apply-claude", &claude_preview.preview_id, 0, true)
        .unwrap();
    let claude_doc: Value =
        serde_json::from_str(&fs::read_to_string(&claude_path).unwrap()).unwrap();
    assert_eq!(
        claude_doc["env"]["CLAUDE_CODE_MODEL_CAPABILITIES"],
        "auto/deepseek-v4.1-flash=effort,xhigh_effort,max_effort,fast_mode"
    );

    // OpenAI Chat channel with custom_efforts override to exercise Pi/OpenCode/Kimi/Copilot/Droid/Grok/DSH
    let mut chat_channel = input();
    chat_channel.protocol = ApiProtocol::OpenaiChat;
    chat_channel.auth = ApiAuthentication::Bearer;
    chat_channel.base_url = "https://relay.example/v1".into();
    chat_channel.default_model = Some("reason-v2".into());
    chat_channel.models = vec![super::super::ChannelModel {
        id: "reason-v2".into(),
        label: Some("Reason V2".into()),
        origin: super::super::ModelOrigin::Remote,
        reasoning: Some(true),
        reasoning_efforts: Some(vec!["low".into(), "high".into()]),
        custom_efforts: Some(vec!["low".into(), "high".into(), "max".into()]),
        default_effort: Some("high".into()),
        context_window: Some(200_000),
        max_output_tokens: Some(16_384),
        ..Default::default()
    }];
    service
        .put_channel("save-chat", "chat-meta", 0, chat_channel)
        .unwrap();

    for (index, runtime) in [
        ConfigRuntime::Pi,
        ConfigRuntime::OpenCode,
        ConfigRuntime::Kimi,
        ConfigRuntime::Copilot,
        ConfigRuntime::Droid,
        ConfigRuntime::GrokBuild,
        ConfigRuntime::Dsh,
    ]
    .into_iter()
    .enumerate()
    {
        let preview = service
            .preview(NativePreviewRequest {
                runtime,
                expected_version: 0,
                action: NativeConfigAction::Apply {
                    channel_id: "chat-meta".into(),
                    channel_version: 1,
                },
            })
            .unwrap();
        service
            .confirm(&format!("apply-{index}"), &preview.preview_id, 0, true)
            .unwrap();
    }

    let pi_doc: Value = serde_json::from_str(&fs::read_to_string(&pi_models).unwrap()).unwrap();
    let pi_model = &pi_doc["providers"]["prismlab"]["models"][0];
    assert_eq!(pi_model["reasoning"], true);
    assert_eq!(pi_model["thinkingLevelMap"]["low"], "low");
    assert_eq!(pi_model["thinkingLevelMap"]["high"], "high");
    assert_eq!(pi_model["thinkingLevelMap"]["max"], "max");
    assert!(pi_model["thinkingLevelMap"]["medium"].is_null());
    assert!(pi_model["thinkingLevelMap"]["off"].is_null());
    assert_eq!(pi_model["contextWindow"], 200_000);
    assert_eq!(pi_model["maxTokens"], 16_384);

    let oc_doc: Value = serde_json::from_str(&fs::read_to_string(&opencode_path).unwrap()).unwrap();
    let oc_model = &oc_doc["provider"]["prismlab"]["models"]["reason-v2"];
    assert_eq!(oc_model["reasoning"], true);
    assert_eq!(oc_model["variants"]["max"]["reasoningEffort"], "max");

    let kimi_text = fs::read_to_string(&kimi_path).unwrap();
    assert!(kimi_text.contains("\"thinking\""));
    assert!(kimi_text.contains("support_efforts = [\"low\", \"high\", \"max\"]"));
    assert!(kimi_text.contains("default_effort = \"high\""));

    let copilot_doc: Value =
        serde_json::from_str(&fs::read_to_string(&copilot_models).unwrap()).unwrap();
    assert_eq!(
        copilot_doc["models"][0]["capabilities"]["supports"]["reasoning_effort"],
        json!(["low", "high", "max"])
    );

    let droid_doc: Value = serde_json::from_str(&fs::read_to_string(&droid_path).unwrap()).unwrap();
    assert_eq!(droid_doc["customModels"][0]["reasoningEffort"], "high");

    let grok_text = fs::read_to_string(&grok_path).unwrap();
    assert!(grok_text.contains("reasoning_efforts = [\"low\", \"high\", \"max\"]"));
    assert!(grok_text.contains("default_reasoning_effort = \"high\""));

    let dsh_text = fs::read_to_string(&dsh_patch).unwrap();
    assert!(dsh_text.contains("reasoningEfforts:"));
    assert!(dsh_text.contains("max: max"));
}
