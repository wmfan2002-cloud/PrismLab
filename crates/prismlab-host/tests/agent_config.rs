use std::{
    fmt::Debug,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use prismlab_host::{
    NativeRuntime,
    agent_config::{
        AclBackend, AgentConfigError, AgentConfigPaths, AgentConfigService, ApiAuthentication,
        ApiProtocol, AppliedChannelState, AppliedStatus, ChannelInput, ChannelModel, ChannelView,
        FieldDisplay, ModelOrigin, NativeConfigAction, NativeConfigPreview, NativePreviewRequest,
        NativeWriteReceipt, SecretUpdate,
    },
};
use serde::Serialize;
use serde_json::{Value, json};

static NEXT: AtomicU64 = AtomicU64::new(0);
const KEY_A: &str = "synthetic-private-channel-key-alpha";
const KEY_B: &str = "synthetic-key-beta-is-a-different-length";
const ORIGINAL_KEY: &str = "synthetic-original-native-key";

/// This test backend verifies call boundaries only. Real ACL behavior belongs
/// to the small platform-specific I/O suite, not every service operation.
#[derive(Debug, Default)]
struct FakeAcl {
    directory_calls: AtomicUsize,
    copy_calls: AtomicUsize,
    fail_directory: AtomicBool,
    fail_copy: AtomicBool,
    edit_during_copy: Mutex<Option<(PathBuf, Vec<u8>)>>,
    #[cfg(windows)]
    journal_to_hold: Mutex<Option<PathBuf>>,
    #[cfg(windows)]
    held_journal: Mutex<Option<fs::File>>,
}

impl FakeAcl {
    fn calls(&self) -> (usize, usize) {
        (
            self.directory_calls.load(Ordering::SeqCst),
            self.copy_calls.load(Ordering::SeqCst),
        )
    }
}

impl AclBackend for FakeAcl {
    fn secure_private_directory(&self, _directory: &Path) -> Result<(), AgentConfigError> {
        self.directory_calls.fetch_add(1, Ordering::SeqCst);
        if self.fail_directory.load(Ordering::SeqCst) {
            Err(AgentConfigError::StorageUnavailable)
        } else {
            Ok(())
        }
    }

    fn copy_acl(&self, _source: &Path, _destination: &Path) -> Result<(), AgentConfigError> {
        self.copy_calls.fetch_add(1, Ordering::SeqCst);
        if let Some((path, bytes)) = self.edit_during_copy.lock().unwrap().take() {
            fs::write(path, bytes).unwrap();
        }
        #[cfg(windows)]
        if let Some(path) = self.journal_to_hold.lock().unwrap().take() {
            use std::os::windows::fs::OpenOptionsExt;
            // Permit journal reads but prevent its atomic replacement. The
            // native target is unaffected; no timing or helper process needed.
            *self.held_journal.lock().unwrap() = Some(
                fs::OpenOptions::new()
                    .read(true)
                    .share_mode(3)
                    .open(path)
                    .unwrap(),
            );
        }
        if self.fail_copy.load(Ordering::SeqCst) {
            Err(AgentConfigError::StorageUnavailable)
        } else {
            Ok(())
        }
    }
}

struct Fixture {
    root: PathBuf,
    paths: AgentConfigPaths,
    acl: Arc<FakeAcl>,
}

impl Fixture {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "prismlab-agent-config-service-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        for child in ["claude", "codex", "workspace"] {
            fs::create_dir(root.join(child)).unwrap();
        }
        let paths = AgentConfigPaths {
            private_root: root.join("lab-config"),
            claude_settings: root.join("claude/settings.json"),
            codex_config: root.join("codex/config.toml"),
            forbidden_roots: vec![root.join("workspace")],
        };
        Self {
            root,
            paths,
            acl: Arc::new(FakeAcl::default()),
        }
    }

    fn open(&self) -> AgentConfigService {
        self.try_open().unwrap()
    }

    fn try_open(&self) -> Result<AgentConfigService, AgentConfigError> {
        let before = self.acl.calls();
        let result = AgentConfigService::open_with_acl(self.paths.clone(), self.acl.clone());
        assert_eq!(self.acl.calls(), (before.0 + 1, before.1));
        result
    }

    fn write_claude(&self, text: &str) {
        fs::write(&self.paths.claude_settings, text).unwrap();
    }

    fn write_codex(&self, text: &str) {
        fs::write(&self.paths.codex_config, text).unwrap();
    }

    fn claude(&self) -> Value {
        serde_json::from_slice(&fs::read(&self.paths.claude_settings).unwrap()).unwrap()
    }

    fn codex(&self) -> toml::Value {
        toml::from_str(&fs::read_to_string(&self.paths.codex_config).unwrap()).unwrap()
    }

    fn target_bytes(&self, runtime: NativeRuntime) -> Option<Vec<u8>> {
        let path = match runtime {
            NativeRuntime::Claude => &self.paths.claude_settings,
            NativeRuntime::Codex => &self.paths.codex_config,
        };
        match fs::read(path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => panic!("synthetic target read failed: {error}"),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // This fixture owns exactly one temporary child. Never remove a tested
        // target or a path supplied by production code as the cleanup root.
        if let (Ok(root), Ok(parent)) = (
            fs::canonicalize(&self.root),
            fs::canonicalize(std::env::temp_dir()),
        ) && root.parent() == Some(parent.as_path())
            && root.file_name().is_some_and(|name| {
                name.to_string_lossy()
                    .starts_with("prismlab-agent-config-service-")
            })
        {
            let _ = fs::remove_dir_all(root);
        }
    }
}

fn input(protocol: ApiProtocol, auth: ApiAuthentication, key: &str) -> ChannelInput {
    ChannelInput {
        name: "合成研究渠道".into(),
        preset_id: None,
        provider_label: "合成提供方".into(),
        protocol,
        base_url: "https://provider.example/api".into(),
        auth,
        key: SecretUpdate::Set { value: key.into() },
        headers: Default::default(),
        http_proxy: None,
        models: vec![ChannelModel {
            id: "model-a".into(),
            label: Some("合成模型 A".into()),
            origin: ModelOrigin::Manual,
            observed_at: None,
            ..Default::default()
        }],
        default_model: Some("model-a".into()),
        allow_loopback_http: false,
    }
}

fn save(
    service: &AgentConfigService,
    id: &str,
    protocol: ApiProtocol,
    auth: ApiAuthentication,
    key: &str,
) -> ChannelView {
    service
        .put_channel(&format!("save-{id}"), id, 0, input(protocol, auth, key))
        .unwrap()
        .channel
}

fn apply_preview(
    service: &AgentConfigService,
    runtime: NativeRuntime,
    version: u64,
    channel: &ChannelView,
) -> NativeConfigPreview {
    service
        .preview(NativePreviewRequest {
            runtime,
            expected_version: version,
            action: NativeConfigAction::Apply {
                channel_id: channel.id.clone(),
                channel_version: channel.version,
            },
        })
        .unwrap()
}

fn apply(
    service: &AgentConfigService,
    command: &str,
    runtime: NativeRuntime,
    version: u64,
    channel: &ChannelView,
) -> NativeWriteReceipt {
    let preview = apply_preview(service, runtime, version, channel);
    service
        .confirm(command, &preview.preview_id, version, true)
        .unwrap()
}

fn restore(
    service: &AgentConfigService,
    command: &str,
    runtime: NativeRuntime,
    version: u64,
) -> NativeWriteReceipt {
    let preview = service
        .preview(NativePreviewRequest {
            runtime,
            expected_version: version,
            action: NativeConfigAction::Restore,
        })
        .unwrap();
    service
        .confirm(command, &preview.preview_id, version, true)
        .unwrap()
}

fn assert_redacted(value: &(impl Debug + Serialize)) {
    let debug = format!("{value:?}");
    let encoded = serde_json::to_string(value).unwrap();
    for secret in [KEY_A, KEY_B, ORIGINAL_KEY] {
        assert!(!debug.contains(secret), "Debug exposed a synthetic key");
        assert!(
            !encoded.contains(secret),
            "public JSON exposed a synthetic key"
        );
    }
}

