use prismlab_host::agent_config::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
const KEY: &str = "synthetic-channel-secret";
struct TestAcl;
impl AclBackend for TestAcl {
    fn secure_private_directory(&self, _: &Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
    fn copy_acl(&self, _: &Path, _: &Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
}
struct Fixture {
    root: PathBuf,
    service: AgentConfigService,
    targets: AdditionalConfigTargets,
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-writers-{}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let targets = BTreeMap::from([
            (
                ConfigRuntime::OpenCode,
                root.join("opencode/opencode.jsonc"),
            ),
            (ConfigRuntime::Pi, root.join("pi/settings.json")),
            (ConfigRuntime::Kimi, root.join("kimi/config.toml")),
            (ConfigRuntime::Qwen, root.join("qwen/settings.json")),
        ]);
        let service = AgentConfigService::open_with_targets(
            AgentConfigPaths {
                private_root: root.join("private"),
                claude_settings: root.join("claude/settings.json"),
                codex_config: root.join("codex/config.toml"),
                forbidden_roots: vec![root.join("project")],
            },
            targets.clone(),
            Arc::new(TestAcl),
        )
        .unwrap();
        Self {
            root,
            service,
            targets,
        }
    }
    fn path(&self, runtime: ConfigRuntime) -> &Path {
        &self.targets[&runtime]
    }
    fn write(&self, runtime: ConfigRuntime, text: &str) {
        let p = self.path(runtime);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }
    fn save(&self, id: &str, protocol: ApiProtocol, auth: ApiAuthentication) -> ChannelView {
        self.service
            .put_channel(
                &format!("save-{id}"),
                id,
                0,
                ChannelInput {
                    name: id.into(),
                    preset_id: None,
                    provider_label: "Test".into(),
                    protocol,
                    base_url: "https://example.test/v1".into(),
                    auth,
                    key: if auth == ApiAuthentication::None {
                        SecretUpdate::Clear
                    } else {
                        SecretUpdate::Set { value: KEY.into() }
                    },
                    models: vec![ChannelModel {
                        id: "model-a".into(),
                        label: Some("Model A".into()),
                        origin: ModelOrigin::Manual,
                        observed_at: None,
                        ..Default::default()
                    }],
                    default_model: Some("model-a".into()),
                    headers: Default::default(),
                    http_proxy: None,
                    allow_loopback_http: false,
                },
            )
            .unwrap()
            .channel
    }
    fn preview(
        &self,
        runtime: ConfigRuntime,
        channel: &ChannelView,
        version: u64,
    ) -> Result<NativeConfigPreview, AgentConfigError> {
        self.service.preview(NativePreviewRequest {
            runtime,
            expected_version: version,
            action: NativeConfigAction::Apply {
                channel_id: channel.id.clone(),
                channel_version: channel.version,
            },
        })
    }
    fn confirm(&self, preview: &NativeConfigPreview, id: &str) -> NativeWriteReceipt {
        self.service
            .confirm_for(
                id,
                &preview.preview_id,
                preview.expected_version,
                true,
                preview.runtime,
                match preview.action {
                    NativeConfigAction::Apply { .. } => NativeActionKind::Apply,
                    _ => NativeActionKind::Restore,
                },
            )
            .unwrap()
    }
    fn restore(&self, runtime: ConfigRuntime, version: u64) {
        let preview = self
            .service
            .preview(NativePreviewRequest {
                runtime,
                expected_version: version,
                action: NativeConfigAction::Restore,
            })
            .unwrap();
        self.confirm(&preview, &format!("restore-{}", runtime.id()));
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn four_more_writers_preview_apply_attribute_and_restore_existing_configuration() {
    for runtime in [
        ConfigRuntime::OpenCode,
        ConfigRuntime::Pi,
        ConfigRuntime::Kimi,
        ConfigRuntime::Qwen,
    ] {
        let f = Fixture::new();
        let before = if runtime == ConfigRuntime::Kimi {
            "# keep\ntheme = 'dark'\n"
        } else {
            "{\n // keep\n \"theme\": \"dark\"\n}\n"
        };
        f.write(runtime, before);
        let channel = f.save("chat", ApiProtocol::OpenaiChat, ApiAuthentication::Bearer);
        let preview = f.preview(runtime, &channel, 0).unwrap();
        assert_eq!(fs::read_to_string(f.path(runtime)).unwrap(), before);
        assert!(!serde_json::to_string(&preview).unwrap().contains(KEY));
        assert_eq!(
            preview.additional_paths.len(),
            usize::from(runtime == ConfigRuntime::Pi)
        );
        assert_eq!(
            f.service
                .confirm("unconfirmed", &preview.preview_id, 0, false),
            Err(AgentConfigError::ConfirmationRequired)
        );
        let receipt = f.confirm(&preview, "apply");
        assert!(receipt.backup_id.is_some());
        assert_eq!(f.confirm(&preview, "apply"), receipt);
        let AppliedChannelState::Active(facts) = f.service.applied_channel(runtime).unwrap() else {
            panic!("missing attribution")
        };
        assert_eq!(facts.channel_id, "chat");
        assert_eq!(facts.base_host.as_deref(), Some("example.test"));
        assert!(facts.model.as_ref().unwrap().ends_with("model-a"));
        let summary = f.service.applied(runtime).unwrap();
        assert_eq!(summary.current.unwrap().state, "read");
        assert!(
            fs::read_to_string(f.path(runtime))
                .unwrap()
                .contains("keep")
        );
        f.restore(runtime, 1);
        let restored = fs::read_to_string(f.path(runtime)).unwrap();
        assert!(restored.contains("keep"));
        assert!(restored.contains("dark"));
        assert!(!restored.contains("prismlab"));
        if runtime == ConfigRuntime::Pi {
            assert!(!f.path(runtime).with_file_name("models.json").exists());
        }
    }
}

#[test]
fn new_pi_provider_and_default_are_one_confirmed_change_and_both_restore_to_absent() {
    let f = Fixture::new();
    let c = f.save("chat", ApiProtocol::OpenaiChat, ApiAuthentication::Bearer);
    let p = f.preview(ConfigRuntime::Pi, &c, 0).unwrap();
    f.confirm(&p, "apply");
    let settings: Value =
        serde_json::from_slice(&fs::read(f.path(ConfigRuntime::Pi)).unwrap()).unwrap();
    let models: Value = serde_json::from_slice(
        &fs::read(f.path(ConfigRuntime::Pi).with_file_name("models.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(settings["defaultProvider"], "prismlab");
    assert_eq!(settings["defaultModel"], "model-a");
    assert_eq!(models["providers"]["prismlab"]["api"], "openai-completions");
    assert_eq!(models["providers"]["prismlab"]["apiKey"], KEY);
    f.restore(ConfigRuntime::Pi, 1);
    assert!(!f.path(ConfigRuntime::Pi).exists());
    assert!(
        !f.path(ConfigRuntime::Pi)
            .with_file_name("models.json")
            .exists()
    );
}

#[test]
fn pi_secondary_file_changes_invalidate_preview_before_either_write() {
    let f = Fixture::new();
    f.write(ConfigRuntime::Pi, "{\"theme\":\"dark\"}");
    let c = f.save("chat", ApiProtocol::OpenaiChat, ApiAuthentication::Bearer);
    let p = f.preview(ConfigRuntime::Pi, &c, 0).unwrap();
    fs::write(
        f.path(ConfigRuntime::Pi).with_file_name("models.json"),
        "{\"providers\":{\"mine\":{}}}",
    )
    .unwrap();
    assert_eq!(
        f.service.confirm("apply", &p.preview_id, 0, true),
        Err(AgentConfigError::PreviewStale)
    );
    assert_eq!(
        fs::read_to_string(f.path(ConfigRuntime::Pi)).unwrap(),
        "{\"theme\":\"dark\"}"
    );
}

#[test]
fn pi_scope_keeps_existing_entries_and_restore_keeps_the_original_scope() {
    let f = Fixture::new();
    f.write(ConfigRuntime::Pi, "{\"enabledModels\":[\"mine/a\"]}");
    let c = f.save("chat", ApiProtocol::OpenaiChat, ApiAuthentication::Bearer);
    f.confirm(&f.preview(ConfigRuntime::Pi, &c, 0).unwrap(), "apply");
    let settings: Value =
        serde_json::from_slice(&fs::read(f.path(ConfigRuntime::Pi)).unwrap()).unwrap();
    assert_eq!(
        settings["enabledModels"],
        json!(["mine/a", "prismlab/model-a"])
    );
    f.restore(ConfigRuntime::Pi, 1);
    let settings: Value =
        serde_json::from_slice(&fs::read(f.path(ConfigRuntime::Pi)).unwrap()).unwrap();
    assert_eq!(settings["enabledModels"], json!(["mine/a"]));
}

#[test]
fn edited_provider_fields_are_drift_for_every_added_writer() {
    for runtime in [
        ConfigRuntime::OpenCode,
        ConfigRuntime::Pi,
        ConfigRuntime::Kimi,
        ConfigRuntime::Qwen,
    ] {
        let f = Fixture::new();
        let c = f.save("chat", ApiProtocol::OpenaiChat, ApiAuthentication::Bearer);
        f.confirm(&f.preview(runtime, &c, 0).unwrap(), "apply");
        let p = if runtime == ConfigRuntime::Pi {
            f.path(runtime).with_file_name("models.json")
        } else {
            f.path(runtime).to_owned()
        };
        let bytes = fs::read_to_string(&p)
            .unwrap()
            .replace("example.test", "changed.test");
        fs::write(p, bytes).unwrap();
        assert!(matches!(
            f.preview(runtime, &c, 1),
            Err(AgentConfigError::ConfigDrift(_))
        ));
        assert_eq!(
            f.service.applied_channel(runtime).unwrap(),
            AppliedChannelState::Drifted
        );
    }
}

#[test]
fn qwen_existing_model_entries_and_secrets_survive_without_entering_preview() {
    let f = Fixture::new();
    f.write(ConfigRuntime::Qwen, r#"{"modelProviders":{"openai":[{"id":"mine","apiKey":"original-secret","baseUrl":"https://mine.test"}]}}"#);
    let c = f.save("chat", ApiProtocol::OpenaiChat, ApiAuthentication::Bearer);
    let p = f.preview(ConfigRuntime::Qwen, &c, 0).unwrap();
    assert!(
        !serde_json::to_string(&p)
            .unwrap()
            .contains("original-secret")
    );
    f.confirm(&p, "apply");
    let saved: Value =
        serde_json::from_slice(&fs::read(f.path(ConfigRuntime::Qwen)).unwrap()).unwrap();
    assert_eq!(
        saved["modelProviders"]["openai"].as_array().unwrap().len(),
        2
    );
    assert_eq!(
        saved["modelProviders"]["openai"][0]["apiKey"],
        "original-secret"
    );
    f.restore(ConfigRuntime::Qwen, 1);
    let saved: Value =
        serde_json::from_slice(&fs::read(f.path(ConfigRuntime::Qwen)).unwrap()).unwrap();
    assert_eq!(
        saved["modelProviders"]["openai"].as_array().unwrap().len(),
        1
    );
}

#[test]
fn protocol_and_foreign_provider_conflicts_are_refused_before_write() {
    let f = Fixture::new();
    let c = f.save(
        "anthropic",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
    );
    for runtime in [ConfigRuntime::Kimi, ConfigRuntime::Qwen] {
        assert_eq!(
            f.preview(runtime, &c, 0).unwrap_err(),
            AgentConfigError::UnsupportedProtocol
        );
    }
    f.write(
        ConfigRuntime::OpenCode,
        r#"{"provider":{"prismlab":{"name":"mine"}}}"#,
    );
    assert_eq!(
        f.preview(ConfigRuntime::OpenCode, &c, 0).unwrap_err(),
        AgentConfigError::ProviderIdConflict
    );
    f.write(ConfigRuntime::Pi, "{}");
    fs::write(
        f.path(ConfigRuntime::Pi).with_file_name("models.json"),
        "broken",
    )
    .unwrap();
    assert_eq!(
        f.preview(ConfigRuntime::Pi, &c, 0).unwrap_err(),
        AgentConfigError::InvalidNativeConfiguration
    );
    assert_eq!(
        f.service
            .applied(ConfigRuntime::Pi)
            .unwrap()
            .current
            .unwrap()
            .state,
        "unreadable"
    );
}

#[test]
fn opencode_and_pi_select_native_protocol_implementations() {
    for (protocol, auth, expected_open, expected_pi) in [
        (
            ApiProtocol::AnthropicMessages,
            ApiAuthentication::XApiKey,
            "@ai-sdk/anthropic",
            "anthropic-messages",
        ),
        (
            ApiProtocol::OpenaiResponses,
            ApiAuthentication::Bearer,
            "@ai-sdk/openai",
            "openai-responses",
        ),
        (
            ApiProtocol::OpenaiChat,
            ApiAuthentication::Bearer,
            "@ai-sdk/openai-compatible",
            "openai-completions",
        ),
    ] {
        let f = Fixture::new();
        let c = f.save("channel", protocol, auth);
        f.confirm(&f.preview(ConfigRuntime::OpenCode, &c, 0).unwrap(), "open");
        f.confirm(&f.preview(ConfigRuntime::Pi, &c, 0).unwrap(), "pi");
        assert!(
            fs::read_to_string(f.path(ConfigRuntime::OpenCode))
                .unwrap()
                .contains(expected_open)
        );
        assert!(
            fs::read_to_string(f.path(ConfigRuntime::Pi).with_file_name("models.json"))
                .unwrap()
                .contains(expected_pi)
        );
    }
}

#[test]
fn pi_secret_is_literal_and_does_not_become_a_native_shell_expression() {
    let f = Fixture::new();
    let c = f.save("chat", ApiProtocol::OpenaiChat, ApiAuthentication::Bearer);
    let c = f
        .service
        .put_channel(
            "update",
            "chat",
            c.version,
            ChannelInput {
                name: c.name,
                preset_id: None,
                provider_label: c.provider_label,
                protocol: c.protocol,
                base_url: c.base_url,
                auth: c.auth,
                key: SecretUpdate::Set {
                    value: "!literal-$VARIABLE".into(),
                },
                models: c.models,
                headers: Default::default(),
                http_proxy: None,
                default_model: c.default_model,
                allow_loopback_http: false,
            },
        )
        .unwrap()
        .channel;
    let p = f.preview(ConfigRuntime::Pi, &c, 0).unwrap();
    assert!(!serde_json::to_string(&p).unwrap().contains("VARIABLE"));
    f.confirm(&p, "pi");
    let value: Value = serde_json::from_slice(
        &fs::read(f.path(ConfigRuntime::Pi).with_file_name("models.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        value["providers"]["prismlab"]["apiKey"],
        "$!literal-$$VARIABLE"
    );
}

#[test]
fn modern_kimi_declares_tools_and_legacy_kimi_omits_the_unknown_capability() {
    for legacy in [false, true] {
        let mut f = Fixture::new();
        // Move the service without moving Fixture, which owns directory cleanup.
        let replacement = AgentConfigService::open_with_targets(
            AgentConfigPaths {
                private_root: f.root.join("private"),
                claude_settings: f.root.join("claude/settings.json"),
                codex_config: f.root.join("codex/config.toml"),
                forbidden_roots: vec![f.root.join("project")],
            },
            f.targets.clone(),
            Arc::new(TestAcl),
        )
        .unwrap()
        .with_legacy_kimi(legacy);
        f.service = replacement;
        let c = f.save("chat", ApiProtocol::OpenaiChat, ApiAuthentication::Bearer);
        f.confirm(&f.preview(ConfigRuntime::Kimi, &c, 0).unwrap(), "kimi");
        let saved = fs::read_to_string(f.path(ConfigRuntime::Kimi)).unwrap();
        assert_eq!(saved.contains("tool_use"), !legacy);
    }
}

#[test]
fn an_invalid_optional_target_does_not_disable_other_agents() {
    let f = Fixture::new();
    let service = AgentConfigService::open_with_targets(
        AgentConfigPaths {
            private_root: f.root.join("private"),
            claude_settings: f.root.join("claude/settings.json"),
            codex_config: f.root.join("codex/config.toml"),
            forbidden_roots: vec![f.root.join("project")],
        },
        BTreeMap::from([(ConfigRuntime::Qwen, f.root.join("project/settings.json"))]),
        Arc::new(TestAcl),
    )
    .unwrap();
    assert_eq!(
        service
            .applied(ConfigRuntime::Qwen)
            .unwrap()
            .current
            .unwrap()
            .state,
        "unreadable"
    );
    assert_eq!(
        service.applied(ConfigRuntime::Claude).unwrap().status,
        AppliedStatus::Unmanaged
    );
    assert!(service.channels().unwrap().is_empty());
}