#[test]
fn channel_crud_masks_keep_set_clear_and_replays_without_native_writes() {
    let fixture = Fixture::new();
    let service = fixture.open();
    assert!(service.channels().unwrap().is_empty());
    let first = service
        .put_channel(
            "create",
            "research",
            0,
            input(
                ApiProtocol::OpenaiResponses,
                ApiAuthentication::Bearer,
                KEY_A,
            ),
        )
        .unwrap();
    assert_eq!(first.channel.version, 1);
    assert!(
        first
            .channel
            .key_mask
            .as_ref()
            .is_some_and(|mask| !mask.is_empty())
    );
    assert_redacted(&first);
    let replay = service
        .put_channel(
            "create",
            "research",
            0,
            input(
                ApiProtocol::OpenaiResponses,
                ApiAuthentication::Bearer,
                KEY_B,
            ),
        )
        .unwrap();
    assert_eq!(replay, first);

    let mut keep = input(
        ApiProtocol::OpenaiResponses,
        ApiAuthentication::Bearer,
        KEY_A,
    );
    keep.key = SecretUpdate::Keep;
    keep.name = "改名但保留密钥".into();
    let second = service.put_channel("keep", "research", 1, keep).unwrap();
    assert_eq!(second.channel.version, 2);
    assert_eq!(second.channel.key_mask, first.channel.key_mask);
    let third = service
        .put_channel(
            "replace",
            "research",
            2,
            input(
                ApiProtocol::OpenaiResponses,
                ApiAuthentication::Bearer,
                KEY_B,
            ),
        )
        .unwrap();
    assert_eq!(first.channel.key_mask.as_deref(), Some("••••lpha"));
    assert_eq!(third.channel.key_mask.as_deref(), Some("••••ngth"));
    let mut clear = input(ApiProtocol::OpenaiResponses, ApiAuthentication::None, KEY_A);
    clear.key = SecretUpdate::Clear;
    let fourth = service.put_channel("clear", "research", 3, clear).unwrap();
    assert_eq!(fourth.channel.version, 4);
    assert_eq!(fourth.channel.key_mask, None);
    assert_redacted(&fourth);
    assert_eq!(service.channels().unwrap(), vec![fourth.channel]);
    assert_eq!(fixture.target_bytes(NativeRuntime::Claude), None);
    assert_eq!(fixture.target_bytes(NativeRuntime::Codex), None);

    let deleted = service.delete_channel("delete", "research", 4).unwrap();
    assert_eq!(deleted.channel_id, "research");
    assert!(service.channels().unwrap().is_empty());
    assert_eq!(
        service.delete_channel("delete", "research", 4).unwrap(),
        deleted
    );
    assert_eq!(fixture.acl.calls(), (1, 0));
}

#[test]
fn channel_cas_command_scope_and_write_only_secret_debug_are_enforced() {
    let fixture = Fixture::new();
    let service = fixture.open();
    let channel = save(
        &service,
        "a",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    assert_eq!(
        service
            .put_channel(
                "stale",
                "a",
                0,
                input(
                    ApiProtocol::AnthropicMessages,
                    ApiAuthentication::XApiKey,
                    KEY_B
                ),
            )
            .unwrap_err(),
        AgentConfigError::VersionConflict
    );
    assert_eq!(
        service
            .put_channel(
                "save-a",
                "other",
                0,
                input(
                    ApiProtocol::AnthropicMessages,
                    ApiAuthentication::XApiKey,
                    KEY_B
                ),
            )
            .unwrap_err(),
        AgentConfigError::CommandConflict
    );
    assert_eq!(
        service
            .delete_channel("save-a", "a", channel.version)
            .unwrap_err(),
        AgentConfigError::CommandConflict
    );
    let secret = SecretUpdate::Set {
        value: KEY_A.into(),
    };
    assert!(!format!("{secret:?}").contains(KEY_A));
    assert!(
        !format!(
            "{:?}",
            input(
                ApiProtocol::AnthropicMessages,
                ApiAuthentication::XApiKey,
                KEY_A
            )
        )
        .contains(KEY_A)
    );
    for base_url in [
        format!("https://user:{KEY_B}@provider.example/v1"),
        format!("https://provider.example/v1?token={KEY_B}"),
    ] {
        let mut unvalidated = input(
            ApiProtocol::AnthropicMessages,
            ApiAuthentication::XApiKey,
            KEY_A,
        );
        unvalidated.base_url = base_url;
        let debug = format!("{unvalidated:?}");
        assert!(!debug.contains(KEY_A));
        assert!(!debug.contains(KEY_B));
        assert!(!debug.contains(&unvalidated.base_url));
    }
}

#[test]
fn unchanged_channel_saves_resolve_secret_operations_without_invalidating_native_previews() {
    let fixture = Fixture::new();
    let service = fixture.open();
    let channel = save(
        &service,
        "stable",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    let preview = apply_preview(&service, NativeRuntime::Claude, 0, &channel);
    for (command, key) in [
        ("same-keep", SecretUpdate::Keep),
        (
            "same-set",
            SecretUpdate::Set {
                value: KEY_A.into(),
            },
        ),
    ] {
        let mut unchanged = input(
            ApiProtocol::AnthropicMessages,
            ApiAuthentication::XApiKey,
            KEY_A,
        );
        unchanged.key = key;
        let receipt = service
            .put_channel(command, "stable", 1, unchanged)
            .unwrap();
        assert_eq!(receipt.channel, channel);
        let bytes = fs::read(fixture.paths.private_root.join("channels.json")).unwrap();
        let replay = service
            .put_channel(
                command,
                "stable",
                0,
                input(
                    ApiProtocol::AnthropicMessages,
                    ApiAuthentication::XApiKey,
                    KEY_B,
                ),
            )
            .unwrap();
        assert_eq!(replay, receipt);
        assert_eq!(
            fs::read(fixture.paths.private_root.join("channels.json")).unwrap(),
            bytes
        );
    }
    service
        .confirm("apply-still-current", &preview.preview_id, 0, true)
        .unwrap();
    assert_eq!(
        service
            .applied(NativeRuntime::Claude)
            .unwrap()
            .channel_version,
        Some(1)
    );
    assert_eq!(
        service.channels().unwrap().as_slice(),
        std::slice::from_ref(&channel)
    );
    assert_eq!(
        service
            .put_channel(
                "same-stale",
                "stable",
                0,
                input(
                    ApiProtocol::AnthropicMessages,
                    ApiAuthentication::XApiKey,
                    KEY_A
                )
            )
            .unwrap_err(),
        AgentConfigError::VersionConflict
    );
    assert!(matches!(
        service.put_channel(
            "empty-set",
            "stable",
            1,
            input(
                ApiProtocol::AnthropicMessages,
                ApiAuthentication::XApiKey,
                ""
            )
        ),
        Err(AgentConfigError::InvalidInput(_))
    ));
    let changed = service
        .put_channel(
            "changed-secret",
            "stable",
            1,
            input(
                ApiProtocol::AnthropicMessages,
                ApiAuthentication::XApiKey,
                KEY_B,
            ),
        )
        .unwrap();
    assert_eq!(changed.channel.version, 2);
    assert_eq!(channel.key_mask.as_deref(), Some("••••lpha"));
    assert_eq!(changed.channel.key_mask.as_deref(), Some("••••ngth"));
    let reopened = fixture.open();
    assert_eq!(reopened.channels().unwrap(), [changed.channel]);
    assert_eq!(
        reopened.operation("same-keep").unwrap(),
        prismlab_host::agent_config::AgentConfigOperation::ChannelWrite(
            prismlab_host::agent_config::ChannelWriteReceipt {
                command_id: "same-keep".into(),
                channel,
            }
        )
    );

    let mut anonymous = input(ApiProtocol::OpenaiResponses, ApiAuthentication::None, "");
    anonymous.key = SecretUpdate::Clear;
    let created = reopened
        .put_channel("create-anonymous", "anonymous", 0, anonymous.clone())
        .unwrap();
    assert_eq!(
        reopened
            .put_channel("same-anonymous", "anonymous", 1, anonymous)
            .unwrap()
            .channel,
        created.channel
    );
}

#[test]
fn invalid_channels_never_create_a_channel_or_native_file() {
    let fixture = Fixture::new();
    let service = fixture.open();
    let bases = [
        "https://secret@example.test/v1",
        "https://example.test/v1?token=synthetic-secret",
        "https://example.test/v1#token",
        "https://example.test/\nsecret",
        "http://provider.example/v1",
        "https://example.test/%0asecret",
        "https://example.test:%2f/v1",
    ];
    for (index, base) in bases.into_iter().enumerate() {
        let mut invalid = input(
            ApiProtocol::OpenaiResponses,
            ApiAuthentication::Bearer,
            KEY_A,
        );
        invalid.base_url = base.into();
        assert!(matches!(
            service.put_channel(&format!("bad-url-{index}"), "invalid", 0, invalid),
            Err(AgentConfigError::InvalidInput(_))
        ));
    }
    let mut missing = input(
        ApiProtocol::OpenaiResponses,
        ApiAuthentication::Bearer,
        KEY_A,
    );
    missing.key = SecretUpdate::Clear;
    assert!(
        service
            .put_channel("missing", "invalid", 0, missing)
            .is_err()
    );
    let none_with_key = input(ApiProtocol::OpenaiResponses, ApiAuthentication::None, KEY_A);
    assert!(
        service
            .put_channel("none-with-key", "invalid", 0, none_with_key)
            .is_err()
    );
    let mut duplicate = input(
        ApiProtocol::OpenaiResponses,
        ApiAuthentication::Bearer,
        KEY_A,
    );
    duplicate.models.push(duplicate.models[0].clone());
    assert!(
        service
            .put_channel("duplicate", "invalid", 0, duplicate)
            .is_err()
    );
    assert!(service.channels().unwrap().is_empty());
    assert_eq!(fixture.target_bytes(NativeRuntime::Codex), None);
}

#[test]
fn loopback_http_requires_confirmation_and_draft_requires_model_before_apply() {
    let fixture = Fixture::new();
    let service = fixture.open();
    let mut local = input(ApiProtocol::OpenaiResponses, ApiAuthentication::None, KEY_A);
    local.key = SecretUpdate::Clear;
    local.base_url = "http://127.0.0.1:38111/v1".into();
    assert!(
        service
            .put_channel("unconfirmed", "local", 0, local.clone())
            .is_err()
    );
    local.allow_loopback_http = true;
    local.default_model = None;
    let draft = service
        .put_channel("draft", "local", 0, local)
        .unwrap()
        .channel;
    assert!(matches!(
        service.preview(NativePreviewRequest {
            runtime: NativeRuntime::Codex,
            expected_version: 0,
            action: NativeConfigAction::Apply {
                channel_id: draft.id,
                channel_version: draft.version,
            },
        }),
        Err(AgentConfigError::InvalidInput(_))
    ));
    assert_eq!(fixture.target_bytes(NativeRuntime::Codex), None);
}

#[test]
fn claude_apply_is_explicit_precise_masked_and_backed_up() {
    let fixture = Fixture::new();
    let original = format!(
        "{{\n  \"model\": \"old-model\",\n  \"env\": {{\n    \"ANTHROPIC_AUTH_TOKEN\": \"{ORIGINAL_KEY}\",\n    \"ANTHROPIC_MODEL\": \"old-env-model\",\n    \"CLAUDE_CODE_USE_BEDROCK\": \"1\",\n    \"AWS_REGION\": \"eu-test-1\",\n    \"UNRELATED\": \"keep\"\n  }},\n  \"permissions\": {{\"deny\": [\"Bash(rm *)\"]}},\n  \"hooks\": {{\"keep\": true}}\n}}\n"
    );
    fixture.write_claude(&original);
    let service = fixture.open();
    let channel = save(
        &service,
        "claude",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    assert_eq!(fixture.acl.calls(), (1, 0));
    let preview = apply_preview(&service, NativeRuntime::Claude, 0, &channel);
    assert_eq!(fixture.acl.calls(), (1, 0));
    assert_eq!(
        fs::read_to_string(&fixture.paths.claude_settings).unwrap(),
        original
    );
    assert!(!preview.changes.is_empty());
    assert_redacted(&preview);
    assert_eq!(
        service
            .confirm("apply", &preview.preview_id, 0, false)
            .unwrap_err(),
        AgentConfigError::ConfirmationRequired
    );
    assert_eq!(fixture.acl.calls(), (1, 0));
    assert_eq!(
        fs::read_to_string(&fixture.paths.claude_settings).unwrap(),
        original
    );
    let receipt = service
        .confirm("apply", &preview.preview_id, 0, true)
        .unwrap();
    assert_eq!(fixture.acl.calls(), (1, 1));
    assert_eq!(receipt.status, AppliedStatus::Managed);
    assert_eq!(receipt.applied_version, 1);
    assert!(receipt.backup_id.is_some());
    assert_redacted(&receipt);
    let changed = receipt.change.as_ref().unwrap();
    assert_eq!(changed.runtime, NativeRuntime::Claude);
    assert_eq!(changed.target.model.as_deref(), Some("model-a"));
    assert_eq!(
        changed.target.base_host.as_deref(),
        Some("provider.example")
    );
    let settings = fixture.claude();
    assert_eq!(settings["model"], "model-a");
    assert_eq!(
        settings["env"]["ANTHROPIC_BASE_URL"],
        "https://provider.example/api"
    );
    assert_eq!(settings["env"]["ANTHROPIC_API_KEY"], KEY_A);
    assert!(settings["env"].get("ANTHROPIC_AUTH_TOKEN").is_none());
    assert!(settings["env"].get("ANTHROPIC_MODEL").is_none());
    assert!(settings["env"].get("CLAUDE_CODE_USE_BEDROCK").is_none());
    assert_eq!(settings["env"]["AWS_REGION"], "eu-test-1");
    assert_eq!(settings["env"]["UNRELATED"], "keep");
    assert_eq!(settings["permissions"]["deny"], json!(["Bash(rm *)"]));
    assert_eq!(settings["hooks"], json!({"keep":true}));
    let backups = fs::read_dir(fixture.paths.private_root.join("backups")).unwrap();
    assert!(backups.filter_map(Result::ok).any(|entry| {
        entry.file_type().unwrap().is_file()
            && fs::read(entry.path()).unwrap() == original.as_bytes()
    }));
    let status = service.applied(NativeRuntime::Claude).unwrap();
    assert_eq!(status.channel_id.as_deref(), Some("claude"));
    assert_eq!(status.status, AppliedStatus::Managed);
    assert!(!status.pending_write);
    assert_redacted(&status);
    assert_eq!(fixture.target_bytes(NativeRuntime::Codex), None);
    assert_eq!(fixture.acl.calls(), (1, 1));
}

#[test]
fn claude_bearer_is_not_converted_to_an_api_key_and_helper_is_not_run() {
    let fixture = Fixture::new();
    fixture.write_claude(&format!(
        "{{\"env\":{{\"ANTHROPIC_API_KEY\":\"{ORIGINAL_KEY}\"}},\"apiKeyHelper\":\"do-not-execute-test-helper\"}}"
    ));
    let service = fixture.open();
    let bearer = save(
        &service,
        "bearer",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::Bearer,
        KEY_B,
    );
    let before = fixture.target_bytes(NativeRuntime::Claude);
    assert!(matches!(
        service.preview(NativePreviewRequest {
            runtime: NativeRuntime::Claude,
            expected_version: 0,
            action: NativeConfigAction::Apply {
                channel_id: bearer.id.clone(),
                channel_version: bearer.version,
            },
        }),
        Err(AgentConfigError::InvalidInput(_)) | Err(AgentConfigError::UnsupportedProtocol)
    ));
    assert_eq!(fixture.target_bytes(NativeRuntime::Claude), before);
    fixture.write_claude(&format!(
        "{{\"env\":{{\"ANTHROPIC_API_KEY\":\"{ORIGINAL_KEY}\"}}}}"
    ));
    apply(&service, "apply-bearer", NativeRuntime::Claude, 0, &bearer);
    let settings = fixture.claude();
    assert_eq!(settings["env"]["ANTHROPIC_AUTH_TOKEN"], KEY_B);
    assert!(settings["env"].get("ANTHROPIC_API_KEY").is_none());
}

#[test]
fn codex_responses_uses_literal_bearer_preserving_other_tables_and_comments() {
    let fixture = Fixture::new();
    let original = "# user header\nmodel = 'old-model' # keep model comment\nmodel_provider = 'old-provider'\n\n[mcp_servers.user_tool]\ncommand = 'do-not-execute' # keep tool comment\n\n[model_providers.old-provider]\nname = 'Original'\nbase_url = 'https://old.example/v1'\nwire_api = 'responses'\n";
    fixture.write_codex(original);
    let service = fixture.open();
    let channel = save(
        &service,
        "codex",
        ApiProtocol::OpenaiResponses,
        ApiAuthentication::Bearer,
        KEY_A,
    );
    let receipt = apply(&service, "codex-apply", NativeRuntime::Codex, 0, &channel);
    let text = fs::read_to_string(&fixture.paths.codex_config).unwrap();
    assert!(text.starts_with("# user header\n"));
    assert!(text.contains("command = 'do-not-execute' # keep tool comment"));
    assert!(text.contains("# keep model comment"));
    let config = fixture.codex();
    assert_eq!(config["model"].as_str(), Some("model-a"));
    assert_eq!(config["model_provider"].as_str(), Some("prismlab"));
    let provider = &config["model_providers"]["prismlab"];
    assert_eq!(provider["name"].as_str(), Some("PrismLab"));
    assert_eq!(
        provider["base_url"].as_str(),
        Some("https://provider.example/api")
    );
    assert_eq!(provider["wire_api"].as_str(), Some("responses"));
    assert_eq!(provider["requires_openai_auth"].as_bool(), Some(false));
    assert_eq!(provider["experimental_bearer_token"].as_str(), Some(KEY_A));
    assert!(provider.get("env_key").is_none());
    assert!(provider.get("http_headers").is_none());
    assert!(provider.get("auth").is_none());
    assert_eq!(
        config["model_providers"]["old-provider"]["name"].as_str(),
        Some("Original")
    );
    assert_eq!(
        receipt.change.as_ref().unwrap().target.provider.as_deref(),
        Some("prismlab")
    );
    assert_redacted(&receipt);
    assert!(
        !fixture
            .paths
            .codex_config
            .parent()
            .unwrap()
            .join("auth.json")
            .exists()
    );
}

#[test]
fn codex_existing_unowned_provider_id_is_not_taken_over() {
    let fixture = Fixture::new();
    let original = "[model_providers.prismlab]\nname = 'User provider'\nexperimental_bearer_token = 'synthetic-user-owned-token'\n";
    fixture.write_codex(original);
    let service = fixture.open();
    let channel = save(
        &service,
        "codex",
        ApiProtocol::OpenaiResponses,
        ApiAuthentication::Bearer,
        KEY_A,
    );
    assert_eq!(
        service
            .preview(NativePreviewRequest {
                runtime: NativeRuntime::Codex,
                expected_version: 0,
                action: NativeConfigAction::Apply {
                    channel_id: channel.id,
                    channel_version: channel.version,
                },
            })
            .unwrap_err(),
        AgentConfigError::ProviderIdConflict
    );
    assert_eq!(
        fs::read_to_string(&fixture.paths.codex_config).unwrap(),
        original
    );
    assert_eq!(
        service.applied(NativeRuntime::Codex).unwrap().status,
        AppliedStatus::Unmanaged
    );
}

#[test]
fn unsupported_runtime_protocol_combinations_leave_both_native_files_untouched() {
    let fixture = Fixture::new();
    let service = fixture.open();
    let chat = save(
        &service,
        "chat",
        ApiProtocol::OpenaiChat,
        ApiAuthentication::Bearer,
        KEY_A,
    );
    let messages = save(
        &service,
        "messages",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    let responses = save(
        &service,
        "responses",
        ApiProtocol::OpenaiResponses,
        ApiAuthentication::Bearer,
        KEY_A,
    );
    for (runtime, channel) in [
        (NativeRuntime::Claude, &chat),
        (NativeRuntime::Codex, &chat),
        (NativeRuntime::Claude, &responses),
        (NativeRuntime::Codex, &messages),
    ] {
        assert_eq!(
            service
                .preview(NativePreviewRequest {
                    runtime,
                    expected_version: 0,
                    action: NativeConfigAction::Apply {
                        channel_id: channel.id.clone(),
                        channel_version: channel.version
                    },
                })
                .unwrap_err(),
            AgentConfigError::UnsupportedProtocol
        );
    }
    assert_eq!(fixture.target_bytes(NativeRuntime::Claude), None);
    assert_eq!(fixture.target_bytes(NativeRuntime::Codex), None);
}

#[test]
fn target_changes_after_preview_require_a_new_preview_without_overwriting() {
    let fixture = Fixture::new();
    fixture.write_claude("{\"model\":\"old\"}\n");
    let service = fixture.open();
    let channel = save(
        &service,
        "a",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    let preview = apply_preview(&service, NativeRuntime::Claude, 0, &channel);
    let external = "{\"model\":\"old\",\"user_added\":true}\n";
    fixture.write_claude(external);
    assert!(matches!(
        service.confirm("stale", &preview.preview_id, 0, true),
        Err(AgentConfigError::PreviewStale)
    ));
    assert_eq!(
        fs::read_to_string(&fixture.paths.claude_settings).unwrap(),
        external
    );
    assert_eq!(service.applied(NativeRuntime::Claude).unwrap().version, 0);
    apply(&service, "fresh", NativeRuntime::Claude, 0, &channel);
    assert_eq!(fixture.claude()["user_added"], true);
}

#[test]
fn channel_switches_restore_the_first_original_values_not_the_previous_channel() {
    let fixture = Fixture::new();
    let original = json!({
        "model":"original-model",
        "env": {
            "ANTHROPIC_BASE_URL":"https://original.example/anthropic",
            "ANTHROPIC_AUTH_TOKEN":ORIGINAL_KEY,
            "ANTHROPIC_MODEL":"original-env-model",
            "CLAUDE_CODE_USE_VERTEX":"true",
            "UNRELATED":"initial"
        },
        "permissions":{"deny":["Write(secrets)"]}
    });
    fixture.write_claude(&serde_json::to_string_pretty(&original).unwrap());
    let service = fixture.open();
    let a = save(
        &service,
        "a",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    let mut b_input = input(
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::Bearer,
        KEY_B,
    );
    b_input.base_url = "https://second.example/anthropic".into();
    b_input.default_model = Some("model-b".into());
    let b = service
        .put_channel("save-b", "b", 0, b_input)
        .unwrap()
        .channel;
    let applied_a = apply(&service, "apply-a", NativeRuntime::Claude, 0, &a);
    let applied_b = apply(
        &service,
        "apply-b",
        NativeRuntime::Claude,
        applied_a.applied_version,
        &b,
    );
    assert_eq!(fixture.claude()["model"], "model-b");
    assert_eq!(fixture.claude()["env"]["ANTHROPIC_AUTH_TOKEN"], KEY_B);
    assert_eq!(
        service
            .applied(NativeRuntime::Claude)
            .unwrap()
            .channel_id
            .as_deref(),
        Some("b")
    );
    service
        .delete_channel("delete-inactive-a", "a", a.version)
        .unwrap();

    let mut externally_updated = fixture.claude();
    externally_updated["env"]["UNRELATED"] = json!("changed outside Lab");
    externally_updated["new_user_setting"] = json!({"keep":true});
    fixture.write_claude(&serde_json::to_string_pretty(&externally_updated).unwrap());
    let restored = restore(
        &service,
        "restore-first-original",
        NativeRuntime::Claude,
        applied_b.applied_version,
    );
    assert_eq!(restored.status, AppliedStatus::Restored);
    let after = fixture.claude();
    assert_eq!(after["model"], original["model"]);
    assert_eq!(
        after["env"]["ANTHROPIC_BASE_URL"],
        original["env"]["ANTHROPIC_BASE_URL"]
    );
    assert_eq!(after["env"]["ANTHROPIC_AUTH_TOKEN"], ORIGINAL_KEY);
    assert_eq!(after["env"]["ANTHROPIC_MODEL"], "original-env-model");
    assert_eq!(after["env"]["CLAUDE_CODE_USE_VERTEX"], "true");
    assert!(after["env"].get("ANTHROPIC_API_KEY").is_none());
    assert_eq!(after["env"]["UNRELATED"], "changed outside Lab");
    assert_eq!(after["new_user_setting"], json!({"keep":true}));
    assert_eq!(after["permissions"], original["permissions"]);
    assert!(
        service
            .applied(NativeRuntime::Claude)
            .unwrap()
            .channel_id
            .is_none()
    );
    assert_redacted(&restored);
}

#[test]
fn preview_shows_native_configuration_flags_and_models_but_masks_credentials() {
    for (runtime, protocol, auth, visible_path, visible_value, secret_path) in [
        (
            NativeRuntime::Codex,
            ApiProtocol::OpenaiResponses,
            ApiAuthentication::Bearer,
            "model_providers.prismlab.requires_openai_auth",
            json!(false),
            "model_providers.prismlab.experimental_bearer_token",
        ),
        (
            NativeRuntime::Claude,
            ApiProtocol::AnthropicMessages,
            ApiAuthentication::XApiKey,
            "env.CLAUDE_CODE_USE_BEDROCK",
            json!(true),
            "env.ANTHROPIC_API_KEY",
        ),
    ] {
        let fixture = Fixture::new();
        if runtime == NativeRuntime::Claude {
            fixture.write_claude(r#"{"env":{"CLAUDE_CODE_USE_BEDROCK":true}}"#);
        }
        let service = fixture.open();
        let channel = save(&service, "channel", protocol, auth, KEY_A);
        let preview = apply_preview(&service, runtime, 0, &channel);
        let flag = preview
            .changes
            .iter()
            .find(|field| field.path == visible_path)
            .unwrap();
        let visible = if runtime == NativeRuntime::Claude {
            &flag.before
        } else {
            &flag.after
        };
        assert_eq!(*visible, FieldDisplay::Value(visible_value));
        assert_eq!(
            preview
                .changes
                .iter()
                .find(|field| field.path == "model")
                .unwrap()
                .after,
            FieldDisplay::Value(json!("model-a"))
        );
        assert_eq!(
            preview
                .changes
                .iter()
                .find(|field| field.path == secret_path)
                .unwrap()
                .after,
            FieldDisplay::Masked
        );
        assert_redacted(&preview);
    }
}

#[test]
fn owned_field_drift_blocks_the_entire_restore_and_switch_but_release_does_not_write() {
    let fixture = Fixture::new();
    fixture.write_claude("{\"model\":\"original\",\"user_setting\":true}");
    let service = fixture.open();
    let a = save(
        &service,
        "a",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    let b = save(
        &service,
        "b",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_B,
    );
    let applied = apply(&service, "apply", NativeRuntime::Claude, 0, &a);
    let calls_after_apply = fixture.acl.calls();
    assert_eq!(calls_after_apply, (1, 1));
    assert_eq!(
        service
            .delete_channel("delete-active", "a", a.version)
            .unwrap_err(),
        AgentConfigError::ActiveChannel
    );
    let mut external = fixture.claude();
    external["env"]["ANTHROPIC_API_KEY"] = json!("synthetic-outside-edit");
    fixture.write_claude(&serde_json::to_string_pretty(&external).unwrap());
    let before = fixture.target_bytes(NativeRuntime::Claude);
    for action in [
        NativeConfigAction::Restore,
        NativeConfigAction::Apply {
            channel_id: b.id.clone(),
            channel_version: b.version,
        },
    ] {
        let error = service
            .preview(NativePreviewRequest {
                runtime: NativeRuntime::Claude,
                expected_version: applied.applied_version,
                action,
            })
            .unwrap_err();
        assert!(matches!(error, AgentConfigError::ConfigDrift(_)));
        assert!(!format!("{error:?}").contains("synthetic-outside-edit"));
        assert_eq!(fixture.target_bytes(NativeRuntime::Claude), before);
        assert_eq!(fixture.acl.calls(), calls_after_apply);
    }
    assert_eq!(
        service
            .release(
                "release",
                NativeRuntime::Claude,
                applied.applied_version,
                false
            )
            .unwrap_err(),
        AgentConfigError::ConfirmationRequired
    );
    let released = service
        .release(
            "release",
            NativeRuntime::Claude,
            applied.applied_version,
            true,
        )
        .unwrap();
    assert_eq!(released.status, AppliedStatus::Released);
    assert_eq!(released.change, None);
    let released_view = service.applied(NativeRuntime::Claude).unwrap();
    assert_eq!(released_view.channel_id, None);
    assert_eq!(released_view.channel_version, None);
    assert_eq!(released_view.released_channel_id.as_deref(), Some("a"));
    assert_eq!(fixture.target_bytes(NativeRuntime::Claude), before);
    assert_eq!(
        service
            .release(
                "release",
                NativeRuntime::Claude,
                applied.applied_version,
                true
            )
            .unwrap(),
        released
    );
    service
        .delete_channel("delete-released", "a", a.version)
        .unwrap();
    assert_eq!(
        service.applied(NativeRuntime::Claude).unwrap(),
        released_view
    );
    assert_redacted(&released);
    assert_eq!(fixture.acl.calls(), calls_after_apply);
}

#[test]
fn released_channel_identity_survives_reopen_and_is_cleared_on_apply_or_restore() {
    let fixture = Fixture::new();
    let service = fixture.open();
    let channel = save(
        &service,
        "claude",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    assert_eq!(
        service
            .applied(NativeRuntime::Claude)
            .unwrap()
            .released_channel_id,
        None
    );
    apply(&service, "first-apply", NativeRuntime::Claude, 0, &channel);
    let released = service
        .release("release", NativeRuntime::Claude, 1, true)
        .unwrap();
    let reopened = fixture.open();
    let view = reopened.applied(NativeRuntime::Claude).unwrap();
    assert_eq!(view.status, AppliedStatus::Released);
    assert_eq!(view.released_channel_id.as_deref(), Some("claude"));
    assert_eq!(
        reopened
            .release("release", NativeRuntime::Claude, 1, true)
            .unwrap(),
        released
    );
    assert_eq!(
        reopened
            .release("release-again", NativeRuntime::Claude, 2, true)
            .unwrap_err(),
        AgentConfigError::NotFound
    );
    assert_eq!(reopened.applied(NativeRuntime::Claude).unwrap(), view);
    apply(&reopened, "reapply", NativeRuntime::Claude, 2, &channel);
    let managed = reopened.applied(NativeRuntime::Claude).unwrap();
    assert_eq!(managed.channel_id.as_deref(), Some("claude"));
    assert_eq!(managed.released_channel_id, None);
    restore(&reopened, "restore", NativeRuntime::Claude, 3);
    let restored = reopened.applied(NativeRuntime::Claude).unwrap();
    assert_eq!(restored.status, AppliedStatus::Restored);
    assert_eq!(restored.channel_id, None);
    assert_eq!(restored.channel_version, None);
    assert_eq!(restored.released_channel_id, None);
}

#[test]
fn originally_missing_native_files_are_deleted_only_when_no_user_content_remains() {
    let fixture = Fixture::new();
    let service = fixture.open();
    let claude = save(
        &service,
        "claude",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    let codex = save(
        &service,
        "codex",
        ApiProtocol::OpenaiResponses,
        ApiAuthentication::Bearer,
        KEY_B,
    );
    let a = apply(&service, "new-claude", NativeRuntime::Claude, 0, &claude);
    assert_eq!(fixture.acl.calls(), (1, 1));
    let b = apply(&service, "new-codex", NativeRuntime::Codex, 0, &codex);
    assert_eq!(fixture.acl.calls(), (1, 2));
    restore(
        &service,
        "remove-new-claude",
        NativeRuntime::Claude,
        a.applied_version,
    );
    assert!(!fixture.paths.claude_settings.exists());
    let text = fs::read_to_string(&fixture.paths.codex_config).unwrap();
    fixture.write_codex(&format!(
        "{text}\n# user comment must survive\n[user]\nkeep = true\n"
    ));
    restore(
        &service,
        "keep-new-codex",
        NativeRuntime::Codex,
        b.applied_version,
    );
    let restored = fs::read_to_string(&fixture.paths.codex_config).unwrap();
    assert!(restored.contains("# user comment must survive"));
    assert_eq!(fixture.codex()["user"]["keep"].as_bool(), Some(true));
    assert!(fixture.codex().get("model_provider").is_none());
    assert!(fixture.codex().get("model").is_none());
    assert!(!restored.contains(KEY_B));
}

#[test]
fn codex_restore_returns_previous_provider_model_and_not_a_fictional_lab_channel() {
    let fixture = Fixture::new();
    fixture.write_codex("model = 'original-model'\nmodel_provider = 'original-provider'\n[model_providers.original-provider]\nbase_url = 'https://old.example/v1'\nwire_api = 'responses'\n");
    let service = fixture.open();
    let channel = save(
        &service,
        "a",
        ApiProtocol::OpenaiResponses,
        ApiAuthentication::Bearer,
        KEY_A,
    );
    let applied = apply(&service, "apply", NativeRuntime::Codex, 0, &channel);
    assert_eq!(fixture.acl.calls(), (1, 1));
    let restored = restore(
        &service,
        "restore",
        NativeRuntime::Codex,
        applied.applied_version,
    );
    assert_eq!(fixture.acl.calls(), (1, 2));
    let target = &restored.change.as_ref().unwrap().target;
    assert_eq!(target.provider.as_deref(), Some("original-provider"));
    assert_eq!(target.model.as_deref(), Some("original-model"));
    assert_eq!(
        fixture.codex()["model_provider"].as_str(),
        Some("original-provider")
    );
    assert!(fixture.codex()["model_providers"].get("prismlab").is_none());
    assert_eq!(
        service.applied(NativeRuntime::Codex).unwrap().channel_id,
        None
    );
    assert_redacted(&restored);
}

#[test]
fn unchanged_effective_fields_do_not_emit_a_restart_event_or_rewrite_target() {
    let fixture = Fixture::new();
    let service = fixture.open();
    let first_channel = save(
        &service,
        "a",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    let first = apply(
        &service,
        "apply-first",
        NativeRuntime::Claude,
        0,
        &first_channel,
    );
    assert_eq!(fixture.acl.calls(), (1, 1));
    let before = fixture.target_bytes(NativeRuntime::Claude);
    let second = apply(
        &service,
        "apply-same",
        NativeRuntime::Claude,
        first.applied_version,
        &first_channel,
    );
    assert_eq!(second.change, None);
    assert_eq!(fixture.target_bytes(NativeRuntime::Claude), before);
    assert_eq!(fixture.acl.calls(), (1, 1));
    let mut renamed = input(
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    renamed.key = SecretUpdate::Keep;
    renamed.name = "渠道元数据改名".into();
    let channel = service
        .put_channel("rename", "a", first_channel.version, renamed)
        .unwrap()
        .channel;
    let third = apply(
        &service,
        "apply-renamed",
        NativeRuntime::Claude,
        second.applied_version,
        &channel,
    );
    assert_eq!(third.change, None);
    assert_eq!(fixture.target_bytes(NativeRuntime::Claude), before);
    assert_eq!(fixture.acl.calls(), (1, 1));
}

#[test]
fn reopened_service_replays_native_receipts_without_requiring_an_in_memory_preview() {
    let fixture = Fixture::new();
    let service = fixture.open();
    let channel = save(
        &service,
        "a",
        ApiProtocol::OpenaiResponses,
        ApiAuthentication::Bearer,
        KEY_A,
    );
    let preview = apply_preview(&service, NativeRuntime::Codex, 0, &channel);
    let receipt = service
        .confirm("apply-once", &preview.preview_id, 0, true)
        .unwrap();
    assert_eq!(fixture.acl.calls(), (1, 1));
    let before = fixture.target_bytes(NativeRuntime::Codex);
    drop(service);
    let reopened = fixture.open();
    assert_eq!(fixture.acl.calls(), (2, 1));
    assert_eq!(
        reopened
            .confirm("apply-once", &preview.preview_id, 0, true)
            .unwrap(),
        receipt
    );
    assert_eq!(fixture.target_bytes(NativeRuntime::Codex), before);
    assert_eq!(
        reopened.applied(NativeRuntime::Codex).unwrap().version,
        receipt.applied_version
    );
    assert!(reopened.recover_pending().unwrap().is_none());
    assert_eq!(fixture.acl.calls(), (2, 1));
}

#[test]
fn saved_channel_versions_invalidate_previews_without_silently_adopting_new_keys() {
    let fixture = Fixture::new();
    let service = fixture.open();
    let first = save(
        &service,
        "a",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    let preview = apply_preview(&service, NativeRuntime::Claude, 0, &first);
    let second = service
        .put_channel(
            "change-key",
            "a",
            first.version,
            input(
                ApiProtocol::AnthropicMessages,
                ApiAuthentication::XApiKey,
                KEY_B,
            ),
        )
        .unwrap()
        .channel;
    assert_eq!(
        service
            .confirm("stale-channel", &preview.preview_id, 0, true)
            .unwrap_err(),
        AgentConfigError::VersionConflict
    );
    assert_eq!(fixture.target_bytes(NativeRuntime::Claude), None);
    let applied = apply(&service, "new-channel", NativeRuntime::Claude, 0, &second);
    assert_eq!(fixture.claude()["env"]["ANTHROPIC_API_KEY"], KEY_B);
    let mut third_input = input(
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    third_input.name = "仅保存，不重应用".into();
    service
        .put_channel("save-only", "a", second.version, third_input)
        .unwrap();
    assert_eq!(fixture.claude()["env"]["ANTHROPIC_API_KEY"], KEY_B);
    assert_eq!(
        service.applied(NativeRuntime::Claude).unwrap().version,
        applied.applied_version
    );
}

#[test]
fn damaged_native_files_are_not_treated_as_empty_or_overwritten() {
    let fixture = Fixture::new();
    let service = fixture.open();
    let channel = save(
        &service,
        "a",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    for text in [
        "{broken",
        "[]",
        "{\"env\":\"not-an-object\"}",
        "{\"env\":{\"x\":1,\"x\":2}}",
    ] {
        fixture.write_claude(text);
        assert_eq!(
            service
                .preview(NativePreviewRequest {
                    runtime: NativeRuntime::Claude,
                    expected_version: 0,
                    action: NativeConfigAction::Apply {
                        channel_id: channel.id.clone(),
                        channel_version: channel.version
                    },
                })
                .unwrap_err(),
            AgentConfigError::InvalidNativeConfiguration
        );
        assert_eq!(
            fs::read_to_string(&fixture.paths.claude_settings).unwrap(),
            text
        );
    }
}

#[test]
fn removing_a_managed_file_is_drift_not_permission_to_recreate_it() {
    let fixture = Fixture::new();
    let service = fixture.open();
    let channel = save(
        &service,
        "a",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    let first = apply(&service, "first", NativeRuntime::Claude, 0, &channel);
    fs::remove_file(&fixture.paths.claude_settings).unwrap();
    assert!(matches!(
        service.preview(NativePreviewRequest {
            runtime: NativeRuntime::Claude,
            expected_version: first.applied_version,
            action: NativeConfigAction::Restore,
        }),
        Err(AgentConfigError::ConfigDrift(_))
    ));
    assert!(!fixture.paths.claude_settings.exists());
}

#[test]
fn future_private_schema_and_corrupt_private_data_fail_closed() {
    for bytes in [
        br#"{"schema_version":999}"#.as_slice(),
        b"{broken-private-data".as_slice(),
    ] {
        let fixture = Fixture::new();
        // Establish that path validation and private storage work before
        // poisoning metadata; an unrelated initialization failure is not proof
        // that corrupt metadata was rejected.
        drop(fixture.open());
        let private_file = fixture.paths.private_root.join("channels.json");
        fs::write(&private_file, bytes).unwrap();
        let error = match fixture.try_open() {
            Ok(service) => service.channels().unwrap_err(),
            Err(error) => error,
        };
        assert!(matches!(
            error,
            AgentConfigError::UnsupportedSchema | AgentConfigError::StorageUnavailable
        ));
        assert_eq!(fs::read(&private_file).unwrap(), bytes);
        assert_eq!(fixture.target_bytes(NativeRuntime::Claude), None);
        assert_eq!(fixture.target_bytes(NativeRuntime::Codex), None);
    }
}

#[test]
fn codex_none_auth_is_explicit_and_never_writes_a_placeholder_token() {
    let fixture = Fixture::new();
    let service = fixture.open();
    let mut no_auth = input(ApiProtocol::OpenaiResponses, ApiAuthentication::None, KEY_A);
    no_auth.key = SecretUpdate::Clear;
    no_auth.allow_loopback_http = true;
    no_auth.base_url = "http://[::1]:38111/v1".into();
    let channel = service
        .put_channel("no-auth", "local", 0, no_auth)
        .unwrap()
        .channel;
    apply(&service, "apply-local", NativeRuntime::Codex, 0, &channel);
    let config = fixture.codex();
    let provider = &config["model_providers"]["prismlab"];
    assert_eq!(provider["requires_openai_auth"].as_bool(), Some(false));
    assert!(provider.get("experimental_bearer_token").is_none());
    assert!(provider.get("env_key").is_none());
}

#[test]
fn wrong_type_claude_model_cannot_reflect_nested_credentials_into_a_preview() {
    let fixture = Fixture::new();
    let service = fixture.open();
    let channel = save(
        &service,
        "a",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    for model in [json!({"private_key":KEY_A}), json!([KEY_B])] {
        fixture.write_claude(&serde_json::to_string(&json!({"model":model})).unwrap());
        let before = fixture.target_bytes(NativeRuntime::Claude);
        let error = service
            .preview(NativePreviewRequest {
                runtime: NativeRuntime::Claude,
                expected_version: 0,
                action: NativeConfigAction::Apply {
                    channel_id: channel.id.clone(),
                    channel_version: channel.version,
                },
            })
            .unwrap_err();
        assert_eq!(error, AgentConfigError::InvalidNativeConfiguration);
        for key in [KEY_A, KEY_B] {
            assert!(!format!("{error:?}").contains(key));
            assert!(!error.to_string().contains(key));
        }
        assert_eq!(fixture.target_bytes(NativeRuntime::Claude), before);
    }
}

#[test]
fn wrong_type_managed_codex_auth_flag_is_blocked_without_disclosing_its_contents() {
    let fixture = Fixture::new();
    let service = fixture.open();
    let channel = save(
        &service,
        "a",
        ApiProtocol::OpenaiResponses,
        ApiAuthentication::Bearer,
        KEY_A,
    );
    let first = apply(&service, "apply", NativeRuntime::Codex, 0, &channel);
    let original = fixture.codex();
    let mut nested = toml::map::Map::new();
    nested.insert("private_key".into(), toml::Value::String(KEY_B.into()));
    for wrong_type in [
        toml::Value::String(KEY_B.into()),
        toml::Value::Table(nested),
    ] {
        let mut corrupt = original.clone();
        corrupt["model_providers"]["prismlab"]["requires_openai_auth"] = wrong_type;
        fixture.write_codex(&toml::to_string(&corrupt).unwrap());
        let before = fixture.target_bytes(NativeRuntime::Codex);
        let error = service
            .preview(NativePreviewRequest {
                runtime: NativeRuntime::Codex,
                expected_version: first.applied_version,
                action: NativeConfigAction::Apply {
                    channel_id: channel.id.clone(),
                    channel_version: channel.version,
                },
            })
            .unwrap_err();
        assert!(matches!(
            error,
            AgentConfigError::ConfigDrift(_) | AgentConfigError::InvalidNativeConfiguration
        ));
        for key in [KEY_A, KEY_B] {
            assert!(!format!("{error:?}").contains(key));
            assert!(!error.to_string().contains(key));
        }
        assert_eq!(fixture.target_bytes(NativeRuntime::Codex), before);
    }
}

#[test]
fn private_acl_initialization_failure_does_not_publish_configuration() {
    let fixture = Fixture::new();
    fixture.write_claude("{\"model\":\"unchanged-native-model\"}\n");
    let before = fixture.target_bytes(NativeRuntime::Claude);
    fixture.acl.fail_directory.store(true, Ordering::SeqCst);

    assert_eq!(
        fixture.try_open().unwrap_err(),
        AgentConfigError::StorageUnavailable
    );
    assert_eq!(fixture.acl.calls(), (1, 0));
    assert_eq!(fixture.target_bytes(NativeRuntime::Claude), before);
    assert_eq!(fixture.target_bytes(NativeRuntime::Codex), None);
    for name in ["channels.json", "applied.json"] {
        assert!(!fixture.paths.private_root.join(name).exists());
    }
}

#[test]
fn native_acl_copy_failure_keeps_target_and_recovery_never_replays_the_write() {
    for target_exists in [false, true] {
        let fixture = Fixture::new();
        if target_exists {
            fixture.write_claude("{\"model\":\"original-native-model\"}\n");
        }
        let before = fixture.target_bytes(NativeRuntime::Claude);
        let service = fixture.open();
        let channel = save(
            &service,
            "a",
            ApiProtocol::AnthropicMessages,
            ApiAuthentication::XApiKey,
            KEY_A,
        );
        let preview = apply_preview(&service, NativeRuntime::Claude, 0, &channel);
        assert_eq!(fixture.acl.calls(), (1, 0));
        fixture.acl.fail_copy.store(true, Ordering::SeqCst);

        assert_eq!(
            service
                .confirm("failed-copy", &preview.preview_id, 0, true)
                .unwrap_err(),
            AgentConfigError::StorageUnavailable
        );
        assert_eq!(fixture.acl.calls(), (1, 1));
        assert_eq!(fixture.target_bytes(NativeRuntime::Claude), before);
        assert!(
            !service
                .applied(NativeRuntime::Claude)
                .unwrap()
                .pending_write
        );

        // Failed confirmation already reconciled the journal. Repeating
        // recovery with the failing backend armed must not retry its ACL/write.
        assert_eq!(service.recover_pending().unwrap(), None);
        assert_eq!(fixture.acl.calls(), (1, 1));
        assert_eq!(fixture.target_bytes(NativeRuntime::Claude), before);
        let state = service.applied(NativeRuntime::Claude).unwrap();
        assert_eq!(state.status, AppliedStatus::Unmanaged);
        assert_eq!(state.version, 0);
        assert!(!state.pending_write);

        fixture.acl.fail_copy.store(false, Ordering::SeqCst);
        apply(
            &service,
            "fresh-confirmation",
            NativeRuntime::Claude,
            0,
            &channel,
        );
        assert_eq!(fixture.acl.calls(), (1, 2));
        assert_eq!(fixture.claude()["env"]["ANTHROPIC_API_KEY"], KEY_A);
    }
}

#[test]
fn native_reliability_reopen_after_acl_failure_allows_a_fresh_preview() {
    for target_exists in [false, true] {
        let fixture = Fixture::new();
        if target_exists {
            fixture.write_claude("{\"model\":\"original\"}\n");
        }
        let before = fixture.target_bytes(NativeRuntime::Claude);
        let service = fixture.open();
        let channel = save(
            &service,
            "a",
            ApiProtocol::AnthropicMessages,
            ApiAuthentication::XApiKey,
            KEY_A,
        );
        let preview = apply_preview(&service, NativeRuntime::Claude, 0, &channel);
        fixture.acl.fail_copy.store(true, Ordering::SeqCst);
        assert_eq!(
            service
                .confirm("failed", &preview.preview_id, 0, true)
                .unwrap_err(),
            AgentConfigError::StorageUnavailable
        );
        // Same-process retry also needs a new preview, not a native replay.
        let fresh_in_process = apply_preview(&service, NativeRuntime::Claude, 0, &channel);
        assert_ne!(fresh_in_process.preview_id, preview.preview_id);
        assert_eq!(fixture.acl.calls(), (1, 1));
        fixture.acl.fail_copy.store(false, Ordering::SeqCst);
        drop(service);
        let reopened = fixture.open();
        let fresh = apply_preview(&reopened, NativeRuntime::Claude, 0, &channel);
        assert_ne!(fresh.preview_id, preview.preview_id);
        assert_eq!(fixture.target_bytes(NativeRuntime::Claude), before);
        assert_eq!(fixture.acl.calls(), (2, 1));
        assert_eq!(
            reopened
                .confirm("failed", &preview.preview_id, 0, true)
                .unwrap_err(),
            AgentConfigError::PreviewExpired
        );
    }
}

#[test]
fn native_reliability_acl_phase_edits_are_not_overwritten() {
    acl_phase_edit("apply-existing");
}

#[test]
fn native_reliability_acl_phase_creation_is_not_overwritten() {
    acl_phase_edit("apply-absent");
}

#[test]
fn native_reliability_acl_phase_restore_preserves_user_edit() {
    acl_phase_edit("restore");
}

#[test]
fn native_reliability_wrong_parent_drift_keeps_management_readable() {
    acl_phase_edit("wrong-parent");
}

fn acl_phase_edit(action: &str) {
    let fixture = Fixture::new();
    if action != "apply-absent" {
        fixture.write_claude("{\"model\":\"original\",\"unowned\":true}\n");
    }
    let service = fixture.open();
    let channel = save(
        &service,
        "a",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    let (version, preview) = if action == "restore" {
        let applied = apply(&service, "initial", NativeRuntime::Claude, 0, &channel);
        (
            applied.applied_version,
            service
                .preview(NativePreviewRequest {
                    runtime: NativeRuntime::Claude,
                    expected_version: applied.applied_version,
                    action: NativeConfigAction::Restore,
                })
                .unwrap(),
        )
    } else {
        (
            0,
            apply_preview(&service, NativeRuntime::Claude, 0, &channel),
        )
    };
    let external = if action == "wrong-parent" {
        b"{\"model\":\"original\",\"env\":\"external-scalar\"}\n".as_slice()
    } else {
        b"{\"model\":\"user-edited-during-acl\",\"user\":true}\n".as_slice()
    };
    *fixture.acl.edit_during_copy.lock().unwrap() =
        Some((fixture.paths.claude_settings.clone(), external.to_vec()));
    let result = service.confirm("racing-write", &preview.preview_id, version, true);
    assert_eq!(
        fixture.target_bytes(NativeRuntime::Claude).as_deref(),
        Some(external),
        "{action}: user bytes must survive"
    );
    assert_eq!(
        result.unwrap_err(),
        AgentConfigError::PreviewStale,
        "{action}"
    );
    assert!(
        fs::read_dir(fixture.paths.claude_settings.parent().unwrap())
            .unwrap()
            .all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".prismlab-config-"))
    );
    drop(service);
    let reopened = fixture.open();
    assert_eq!(reopened.channels().unwrap().len(), 1);
    assert!(matches!(
        reopened.preview(NativePreviewRequest {
            runtime: NativeRuntime::Claude,
            expected_version: version,
            action: NativeConfigAction::Apply {
                channel_id: channel.id,
                channel_version: channel.version
            },
        }),
        Err(AgentConfigError::ConfigDrift(_))
    ));
    assert_eq!(
        fixture.target_bytes(NativeRuntime::Claude).as_deref(),
        Some(external)
    );
}

#[cfg(windows)]
#[test]
fn native_reliability_reopen_finishes_original_receipt_without_repeating_native_write() {
    finish_failure_recovery(true);
}

#[cfg(windows)]
#[test]
fn native_reliability_same_process_retry_reads_the_persisted_pending_receipt() {
    finish_failure_recovery(false);
}

#[cfg(windows)]
fn finish_failure_recovery(reopen: bool) {
    let fixture = Fixture::new();
    fixture.write_claude("{}\n");
    let service = fixture.open();
    let channel = save(
        &service,
        "a",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    let preview = apply_preview(&service, NativeRuntime::Claude, 0, &channel);
    let journal = fixture.paths.private_root.join("applied.json");
    *fixture.acl.journal_to_hold.lock().unwrap() = Some(journal.clone());
    assert_eq!(
        service
            .confirm("finish-failed", &preview.preview_id, 0, true)
            .unwrap_err(),
        AgentConfigError::StorageUnavailable
    );
    assert_eq!(fixture.claude()["env"]["ANTHROPIC_API_KEY"], KEY_A);
    let pending: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
    let expected: NativeWriteReceipt =
        serde_json::from_value(pending["pending"]["command"]["receipt"].clone()).unwrap();
    let bytes = fixture.target_bytes(NativeRuntime::Claude);
    fixture.acl.held_journal.lock().unwrap().take();
    fixture.acl.fail_copy.store(true, Ordering::SeqCst);
    let reopened = if reopen {
        drop(service);
        fixture.open()
    } else {
        service
    };
    let opens = 1 + usize::from(reopen);
    assert_eq!(
        reopened
            .confirm("finish-failed", &preview.preview_id, 0, true)
            .unwrap(),
        expected
    );
    assert_eq!(fixture.target_bytes(NativeRuntime::Claude), bytes);
    assert_eq!(fixture.acl.calls(), (opens, 1));
    assert!(
        !reopened
            .applied(NativeRuntime::Claude)
            .unwrap()
            .pending_write
    );
    assert_eq!(
        reopened.pending_notifications().unwrap().as_slice(),
        std::slice::from_ref(&expected)
    );
    drop(reopened);
    let reopened = fixture.open();
    assert_eq!(
        reopened.pending_notifications().unwrap().as_slice(),
        std::slice::from_ref(&expected)
    );
    reopened.acknowledge_notification("finish-failed").unwrap();
    reopened.acknowledge_notification("finish-failed").unwrap();
    assert!(reopened.pending_notifications().unwrap().is_empty());
    assert_eq!(
        reopened
            .confirm("finish-failed", &preview.preview_id, 0, true)
            .unwrap(),
        expected
    );
    assert_eq!(fixture.target_bytes(NativeRuntime::Claude), bytes);
    assert_eq!(fixture.acl.calls(), (opens + 1, 1));
}

/// CONFIG DESIGN §6.2: a launch observation attributes a channel only while
/// the native file carries it without drift at its saved version, and the
/// facts carry the endpoint host but never its URL or the key.
#[test]
fn applied_channel_attributes_only_an_undrifted_saved_channel_without_secrets() {
    let fixture = Fixture::new();
    let service = fixture.open();
    assert_eq!(
        service.applied_channel(NativeRuntime::Codex).unwrap(),
        AppliedChannelState::Unmanaged
    );
    let first = save(
        &service,
        "research",
        ApiProtocol::OpenaiResponses,
        ApiAuthentication::Bearer,
        KEY_A,
    );
    apply(&service, "apply-codex", NativeRuntime::Codex, 0, &first);
    let AppliedChannelState::Active(facts) = service.applied_channel(NativeRuntime::Codex).unwrap()
    else {
        panic!("an applied channel without drift is attributed");
    };
    assert_eq!(
        (facts.channel_id.as_str(), facts.channel_version),
        ("research", 1)
    );
    assert_eq!(facts.name, "合成研究渠道");
    assert_eq!(facts.provider_label, "合成提供方");
    assert_eq!(facts.protocol, ApiProtocol::OpenaiResponses);
    assert_eq!(facts.base_host.as_deref(), Some("provider.example"));
    assert_eq!(facts.model.as_deref(), Some("model-a"));
    assert_eq!(facts.model_provider.as_deref(), Some("prismlab"));
    assert_eq!(
        facts.target_path,
        fs::canonicalize(&fixture.paths.codex_config).unwrap()
    );
    let debug = format!("{facts:?}");
    for absent in [KEY_A, "https://", "/api"] {
        assert!(!debug.contains(absent), "{absent} in launch facts");
    }
    // Saving a new channel version without re-applying is not the file's channel.
    let mut changed = input(
        ApiProtocol::OpenaiResponses,
        ApiAuthentication::Bearer,
        KEY_B,
    );
    changed.base_url = "https://second.example/v1".into();
    let second = service
        .put_channel("save-second", "research", 1, changed)
        .unwrap()
        .channel;
    assert_eq!(
        service.applied_channel(NativeRuntime::Codex).unwrap(),
        AppliedChannelState::ChannelChanged
    );
    apply(&service, "apply-second", NativeRuntime::Codex, 1, &second);
    let AppliedChannelState::Active(facts) = service.applied_channel(NativeRuntime::Codex).unwrap()
    else {
        panic!("re-applied channel is attributed again");
    };
    assert_eq!(facts.channel_version, 2);
    assert_eq!(facts.base_host.as_deref(), Some("second.example"));
    // An owned leaf edited outside Lab, then a file that no longer parses.
    let text = fs::read_to_string(&fixture.paths.codex_config).unwrap();
    fixture.write_codex(&text.replace("second.example", "elsewhere.example"));
    assert_eq!(
        service.applied_channel(NativeRuntime::Codex).unwrap(),
        AppliedChannelState::Drifted
    );
    fixture.write_codex("model = [unterminated");
    assert_eq!(
        service.applied_channel(NativeRuntime::Codex).unwrap(),
        AppliedChannelState::Drifted
    );
    fs::remove_file(&fixture.paths.codex_config).unwrap();
    assert_eq!(
        service.applied_channel(NativeRuntime::Codex).unwrap(),
        AppliedChannelState::Drifted,
        "a deleted target is drift"
    );
    // Claude: no provider table; a restore leaves the file unmanaged again.
    let claude = save(
        &service,
        "messages",
        ApiProtocol::AnthropicMessages,
        ApiAuthentication::XApiKey,
        KEY_A,
    );
    apply(&service, "apply-claude", NativeRuntime::Claude, 0, &claude);
    let AppliedChannelState::Active(facts) =
        service.applied_channel(NativeRuntime::Claude).unwrap()
    else {
        panic!("applied Claude channel is attributed");
    };
    assert_eq!(facts.protocol, ApiProtocol::AnthropicMessages);
    assert_eq!(facts.model_provider, None);
    assert_eq!(
        facts.target_path,
        fs::canonicalize(&fixture.paths.claude_settings).unwrap()
    );
    restore(&service, "restore-claude", NativeRuntime::Claude, 1);
    assert_eq!(
        service.applied_channel(NativeRuntime::Claude).unwrap(),
        AppliedChannelState::Unmanaged
    );
}
