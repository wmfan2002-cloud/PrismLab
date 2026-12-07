use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use prismlab_host::{
    CLAUDE_AUTOMATIC_BYPASS, CODEX_AUTOMATIC_BYPASS, NativeBridgeConfig, NativeControlMode,
    NativeLaunchRequest, NativeProfileConsent, NativeProfileError, NativeProfileFileCategory,
    NativeProfileRequest, NativeProfileSelection, NativeProfileSource, NativeRuntime,
    NativeSessionMode, prepare_native_profile, preview_native_profile, resolve_native_executable,
    suggested_native_source,
};
use serde_json::{Value, json};

static NEXT: AtomicU64 = AtomicU64::new(0);
const CLAUDE_SESSION: &str = "b9679e3d-9f6a-4162-9947-000000000001";

fn synthetic_pe() -> Vec<u8> {
    let mut bytes = vec![0u8; 90];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
    bytes[64..68].copy_from_slice(b"PE\0\0");
    bytes[70..72].copy_from_slice(&1u16.to_le_bytes());
    bytes[84..86].copy_from_slice(&2u16.to_le_bytes());
    bytes[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
    bytes
}

fn write_synthetic_executable(path: &Path) {
    if cfg!(windows) {
        fs::write(path, synthetic_pe()).unwrap();
    } else {
        fs::write(path, b"synthetic executable; never launched").unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

struct Fixture {
    root: PathBuf,
    source: PathBuf,
    workspace: PathBuf,
    private: PathBuf,
    executable: PathBuf,
    bridge: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "prismlab-native-profile-{}-{time}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let source = root.join("native-source");
        let workspace = root.join("workspace");
        for path in [&source, &workspace] {
            fs::create_dir(path).unwrap();
        }
        let executable = root.join("agent.exe");
        let bridge = root.join("prismlab-bridge.exe");
        for path in [&executable, &bridge] {
            write_synthetic_executable(path);
        }
        Self {
            private: root.join("private").join("profile"),
            root,
            source,
            workspace,
            executable,
            bridge,
        }
    }

    fn request(&self, runtime: NativeRuntime) -> NativeProfileRequest {
        NativeProfileRequest {
            selection: NativeProfileSelection {
                runtime,
                source: NativeProfileSource::CopyLocal {
                    source_root: self.source.clone(),
                    global_config_file: None,
                    include_tools: true,
                    copy_file_credentials: false,
                },
            },
            workspace: self.workspace.clone(),
            private_native_root: self.private.clone(),
            direct_root: None,
            executable: self.executable.clone(),
            node_executable: None,
            runtime_version: None,
        }
    }

    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
        let path = self.source.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn launch(&self, runtime: NativeRuntime) -> NativeLaunchRequest {
        NativeLaunchRequest {
            reasoning_effort: None,
            reasoning_native_reset: false,
            bridge: NativeBridgeConfig {
                executable: self.bridge.clone(),
                url: "http://127.0.0.1:3847/api/bridge/v1".into(),
                token: "synthetic-private-bridge-secret".into(),
            },
            session: NativeSessionMode::Create {
                native_session: (runtime == NativeRuntime::Claude).then(|| CLAUDE_SESSION.into()),
            },
            model: None,
            control: NativeControlMode::Automatic,
            restricted_builtin_tools: None,
            lab_session: None,
            model_provider: None,
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Delete only this fixture's own verified temporary child, never a
        // source path or a directory derived from the tested configuration.
        if let (Ok(root), Ok(parent)) = (
            fs::canonicalize(&self.root),
            fs::canonicalize(std::env::temp_dir()),
        ) && root.parent() == Some(parent.as_path())
            && root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("prismlab-native-profile-")
        {
            let _ = fs::remove_dir_all(root);
        }
    }
}

fn consent(credentials: bool) -> NativeProfileConsent {
    NativeProfileConsent {
        copy_configuration: true,
        copy_file_credentials: credentials,
    }
}

fn enable_credentials(request: &mut NativeProfileRequest) {
    if let NativeProfileSource::CopyLocal {
        copy_file_credentials,
        ..
    } = &mut request.selection.source
    {
        *copy_file_credentials = true;
    }
}

fn json_file(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn reasoning_launch_overrides_are_per_process_and_leave_native_configuration_unchanged() {
    for runtime in [NativeRuntime::Codex, NativeRuntime::Claude] {
        let fixture = Fixture::new();
        let (file, original) = match runtime {
            NativeRuntime::Codex => (
                "config.toml",
                "model = 'native-model'\nmodel_reasoning_effort = 'medium'\n",
            ),
            NativeRuntime::Claude => (
                "settings.json",
                r#"{"model":"native-model","effortLevel":"medium","modelSettings":{"native-model":{"effortLevel":"low"}}}"#,
            ),
        };
        fixture.write(file, original);
        let profile = prepare_native_profile(&fixture.request(runtime), &consent(false)).unwrap();
        let private_before = fs::read(fixture.private.join(file)).unwrap();
        let mut request = fixture.launch(runtime);
        request.model = Some("selected-model".into());
        for resumed in [false, true] {
            if resumed {
                request.session = NativeSessionMode::Resume {
                    native_session: if runtime == NativeRuntime::Claude {
                        CLAUDE_SESSION.into()
                    } else {
                        "registered-codex-thread".into()
                    },
                };
            }
            request.reasoning_effort = Some("high".into());
            let explicit = profile.launch_parts(&request).unwrap();
            match runtime {
                NativeRuntime::Codex => {
                    assert_eq!(explicit.codex_thread_options["effort"], "high");
                    assert!(
                        !explicit
                            .codex_thread_options
                            .contains_key("_prismlabReasoningReset")
                    );
                    assert!(!explicit.args.iter().any(|arg| arg == "--effort"));
                }
                NativeRuntime::Claude => {
                    assert!(
                        explicit
                            .args
                            .windows(2)
                            .any(|args| args[0] == "--effort" && args[1] == "high")
                    );
                    assert!(
                        explicit
                            .args
                            .windows(2)
                            .any(|args| args[0] == "--model" && args[1] == "selected-model")
                    );
                    assert_eq!(
                        explicit
                            .args
                            .iter()
                            .filter(|arg| *arg == "--effort")
                            .count(),
                        1
                    );
                }
            }
            request.reasoning_effort = None;
            let inherited = profile.launch_parts(&request).unwrap();
            assert!(!inherited.codex_thread_options.contains_key("effort"));
            assert!(
                !inherited
                    .codex_thread_options
                    .contains_key("_prismlabReasoningReset")
            );
            assert!(!inherited.args.iter().any(|arg| arg == "--effort"));
            assert_eq!(
                fs::read(fixture.source.join(file)).unwrap(),
                original.as_bytes()
            );
            assert_eq!(
                fs::read(fixture.private.join(file)).unwrap(),
                private_before
            );
        }
        if runtime == NativeRuntime::Codex {
            request.reasoning_native_reset = true;
            let reset = profile.launch_parts(&request).unwrap();
            assert_eq!(reset.codex_thread_options["_prismlabReasoningReset"], true);
            assert!(!reset.codex_thread_options.contains_key("effort"));
            assert_eq!(
                fs::read(fixture.private.join(file)).unwrap(),
                private_before
            );
        }
        request.reasoning_effort = Some(if runtime == NativeRuntime::Codex {
            "bad\nvalue".into()
        } else {
            "unsupported".into()
        });
        assert_eq!(
            profile.launch_parts(&request).unwrap_err(),
            NativeProfileError::InvalidModel
        );
    }
}

#[test]
fn reasoning_claude_restricted_launch_keeps_auth_and_original_effort_settings() {
    let fixture = Fixture::new();
    let original = json!({"model":"configured-model","effortLevel":"low",
        "modelSettings":{"configured-model":{"effortLevel":"medium","maxEffortLevel":"high"}},
        "env":{"ANTHROPIC_API_KEY":"synthetic-reasoning-auth","ANTHROPIC_BASE_URL":"https://synthetic.invalid"}});
    fixture.write("settings.json", serde_json::to_vec(&original).unwrap());
    let mut prepare = fixture.request(NativeRuntime::Claude);
    prepare.runtime_version = Some("2.1.296 (Claude Code)".into());
    let profile = prepare_native_profile(&prepare, &consent(false)).unwrap();
    let mut request = fixture.launch(NativeRuntime::Claude);
    for control in [NativeControlMode::Fine, NativeControlMode::SummaryOnly] {
        request.control = control;
        request.reasoning_effort = Some("high".into());
        let explicit = profile.launch_parts(&request).unwrap();
        assert!(
            explicit
                .args
                .windows(2)
                .any(|args| args[0] == "--effort" && args[1] == "high")
        );
        assert!(!explicit.args.iter().any(|arg| arg == "--bare"));
        assert!(
            explicit
                .env
                .iter()
                .any(|(name, _)| name == "CLAUDE_CONFIG_DIR")
        );
        if control == NativeControlMode::SummaryOnly {
            assert_eq!(
                json_file(explicit.control_config_file.as_ref().unwrap()),
                json!({"disableAllHooks": true})
            );
        } else {
            assert!(explicit.control_config_file.is_none());
            assert!(!explicit.args.iter().any(|arg| arg == "--settings"));
        }
        request.reasoning_effort = None;
        let inherited = profile.launch_parts(&request).unwrap();
        assert!(!inherited.args.iter().any(|arg| arg == "--effort"));
        if control == NativeControlMode::SummaryOnly {
            assert_eq!(
                json_file(inherited.control_config_file.as_ref().unwrap()),
                json!({"disableAllHooks": true})
            );
        } else {
            assert!(inherited.control_config_file.is_none());
        }
        assert_eq!(json_file(&fixture.private.join("settings.json")), original);
        assert_eq!(json_file(&fixture.source.join("settings.json")), original);
    }
}

#[test]
fn automatic_launch_tool_projection_describes_configuration_not_loading() {
    for runtime in [NativeRuntime::Codex, NativeRuntime::Claude] {
        let fixture = Fixture::new();
        let profile = prepare_native_profile(&fixture.request(runtime), &consent(false)).unwrap();
        let parts = profile.launch_parts(&fixture.launch(runtime)).unwrap();
        assert_eq!(
            parts.tool_projection,
            prismlab_host::LaunchToolProjection {
                lab_bridge: Some(prismlab_host::LabBridgeProjection::Configured),
                external_mcp: Some(prismlab_host::NativeToolProjection::Inherited),
                skills: Some(prismlab_host::NativeToolProjection::Inherited),
            }
        );
        let serialized = serde_json::to_string(&parts.tool_projection).unwrap();
        assert!(!serialized.contains("synthetic-private-bridge-secret"));
        assert!(!serialized.contains("ready"));
    }
}
fn toml_file(path: &Path) -> toml::Value {
    toml::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn preview_is_an_explicit_inventory_not_a_configuration_or_login_read() {
    let fixture = Fixture::new();
    fixture.write(
        "settings.json",
        "not JSON and contains synthetic-private-secret",
    );
    let mut request = fixture.request(NativeRuntime::Claude);
    enable_credentials(&mut request);
    let preview = preview_native_profile(&request).unwrap();
    assert!(
        preview
            .files
            .iter()
            .any(|file| file.relative_path == Path::new("settings.json"))
    );
    assert!(
        preview
            .files
            .iter()
            .any(|file| file.category == NativeProfileFileCategory::FileCredentials)
    );
    assert!(
        !serde_json::to_string(&preview)
            .unwrap()
            .contains("synthetic-private-secret")
    );
    assert!(!fixture.private.exists());
    assert!(preview.capabilities.fine);
    assert!(preview.capabilities.summary_only);
    assert!(preview.capabilities.reason.contains("默认审批"));
    assert!(preview.capabilities.reason.contains("原生免审批"));
    assert!(preview.capabilities.automatic);
    // Preview remains available when a source has not been created yet.
    if let NativeProfileSource::CopyLocal { source_root, .. } = &mut request.selection.source {
        *source_root = fixture.root.join("missing-native-home");
    }
    assert!(preview_native_profile(&request).is_ok());
}

#[test]
fn noncopy_previews_only_describe_the_selected_source_and_login_location() {
    let fixture = Fixture::new();
    for runtime in [NativeRuntime::Codex, NativeRuntime::Claude] {
        let mut request = fixture.request(runtime);
        for source in [
            NativeProfileSource::EnvironmentOnly,
            NativeProfileSource::PrivateLogin,
        ] {
            request.selection.source = source;
            let preview = preview_native_profile(&request).unwrap();
            let notes = preview.notes.join("\n");
            assert!(preview.files.is_empty());
            assert!(preview.source_root.is_none());
            assert!(notes.contains("所示 Lab 私有目录"));
            assert!(notes.contains("官方登录"));
            for irrelevant in [
                "确认复制",
                "内嵌密钥",
                "相对文件引用",
                "settings.json",
                "primaryApiKey",
                "CODEX_HOME",
                "--settings",
                "单独同意",
            ] {
                assert!(!notes.contains(irrelevant), "{runtime:?}: {irrelevant}");
            }
            match request.selection.source {
                NativeProfileSource::EnvironmentOnly => {
                    assert_eq!(preview.notes.len(), 2);
                    assert!(notes.contains("环境和项目/组织级配置"));
                    assert!(notes.contains("不复制个人配置或认证文件"));
                }
                NativeProfileSource::PrivateLogin => {
                    assert_eq!(preview.notes.len(), 1);
                    assert!(!notes.contains("复制"));
                    assert!(!notes.contains("环境"));
                }
                _ => unreachable!(),
            }
        }
    }
    assert!(!fixture.private.exists());
}

#[test]
fn copy_preview_keeps_sensitive_configuration_and_selected_credential_conditions() {
    let fixture = Fixture::new();
    for runtime in [NativeRuntime::Codex, NativeRuntime::Claude] {
        let mut request = fixture.request(runtime);
        let without_credentials = preview_native_profile(&request).unwrap();
        let notes = without_credentials.notes.join("\n");
        for condition in [
            "内嵌密钥",
            "MCP 环境变量",
            "认证辅助命令",
            "确认复制",
            "相对文件引用",
            "外部引用",
            "不复制专用认证文件",
        ] {
            assert!(notes.contains(condition), "{runtime:?}: {condition}");
        }
        assert!(!notes.contains("文件认证需要单独同意"));
        assert!(!notes.contains("未选择个人工具资产"));
        enable_credentials(&mut request);
        if let NativeProfileSource::CopyLocal { include_tools, .. } = &mut request.selection.source
        {
            *include_tools = false;
        }
        let with_credentials = preview_native_profile(&request).unwrap();
        let notes = with_credentials.notes.join("\n");
        assert!(notes.contains("文件认证需要单独同意"));
        assert!(notes.contains("系统钥匙串不迁移"));
        assert!(notes.contains("启动后再确认登录是否有效"));
        assert!(notes.contains("未选择个人工具资产"));
        assert!(!notes.contains("不复制专用认证文件"));
        assert!(!notes.contains("settings.json"));
        assert!(!notes.contains("primaryApiKey"));
        if runtime == NativeRuntime::Codex {
            assert!(notes.contains("复制后使用私有认证文件"));
        }
    }
}

#[test]
fn each_copy_requires_its_own_consent_before_any_source_read_or_destination_creation() {
    let fixture = Fixture::new();
    fixture.write("config.toml", "invalid config = [");
    let mut request = fixture.request(NativeRuntime::Codex);
    enable_credentials(&mut request);
    assert_eq!(
        prepare_native_profile(&request, &NativeProfileConsent::default()).unwrap_err(),
        NativeProfileError::ConfigurationConsentRequired
    );
    assert_eq!(
        prepare_native_profile(&request, &consent(false)).unwrap_err(),
        NativeProfileError::CredentialConsentRequired
    );
    assert!(!fixture.private.exists());
    assert_eq!(
        prepare_native_profile(&request, &consent(true)).unwrap_err(),
        NativeProfileError::InvalidConfiguration
    );
    assert!(!fixture.private.join("auth.json").exists());
}

#[test]
fn codex_configuration_preserves_model_tools_relative_references_and_explicit_file_auth() {
    let fixture = Fixture::new();
    let original = r#"
model = "chosen-model"
model_provider = "chosen-provider"
cli_auth_credentials_store = "keyring"
model_instructions_file = "instructions/standing.md"
model_catalog_json = "~/models.json"
js_repl_node_module_dirs = ["modules"]
sqlite_home = "old-sqlite"
log_dir = "old-log"
[profiles.research]
experimental_compact_prompt_file = "prompts/compact.md"
[agents.reviewer]
config_file = "agents/reviewer.toml"
[sandbox_workspace_write]
writable_roots = ["output"]
[mcp_servers.reference]
command = "node"
args = ["./tools/server.js"]
[mcp_servers.reference.env]
API_KEY = "synthetic-inline-key"
[projects."old-project"]
trust_level = "trusted"
[otel.exporter.otlp-http.tls]
ca-certificate = "certs/ca.pem"
"#;
    fixture.write("config.toml", original);
    fixture.write("auth.json", b"synthetic opaque authentication bytes");
    fixture.write("AGENTS.md", "standing instruction");
    fixture.write("skills/example/SKILL.md", "a selected skill");
    fixture.write("rules/default.rules", "a selected rule");
    fixture.write("sessions/external.jsonl", "external chat must not copy");
    fixture.write("history.jsonl", "external prompt history");
    fixture.write("projects/other/state.json", "external project");
    let mut request = fixture.request(NativeRuntime::Codex);
    enable_credentials(&mut request);
    let profile = prepare_native_profile(&request, &consent(true)).unwrap();
    let copied = toml_file(&fixture.private.join("config.toml"));
    let source = fs::canonicalize(&fixture.source).unwrap();
    assert_eq!(copied["model"].as_str(), Some("chosen-model"));
    assert_eq!(copied["cli_auth_credentials_store"].as_str(), Some("file"));
    assert_eq!(
        Path::new(copied["model_instructions_file"].as_str().unwrap()),
        source.join("instructions/standing.md")
    );
    assert_eq!(copied["model_catalog_json"].as_str(), Some("~/models.json"));
    assert_eq!(
        Path::new(
            copied["profiles"]["research"]["experimental_compact_prompt_file"]
                .as_str()
                .unwrap()
        ),
        source.join("prompts/compact.md")
    );
    assert_eq!(
        Path::new(
            copied["agents"]["reviewer"]["config_file"]
                .as_str()
                .unwrap()
        ),
        source.join("agents/reviewer.toml")
    );
    assert_eq!(
        copied["mcp_servers"]["reference"]["args"][0].as_str(),
        Some("./tools/server.js")
    );
    assert!(copied.get("projects").is_none());
    assert_eq!(
        fs::read_to_string(fixture.source.join("config.toml")).unwrap(),
        original
    );
    assert!(fixture.private.join("skills/example/SKILL.md").exists());
    assert!(!fixture.private.join("sessions").exists());
    assert!(!fixture.private.join("history.jsonl").exists());
    assert!(!fixture.private.join("projects").exists());
    assert_eq!(
        fs::read(fixture.private.join("auth.json")).unwrap(),
        b"synthetic opaque authentication bytes"
    );
    assert!(!format!("{profile:?}").contains("synthetic-inline-key"));
}

#[test]
fn claude_selected_global_fields_do_not_import_project_trust_or_external_sessions() {
    let fixture = Fixture::new();
    let settings = json!({"model":"chosen-model", "env":{"ANTHROPIC_API_KEY":"synthetic-config-key"}, "apiKeyHelper":"node ./approved-helper.js", "permissions":{"allow":["Read"]}});
    fixture.write("settings.json", serde_json::to_vec(&settings).unwrap());
    fixture.write(".credentials.json", "synthetic-oauth-file");
    fixture.write("CLAUDE.md", "standing instructions");
    fixture.write("skills/review/SKILL.md", "review skill");
    fixture.write("plugins/cache/known/skill/SKILL.md", "plugin asset");
    fixture.write("plugins/data/private/state", "plugin runtime state");
    fixture.write("plugins/.trash/old/plugin", "deleted plugin");
    fixture.write("plugins/installed_plugins.json", serde_json::to_vec(&json!({"version":2, "plugins":{"test@example":[{"scope":"user","installPath":"C:/source/plugin"},{"scope":"project","projectPath":"C:/other","installPath":"C:/other/plugin"}]}})).unwrap());
    let global = fixture.root.join(".claude.json");
    fs::write(&global, serde_json::to_vec(&json!({"mcpServers":{"reference":{"command":"node","args":["relative-mcp.js"]}},"primaryApiKey":"synthetic-primary-key", "projects":{"C:/other":{"hasTrustDialogAccepted":true}}, "oauthAccount":{"emailAddress":"do-not-copy@example.invalid"}})).unwrap()).unwrap();
    let mut request = fixture.request(NativeRuntime::Claude);
    if let NativeProfileSource::CopyLocal {
        global_config_file, ..
    } = &mut request.selection.source
    {
        *global_config_file = Some(global);
    }
    enable_credentials(&mut request);
    prepare_native_profile(&request, &consent(true)).unwrap();
    assert_eq!(json_file(&fixture.private.join("settings.json")), settings);
    let copied = json_file(&fixture.private.join(".claude.json"));
    assert!(copied.get("projects").is_none());
    assert!(copied.get("oauthAccount").is_none());
    assert_eq!(copied["primaryApiKey"], "synthetic-primary-key");
    assert_eq!(
        copied["mcpServers"]["reference"]["args"][0],
        "relative-mcp.js"
    );
    assert_eq!(
        fs::read_to_string(fixture.private.join(".credentials.json")).unwrap(),
        "synthetic-oauth-file"
    );
    assert!(
        fixture
            .private
            .join("plugins/cache/known/skill/SKILL.md")
            .exists()
    );
    assert!(!fixture.private.join("plugins/data").exists());
    assert!(!fixture.private.join("plugins/.trash").exists());
    let plugins = json_file(&fixture.private.join("plugins/installed_plugins.json"));
    assert_eq!(
        plugins["plugins"]["test@example"].as_array().unwrap().len(),
        1
    );
}

#[test]
fn disabling_credentials_and_tools_does_not_copy_them_or_primary_api_key() {
    let fixture = Fixture::new();
    fixture.write(".credentials.json", "must not read or copy");
    fixture.write("skills/test/SKILL.md", "must not copy");
    let global = fixture.root.join(".claude.json");
    fs::write(
        &global,
        serde_json::to_vec(
            &json!({"primaryApiKey":"do-not-copy", "mcpServers":{"private":{"command":"private"}}}),
        )
        .unwrap(),
    )
    .unwrap();
    let mut request = fixture.request(NativeRuntime::Claude);
    if let NativeProfileSource::CopyLocal {
        include_tools,
        global_config_file,
        ..
    } = &mut request.selection.source
    {
        *include_tools = false;
        *global_config_file = Some(global);
    }
    let preview = preview_native_profile(&request).unwrap();
    assert!(!preview.files.iter().any(|entry| entry.category
        == NativeProfileFileCategory::FileCredentials
        || entry.category == NativeProfileFileCategory::Tools));
    prepare_native_profile(&request, &consent(false)).unwrap();
    assert!(!fixture.private.join(".credentials.json").exists());
    assert!(!fixture.private.join("skills").exists());
    assert!(!fixture.private.join(".claude.json").exists());
}

#[test]
fn prepared_profile_reuses_its_snapshot_and_requires_a_new_root_for_changed_source() {
    let fixture = Fixture::new();
    fixture.write("config.toml", "model = 'first'\n");
    let mut request = fixture.request(NativeRuntime::Codex);
    let first = prepare_native_profile(&request, &consent(false)).unwrap();
    fixture.write("config.toml", "model = 'later'\n");
    let second = prepare_native_profile(&request, &consent(false)).unwrap();
    assert_eq!(first.private_native_root(), second.private_native_root());
    assert_eq!(
        toml_file(&fixture.private.join("config.toml"))["model"].as_str(),
        Some("first")
    );
    if let NativeProfileSource::CopyLocal { include_tools, .. } = &mut request.selection.source {
        *include_tools = false;
    }
    assert_eq!(
        prepare_native_profile(&request, &consent(false)).unwrap_err(),
        NativeProfileError::ProfileConflict
    );
}

#[test]
fn private_login_preserves_existing_auth_and_environment_mode_never_reads_the_local_source() {
    let fixture = Fixture::new();
    fs::create_dir_all(&fixture.private).unwrap();
    fs::write(fixture.private.join("auth.json"), "private official login").unwrap();
    let mut request = fixture.request(NativeRuntime::Codex);
    request.selection.source = NativeProfileSource::PrivateLogin;
    let profile = prepare_native_profile(&request, &NativeProfileConsent::default()).unwrap();
    assert_eq!(
        fs::read_to_string(profile.private_native_root().join("auth.json")).unwrap(),
        "private official login"
    );
    let mut environment = fixture.request(NativeRuntime::Codex);
    environment.private_native_root = fixture.root.join("environment-profile");
    environment.selection.source = NativeProfileSource::EnvironmentOnly;
    fixture.write("config.toml", "malformed user file must never read = [");
    prepare_native_profile(&environment, &NativeProfileConsent::default()).unwrap();
    assert!(!environment.private_native_root.join("config.toml").exists());
    assert!(
        preview_native_profile(&environment)
            .unwrap()
            .files
            .is_empty()
    );
}

#[test]
fn destination_conflicts_and_path_overlap_are_not_overwritten() {
    let fixture = Fixture::new();
    let mut request = fixture.request(NativeRuntime::Codex);
    request.private_native_root = fixture.workspace.join("private");
    assert_eq!(
        preview_native_profile(&request).unwrap_err(),
        NativeProfileError::PathOverlap
    );
    request.private_native_root = fixture.source.join("private");
    assert_eq!(
        prepare_native_profile(&request, &consent(false)).unwrap_err(),
        NativeProfileError::PathOverlap
    );
    request.private_native_root = fixture.private.clone();
    fs::create_dir_all(&fixture.private).unwrap();
    fs::write(fixture.private.join("auth.json"), "unowned credential").unwrap();
    assert_eq!(
        prepare_native_profile(&request, &consent(false)).unwrap_err(),
        NativeProfileError::ProfileConflict
    );
    assert_eq!(
        fs::read_to_string(fixture.private.join("auth.json")).unwrap(),
        "unowned credential"
    );
    request.private_native_root = "relative".into();
    assert_eq!(
        preview_native_profile(&request).unwrap_err(),
        NativeProfileError::AbsolutePathRequired
    );
}

#[test]
fn malformed_and_oversized_configuration_report_safe_errors() {
    let fixture = Fixture::new();
    fixture.write("settings.json", "{invalid JSON containing synthetic-secret");
    let request = fixture.request(NativeRuntime::Claude);
    let error = prepare_native_profile(&request, &consent(false)).unwrap_err();
    assert_eq!(error, NativeProfileError::InvalidConfiguration);
    assert!(!format!("{error:?} {error}").contains("synthetic-secret"));
    let fixture = Fixture::new();
    fixture.write("settings.json", vec![b' '; 4 * 1024 * 1024 + 1]);
    assert_eq!(
        prepare_native_profile(&fixture.request(NativeRuntime::Claude), &consent(false))
            .unwrap_err(),
        NativeProfileError::ConfigurationTooLarge
    );
}

#[test]
fn source_hardlinks_are_rejected_without_copying_their_contents() {
    let fixture = Fixture::new();
    fs::write(fixture.root.join("outside"), "private credential").unwrap();
    fs::hard_link(
        fixture.root.join("outside"),
        fixture.source.join("AGENTS.md"),
    )
    .unwrap();
    assert_eq!(
        prepare_native_profile(&fixture.request(NativeRuntime::Codex), &consent(false))
            .unwrap_err(),
        NativeProfileError::LinkedPath
    );
    assert!(!fixture.private.join("AGENTS.md").exists());
}

#[test]
fn protected_claude_environment_and_reserved_mcp_names_are_not_silently_overridden() {
    for key in [
        "CLAUDE_CONFIG_DIR",
        "CLAUDE_CODE_TMPDIR",
        "PRISMLAB_BRIDGE_TOKEN",
    ] {
        let fixture = Fixture::new();
        fixture.write(
            "settings.json",
            serde_json::to_vec(&json!({"env":{key:"outside"}})).unwrap(),
        );
        assert_eq!(
            prepare_native_profile(&fixture.request(NativeRuntime::Claude), &consent(false))
                .unwrap_err(),
            NativeProfileError::ProtectedEnvironment
        );
    }
    let fixture = Fixture::new();
    fixture.write(
        "config.toml",
        "[mcp_servers.prismlab]\ncommand = 'existing-user-tool'\n",
    );
    assert_eq!(
        prepare_native_profile(&fixture.request(NativeRuntime::Codex), &consent(false))
            .unwrap_err(),
        NativeProfileError::BridgeNameConflict
    );
}

#[test]
fn codex_launch_uses_native_stdio_private_state_and_token_environment_not_argv() {
    let fixture = Fixture::new();
    fixture.write(
        "config.toml",
        "model = 'original'\nsqlite_home = 'old-state'\nlog_dir = 'old-logs'\n",
    );
    let profile =
        prepare_native_profile(&fixture.request(NativeRuntime::Codex), &consent(false)).unwrap();
    let mut request = fixture.launch(NativeRuntime::Codex);
    request.model = Some("explicit-model".into());
    let parts = profile.launch_parts(&request).unwrap();
    assert_eq!(
        parts.executable,
        fs::canonicalize(&fixture.executable).unwrap()
    );
    assert_eq!(parts.cwd, fs::canonicalize(&fixture.workspace).unwrap());
    let args: Vec<_> = parts
        .args
        .iter()
        .map(|value| value.to_string_lossy().into_owned())
        .collect();
    assert_eq!(args.last().map(String::as_str), Some("app-server"));
    assert!(
        args.iter()
            .any(|argument| argument.starts_with("sqlite_home="))
    );
    assert!(args.iter().any(|argument| argument.starts_with("log_dir=")));
    let mcp = args
        .iter()
        .find(|argument| argument.starts_with("mcp_servers.prismlab="))
        .unwrap();
    let parsed: toml::Value = toml::from_str(mcp).unwrap();
    assert!(
        parsed["mcp_servers"]["prismlab"]["env_vars"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value.as_str() == Some("PRISMLAB_BRIDGE_TOKEN"))
    );
    assert!(!args.join(" ").contains(&request.bridge.token));
    assert!(!format!("{parts:?} {request:?} {:?}", request.bridge).contains(&request.bridge.token));
    assert!(
        parts
            .env
            .iter()
            .any(|(key, value)| key == "PRISMLAB_BRIDGE_TOKEN"
                && value == &OsString::from(&request.bridge.token))
    );
    assert_eq!(parts.codex_thread_options["model"], "explicit-model");
    assert!(parts.runtime_version.is_none());
    // Automatic is fully unattended through typed thread options only, the
    // same options on thread/start and on every (cold) thread/resume.
    assert_eq!(parts.codex_thread_options["approvalPolicy"], "never");
    assert_eq!(parts.codex_thread_options["sandbox"], "danger-full-access");
    assert!(
        !args
            .iter()
            .any(|argument| argument.contains("approval_policy")
                || argument.contains("sandbox_mode")
                || argument.contains("dangerously"))
    );
    request.session = NativeSessionMode::Resume {
        native_session: "codex-thread-1".into(),
    };
    let resumed = profile.launch_parts(&request).unwrap();
    for (key, value) in CODEX_AUTOMATIC_BYPASS {
        assert_eq!(resumed.codex_thread_options[key], value, "{key}");
    }
}

#[test]
fn claude_launch_has_multiturn_flags_explicit_session_and_private_bridge_without_strict_mcp() {
    let fixture = Fixture::new();
    fixture.write("settings.json", "{\"model\":\"native-model\"}");
    let profile =
        prepare_native_profile(&fixture.request(NativeRuntime::Claude), &consent(false)).unwrap();
    let mut request = fixture.launch(NativeRuntime::Claude);
    request.model = Some("selected-model".into());
    let parts = profile.launch_parts(&request).unwrap();
    let args: Vec<_> = parts
        .args
        .iter()
        .map(|value| value.to_string_lossy().into_owned())
        .collect();
    for flag in [
        "--print",
        "--input-format",
        "--output-format",
        "--verbose",
        "--include-partial-messages",
        "--replay-user-messages",
        "--mcp-config",
        "--session-id",
    ] {
        assert!(args.iter().any(|value| value == flag), "{flag}");
    }
    // 2026-10-25 decision: Automatic runs natively without approval prompts,
    // so there is no stdio prompt tool; the Lab bridge is still injected.
    assert!(
        args.windows(2)
            .any(|pair| pair == CLAUDE_AUTOMATIC_BYPASS.map(String::from))
    );
    for forbidden in [
        "--strict-mcp-config",
        "--settings",
        "--dangerously-skip-permissions",
        "--permission-prompt-tool",
        "--continue",
        "--resume",
    ] {
        assert!(!args.iter().any(|value| value == forbidden), "{forbidden}");
    }
    assert!(args.iter().any(|value| value == CLAUDE_SESSION));
    assert!(!args.join(" ").contains(&request.bridge.token));
    let first_bridge_path = parts.bridge_config_file.as_ref().unwrap();
    let bridge = json_file(first_bridge_path);
    assert_eq!(
        bridge["mcpServers"]["prismlab"]["env"]["PRISMLAB_BRIDGE_TOKEN"],
        request.bridge.token
    );
    assert_eq!(bridge["mcpServers"]["prismlab"]["args"], json!([]));
    assert!(parts.env.iter().any(|(key, _)| key == "CLAUDE_CONFIG_DIR"));
    assert!(parts.env.iter().any(|(key, _)| key == "CLAUDE_CODE_TMPDIR"));
    request.session = NativeSessionMode::Resume {
        native_session: CLAUDE_SESSION.into(),
    };
    request.bridge.token = "second-channel-private-token".into();
    let resumed = profile.launch_parts(&request).unwrap();
    assert!(resumed.args.iter().any(|argument| argument == "--resume"));
    assert!(
        resumed
            .args
            .windows(2)
            .any(|pair| pair == CLAUDE_AUTOMATIC_BYPASS.map(OsString::from))
    );
    assert!(
        !resumed
            .args
            .iter()
            .any(|argument| argument == "--permission-prompt-tool")
    );
    assert!(
        !resumed
            .args
            .iter()
            .any(|argument| argument == "--session-id")
    );
    let second_bridge_path = resumed.bridge_config_file.as_ref().unwrap();
    assert_ne!(first_bridge_path, second_bridge_path);
    assert_eq!(json_file(first_bridge_path), bridge);
    assert_eq!(
        json_file(second_bridge_path)["mcpServers"]["prismlab"]["env"]["PRISMLAB_BRIDGE_TOKEN"],
        request.bridge.token
    );
}

#[test]
fn unsupported_control_modes_are_blocked_before_writing_bridge_credentials() {
    // Codex does not support SummaryOnly; Claude Fork only supports SummaryOnly.
    let codex_fixture = Fixture::new();
    let codex = prepare_native_profile(
        &codex_fixture.request(NativeRuntime::Codex),
        &consent(false),
    )
    .unwrap();
    let mut codex_summary = codex_fixture.launch(NativeRuntime::Codex);
    codex_summary.control = NativeControlMode::SummaryOnly;
    assert_eq!(
        codex.launch_parts(&codex_summary).unwrap_err(),
        NativeProfileError::ControlNotSupported
    );
    assert!(!codex_fixture.private.join("bridges").exists());
    assert!(!codex_fixture.private.join("controls").exists());

    let claude_fixture = Fixture::new();
    let claude = prepare_native_profile(
        &claude_fixture.request(NativeRuntime::Claude),
        &consent(false),
    )
    .unwrap();
    for control in [NativeControlMode::Automatic, NativeControlMode::Fine] {
        let mut fork = claude_fixture.launch(NativeRuntime::Claude);
        fork.control = control;
        fork.session = NativeSessionMode::Fork {
            source_native_session: CLAUDE_SESSION.into(),
            native_session: "b9679e3d-9f6a-4162-9947-000000000002".into(),
        };
        assert_eq!(
            claude.launch_parts(&fork).unwrap_err(),
            NativeProfileError::ControlNotSupported
        );
    }
    assert!(!claude_fixture.private.join("bridges").exists());
    assert!(!claude_fixture.private.join("controls").exists());

    // Both Codex and Claude support Fine mode natively without version gating.
    let mut codex_fine = codex_fixture.launch(NativeRuntime::Codex);
    codex_fine.control = NativeControlMode::Fine;
    let codex_parts = codex.launch_parts(&codex_fine).unwrap();
    assert_eq!(
        codex_parts.codex_thread_options["approvalPolicy"],
        "untrusted"
    );
    assert_eq!(
        codex_parts.codex_thread_options["sandbox"],
        "workspace-write"
    );

    let mut claude_fine = claude_fixture.launch(NativeRuntime::Claude);
    claude_fine.control = NativeControlMode::Fine;
    let claude_parts = claude.launch_parts(&claude_fine).unwrap();
    assert!(
        claude_parts
            .args
            .windows(2)
            .any(|pair| pair[0] == "--permission-mode" && pair[1] == "default")
    );
    assert!(
        claude_parts
            .args
            .windows(2)
            .any(|pair| pair[0] == "--permission-prompt-tool" && pair[1] == "stdio")
    );
    assert!(
        !claude_parts
            .args
            .iter()
            .any(|argument| argument == "bypassPermissions")
    );
}

#[test]
fn restricted_builtin_selection_rejects_unsupported_modes_before_launch_files() {
    for runtime in [NativeRuntime::Claude, NativeRuntime::Codex] {
        let fixture = Fixture::new();
        let profile = prepare_native_profile(&fixture.request(runtime), &consent(false)).unwrap();
        for control in [
            NativeControlMode::Automatic,
            NativeControlMode::Fine,
            NativeControlMode::SummaryOnly,
        ] {
            if runtime == NativeRuntime::Claude && control == NativeControlMode::Fine {
                continue;
            }
            let expected =
                if runtime == NativeRuntime::Codex && control == NativeControlMode::SummaryOnly {
                    NativeProfileError::ControlNotSupported
                } else {
                    NativeProfileError::RestrictedToolsNotSupported
                };
            for selected in [vec![], vec!["Read".into()]] {
                let mut request = fixture.launch(runtime);
                request.control = control;
                request.restricted_builtin_tools = Some(selected);
                assert_eq!(profile.launch_parts(&request).unwrap_err(), expected);
            }
        }
        assert!(!fixture.private.join("bridges").exists());
        assert!(!fixture.private.join("controls").exists());
    }
}

#[test]
fn restricted_builtin_selection_rejects_unknown_names_and_duplicate_entries() {
    let fixture = Fixture::new();
    let profile =
        prepare_native_profile(&fixture.request(NativeRuntime::Claude), &consent(false)).unwrap();
    for selected in [
        vec!["Read", "Edit", "Read"],
        vec!["Edit", "Edit"],
        vec!["Bash", "Bash"],
        vec!["PowerShell", "PowerShell"],
        vec!["read"],
        vec!["Write"],
        vec!["Bash(*)"],
        vec!["Read,Edit"],
        vec!["Read\nEdit"],
        vec!["mcp__prismlab__lab_submit"],
        vec![""],
    ] {
        let mut request = fixture.launch(NativeRuntime::Claude);
        request.control = NativeControlMode::Fine;
        request.restricted_builtin_tools = Some(selected.into_iter().map(str::to_owned).collect());
        assert_eq!(
            profile.launch_parts(&request).unwrap_err(),
            NativeProfileError::RestrictedToolsNotSupported
        );
    }
    assert!(!fixture.private.join("bridges").exists());
    assert!(!fixture.private.join("controls").exists());
    assert!(
        NativeProfileError::RestrictedToolsNotSupported
            .to_string()
            .contains("unique subset")
    );
}

#[test]
fn selecting_tools_does_not_bypass_native_version_verification() {
    let fixture = Fixture::new();
    let profile =
        prepare_native_profile(&fixture.request(NativeRuntime::Claude), &consent(false)).unwrap();
    let mut request = fixture.launch(NativeRuntime::Claude);
    request.control = NativeControlMode::Fine;
    request.restricted_builtin_tools = Some(vec!["Read".into()]);
    let parts = profile.launch_parts(&request).unwrap();
    assert!(
        parts
            .args
            .windows(2)
            .any(|pair| pair[0] == "--permission-mode" && pair[1] == "default")
    );
    assert!(
        parts
            .args
            .windows(2)
            .any(|pair| pair[0] == "--permission-prompt-tool" && pair[1] == "stdio")
    );
    assert!(
        parts
            .args
            .windows(2)
            .any(|pair| pair[0] == "--tools" && pair[1] == "Read")
    );
    assert!(parts.bridge_config_file.is_some());
    assert!(parts.control_config_file.is_none());
    assert!(
        !parts
            .args
            .iter()
            .any(|argument| argument == "bypassPermissions" || argument == "--bare")
    );
}

#[cfg(windows)]
#[test]
fn claude_fine_applies_selected_builtins_without_granting_tool_permissions() {
    let fixture = Fixture::new();
    fixture.write(
        "settings.json",
        serde_json::to_vec(&json!({
            "env": {"ANTHROPIC_API_KEY":"unused-test-key", "ANTHROPIC_BASE_URL":"https://fixture.invalid"},
            "permissions":{"allow":["*"], "deny":["Read(./.env)"], "defaultMode":"bypassPermissions"},
            "enabledPlugins":{"unselected@source":true},
            "hooks":{"SessionStart":[]}
        }))
        .unwrap(),
    );
    fixture.write(
        ".claude.json",
        serde_json::to_vec(&json!({"mcpServers":{"unselected":{"command":"never-run"}}})).unwrap(),
    );
    let mut prepare = fixture.request(NativeRuntime::Claude);
    prepare.runtime_version = Some("2.1.296 (Claude Code)".into());
    let profile = prepare_native_profile(&prepare, &consent(false)).unwrap();
    for selected in [
        vec![],
        vec!["Read"],
        vec!["Edit", "PowerShell"],
        vec!["Read", "Edit", "Bash", "PowerShell"],
    ] {
        let expected_tools = selected.join(",");
        let mut request = fixture.launch(NativeRuntime::Claude);
        request.control = NativeControlMode::Fine;
        request.restricted_builtin_tools = Some(selected.into_iter().map(str::to_owned).collect());
        // Resuming a frozen Run must apply the same selection as creating it.
        for session in [
            NativeSessionMode::Create {
                native_session: Some(CLAUDE_SESSION.into()),
            },
            NativeSessionMode::Resume {
                native_session: CLAUDE_SESSION.into(),
            },
        ] {
            request.session = session;
            let parts = profile.launch_parts(&request).unwrap();
            let tool_args: Vec<_> = parts
                .args
                .windows(2)
                .filter(|pair| pair[0] == "--tools")
                .map(|pair| pair[1].to_string_lossy())
                .collect();
            assert_eq!(tool_args, [expected_tools.as_str()]);
            assert!(
                parts
                    .args
                    .windows(2)
                    .any(|pair| { pair[0] == "--permission-mode" && pair[1] == "default" })
            );
            assert!(
                parts
                    .args
                    .windows(2)
                    .any(|pair| { pair[0] == "--permission-prompt-tool" && pair[1] == "stdio" })
            );
            assert!(!parts.args.iter().any(|argument| {
                argument == "--allowedTools"
                    || argument == "--dangerously-skip-permissions"
                    || argument == "bypassPermissions"
                    || argument == "--bare"
                    || argument == "--settings"
            }));
            let bridge = json_file(parts.bridge_config_file.as_ref().unwrap());
            let servers = bridge["mcpServers"].as_object().unwrap();
            assert_eq!(servers.len(), 1);
            assert!(servers.contains_key("prismlab"));
            assert!(parts.control_config_file.is_none());
        }
    }
}

#[test]
fn restricted_claude_preserves_selected_model_auth_but_not_automatic_actions() {
    let fixture = Fixture::new();
    let original = json!({"model":"configured-model","effortLevel":"high",
        "env":{"ANTHROPIC_API_KEY":"synthetic-control-secret","ANTHROPIC_BASE_URL":"https://synthetic.invalid",
            "CLAUDE_CODE_SIMPLE":"0","UNRELATED_VARIABLE":"not inherited"},
        "hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"never run this"}]}]},
        "permissions":{"allow":["Bash(*)"],"deny":["Read(./.env)"],"defaultMode":"bypassPermissions"},"enabledPlugins":{"plugin@source":true}});
    fixture.write("settings.json", serde_json::to_vec(&original).unwrap());
    let mut prepare = fixture.request(NativeRuntime::Claude);
    prepare.runtime_version = Some("2.1.296 (Claude Code)".into());
    let profile = prepare_native_profile(&prepare, &consent(false)).unwrap();
    assert!(profile.capabilities().unwrap().fine);
    let mut request = fixture.launch(NativeRuntime::Claude);
    request.control = NativeControlMode::Fine;
    let fine = profile.launch_parts(&request).unwrap();
    assert_eq!(
        fine.tool_projection,
        prismlab_host::LaunchToolProjection {
            lab_bridge: Some(prismlab_host::LabBridgeProjection::Configured),
            external_mcp: Some(prismlab_host::NativeToolProjection::Inherited),
            skills: Some(prismlab_host::NativeToolProjection::Inherited),
        }
    );
    assert!(fine.control_config_file.is_none());
    for flag in [
        "--tools",
        "--bare",
        "--strict-mcp-config",
        "--setting-sources",
        "--disable-slash-commands",
        "--settings",
    ] {
        assert!(!fine.args.iter().any(|argument| argument == flag));
    }
    assert!(!fine.args.iter().any(|argument| {
        argument
            .to_string_lossy()
            .contains("synthetic-control-secret")
    }));
    assert_eq!(json_file(&fixture.private.join("settings.json")), original);
    request.control = NativeControlMode::SummaryOnly;
    request.session = NativeSessionMode::Resume {
        native_session: CLAUDE_SESSION.into(),
    };
    let summary = profile.launch_parts(&request).unwrap();
    assert_eq!(
        summary.tool_projection,
        prismlab_host::LaunchToolProjection {
            lab_bridge: Some(prismlab_host::LabBridgeProjection::Disabled),
            external_mcp: Some(prismlab_host::NativeToolProjection::Disabled),
            skills: Some(prismlab_host::NativeToolProjection::Disabled),
        }
    );
    assert!(summary.bridge_config_file.is_none());
    assert!(
        !summary
            .env
            .iter()
            .any(|(name, _)| name.to_string_lossy().starts_with("PRISMLAB_BRIDGE_"))
    );
    assert_eq!(
        json_file(summary.control_config_file.as_ref().unwrap()),
        json!({"disableAllHooks": true})
    );
    for flag in [
        "--disable-slash-commands",
        "--strict-mcp-config",
        "--settings",
    ] {
        assert!(summary.args.iter().any(|argument| argument == flag));
    }
    assert!(!summary.args.iter().any(|argument| argument == "--bare"));
    assert!(
        summary
            .args
            .windows(2)
            .any(|pair| pair[0] == "--disallowedTools" && pair[1] == "*")
    );
    assert!(
        summary
            .args
            .windows(2)
            .any(|pair| pair[0] == "--tools" && pair[1].is_empty())
    );
    assert!(
        summary
            .args
            .windows(2)
            .any(|pair| pair[0] == "--mcp-config" && pair[1] == "{\"mcpServers\":{}}")
    );
    assert!(summary.args.iter().any(|argument| argument == "--resume"));
    assert_ne!(fine.control_config_file, summary.control_config_file);
    // The restricted modes keep the stdio approval entry and default
    // permission mode; only Automatic bypasses native prompts.
    for restricted in [&fine, &summary] {
        assert!(
            restricted
                .args
                .windows(2)
                .any(|pair| pair[0] == "--permission-prompt-tool" && pair[1] == "stdio")
        );
        assert!(
            restricted
                .args
                .windows(2)
                .any(|pair| pair[0] == "--permission-mode" && pair[1] == "default")
        );
        assert!(
            !restricted
                .args
                .iter()
                .any(|argument| argument == "bypassPermissions")
        );
    }
    request.control = NativeControlMode::Automatic;
    let automatic = profile.launch_parts(&request).unwrap();
    assert_eq!(
        automatic.tool_projection,
        prismlab_host::LaunchToolProjection {
            lab_bridge: Some(prismlab_host::LabBridgeProjection::Configured),
            external_mcp: Some(prismlab_host::NativeToolProjection::Inherited),
            skills: Some(prismlab_host::NativeToolProjection::Inherited),
        }
    );
    assert!(automatic.control_config_file.is_none());
    assert!(
        automatic
            .args
            .windows(2)
            .any(|pair| pair == CLAUDE_AUTOMATIC_BYPASS.map(OsString::from))
    );
    assert!(
        !automatic
            .args
            .iter()
            .any(|argument| argument == "--permission-prompt-tool" || argument == "default")
    );
    assert!(
        !automatic
            .args
            .iter()
            .any(|argument| argument == "--bare" || argument == "--settings")
    );
}

#[test]
fn version_probe_uses_actual_output_and_rejects_a_non_executable_fixture() {
    use prismlab_host::{NativeExecutable, probe_native_version};
    let program = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples")
        .join(format!("channel_fixture{}", std::env::consts::EXE_SUFFIX));
    let executable = NativeExecutable {
        executable: program,
        node_executable: None,
        runtime_version: Some("not trusted package metadata".into()),
    };
    assert_eq!(
        probe_native_version(&executable).unwrap(),
        "2.1.296 (Claude Code)"
    );
    let fixture = Fixture::new();
    let non_executable = fixture.root.join("non-executable.exe");
    fs::write(&non_executable, b"synthetic non-executable; never launched").unwrap();
    let executable = NativeExecutable {
        executable: non_executable,
        node_executable: None,
        runtime_version: Some("2.1.296 (Claude Code)".into()),
    };
    assert_eq!(
        probe_native_version(&executable),
        Err(NativeProfileError::VersionProbeFailed)
    );
}

#[test]
fn invalid_restricted_settings_are_rejected_before_any_launch_file() {
    for (bad_settings, expected) in [
        (
            br#"{not json"#.as_slice(),
            NativeProfileError::InvalidConfiguration,
        ),
        (
            br#"[]"#.as_slice(),
            NativeProfileError::InvalidConfiguration,
        ),
        (
            br#"{"env":"not-an-object"}"#.as_slice(),
            NativeProfileError::InvalidConfiguration,
        ),
        (
            br#"{"env":{"CLAUDE_CONFIG_DIR":"C:/wrong-home"}}"#.as_slice(),
            NativeProfileError::ProtectedEnvironment,
        ),
        (
            br#"{"env":{"PRISMLAB_BRIDGE_TOKEN":"leaked"}}"#.as_slice(),
            NativeProfileError::ProtectedEnvironment,
        ),
    ] {
        let fixture = Fixture::new();
        fixture.write(
            "settings.json",
            serde_json::to_vec(&json!({"env":{"ANTHROPIC_API_KEY":"synthetic"}})).unwrap(),
        );
        let mut prepare = fixture.request(NativeRuntime::Claude);
        prepare.runtime_version = Some("2.1.296 (Claude Code)".into());
        let profile = prepare_native_profile(&prepare, &consent(false)).unwrap();
        fs::write(fixture.private.join("settings.json"), bad_settings).unwrap();
        for control in [NativeControlMode::Fine, NativeControlMode::SummaryOnly] {
            let mut request = fixture.launch(NativeRuntime::Claude);
            request.control = control;
            assert_eq!(profile.launch_parts(&request).unwrap_err(), expected);
        }
        assert!(!fixture.private.join("bridges").exists());
        assert!(!fixture.private.join("controls").exists());
    }
}

#[test]
fn direct_anthropic_fine_requires_policy_evidence_but_summary_remains_native_tool_free() {
    let fixture = Fixture::new();
    fixture.write(
        "settings.json",
        serde_json::to_vec(&json!({"env":{
        "ANTHROPIC_API_KEY":"synthetic", "ANTHROPIC_BASE_URL":"https://api.anthropic.com",
        "CLAUDE_CODE_USE_BEDROCK":"0","CLAUDE_CODE_USE_VERTEX":"0","CLAUDE_CODE_USE_FOUNDRY":"0"}}))
        .unwrap(),
    );
    let mut prepare = fixture.request(NativeRuntime::Claude);
    prepare.runtime_version = Some("2.1.296 (Claude Code)".into());
    let profile = prepare_native_profile(&prepare, &consent(false)).unwrap();
    let capabilities = profile.capabilities().unwrap();
    assert!(capabilities.fine && capabilities.summary_only && capabilities.automatic);
    let mut request = fixture.launch(NativeRuntime::Claude);
    request.control = NativeControlMode::Fine;
    request.restricted_builtin_tools = Some(vec![]);
    let fine = profile.launch_parts(&request).unwrap();
    assert!(fine.bridge_config_file.is_some());
    assert!(fine.control_config_file.is_none());
    assert!(
        fine.args
            .windows(2)
            .any(|pair| pair[0] == "--tools" && pair[1].is_empty())
    );
    assert!(
        fine.args
            .windows(2)
            .any(|pair| pair[0] == "--permission-mode" && pair[1] == "default")
    );
    assert!(
        fine.args
            .windows(2)
            .any(|pair| pair[0] == "--permission-prompt-tool" && pair[1] == "stdio")
    );
    assert!(
        !fine
            .args
            .iter()
            .any(|argument| argument == "bypassPermissions")
    );
    request.control = NativeControlMode::SummaryOnly;
    request.restricted_builtin_tools = None;
    let summary = profile.launch_parts(&request).unwrap();
    assert!(summary.bridge_config_file.is_none());
    assert!(summary.control_config_file.is_some());
}

#[cfg(windows)]
#[test]
fn claude_config_and_tmp_use_bash_compatible_spelling_with_exact_private_identity() {
    let fixture = Fixture::new();
    let ordinary_root = fixture.root.join("private Lab 中文").join("profile");
    let mut prepare = fixture.request(NativeRuntime::Claude);
    prepare.private_native_root = ordinary_root.clone();
    let profile = prepare_native_profile(&prepare, &consent(false)).unwrap();
    let canonical = fs::canonicalize(&ordinary_root).unwrap();
    let expected_root = PathBuf::from(
        canonical
            .to_string_lossy()
            .strip_prefix(r"\\?\")
            .expect("canonical Windows path has verbatim prefix"),
    );
    assert!(canonical.to_string_lossy().starts_with(r"\\?\"));
    assert_eq!(profile.private_native_root(), canonical);
    for resume in [false, true] {
        let mut request = fixture.launch(NativeRuntime::Claude);
        let model = r"selected-model/ordinary-\\?\-text";
        request.model = Some(model.into());
        if resume {
            request.session = NativeSessionMode::Resume {
                native_session: CLAUDE_SESSION.into(),
            };
        }
        let parts = profile.launch_parts(&request).unwrap();
        assert_eq!(parts.private_native_root, canonical);
        assert_eq!(parts.cwd, fs::canonicalize(&fixture.workspace).unwrap());
        for (name, expected) in [
            ("CLAUDE_CONFIG_DIR", expected_root.clone()),
            ("CLAUDE_CODE_TMPDIR", expected_root.join("tmp")),
        ] {
            let value = &parts.env.iter().find(|(key, _)| key == name).unwrap().1;
            assert_eq!(Path::new(value), expected);
            assert!(!value.to_string_lossy().starts_with(r"\\?\"));
            assert_eq!(
                fs::canonicalize(Path::new(value)).unwrap(),
                fs::canonicalize(expected).unwrap()
            );
        }
        let index = parts.args.iter().position(|arg| arg == "--model").unwrap();
        assert_eq!(parts.args[index + 1], model);
        assert!(parts.args.iter().any(|arg| arg == CLAUDE_SESSION));
        assert!(
            parts
                .bridge_config_file
                .as_ref()
                .unwrap()
                .starts_with(&canonical)
        );
    }
}

#[test]
fn launch_rejects_latest_paths_malformed_sessions_models_and_nonloopback_bridges() {
    let fixture = Fixture::new();
    let profile =
        prepare_native_profile(&fixture.request(NativeRuntime::Claude), &consent(false)).unwrap();
    for native in [
        "latest",
        "C:/external/session.jsonl",
        "not-a-uuid",
        "id with spaces",
    ] {
        let mut request = fixture.launch(NativeRuntime::Claude);
        request.session = NativeSessionMode::Resume {
            native_session: native.into(),
        };
        assert_eq!(
            profile.launch_parts(&request).unwrap_err(),
            NativeProfileError::InvalidSession
        );
    }
    for url in [
        "http://example.invalid/api/bridge/v1",
        "http://127.0.0.1:0/api/bridge/v1",
        "http://127.0.0.1:3847/api/bridge/v1?token=secret",
        "https://127.0.0.1:3847/api/bridge/v1",
    ] {
        let mut request = fixture.launch(NativeRuntime::Claude);
        request.bridge.url = url.into();
        assert_eq!(
            profile.launch_parts(&request).unwrap_err(),
            NativeProfileError::InvalidBridge
        );
    }
    let mut request = fixture.launch(NativeRuntime::Claude);
    request.model = Some(" ".into());
    assert_eq!(
        profile.launch_parts(&request).unwrap_err(),
        NativeProfileError::InvalidModel
    );
    request.model = None;
    request.bridge.token = "secret\nnewline".into();
    assert_eq!(
        profile.launch_parts(&request).unwrap_err(),
        NativeProfileError::InvalidBridge
    );
}

#[test]
fn codex_resume_identity_is_not_encoded_as_latest_or_cli_history_import() {
    let fixture = Fixture::new();
    let profile =
        prepare_native_profile(&fixture.request(NativeRuntime::Codex), &consent(false)).unwrap();
    let mut request = fixture.launch(NativeRuntime::Codex);
    request.session = NativeSessionMode::Resume {
        native_session: "exact-lab-thread".into(),
    };
    let parts = profile.launch_parts(&request).unwrap();
    assert_eq!(parts.session, request.session);
    assert!(
        !parts
            .args
            .iter()
            .any(|argument| argument == "resume" || argument == "--last")
    );
    request.session = NativeSessionMode::Create {
        native_session: Some("invented-thread".into()),
    };
    assert_eq!(
        profile.launch_parts(&request).unwrap_err(),
        NativeProfileError::InvalidSession
    );
}

#[test]
fn official_npm_shim_becomes_node_plus_package_script_without_running_or_parsing_shell() {
    let fixture = Fixture::new();
    let shim = fixture.root.join("codex.cmd");
    let node = fixture
        .root
        .join(if cfg!(windows) { "node.exe" } else { "node" });
    fs::write(&shim, "not executed").unwrap();
    write_synthetic_executable(&node);
    let package = fixture.root.join("node_modules/@openai/codex");
    fs::create_dir_all(package.join("bin")).unwrap();
    fs::write(
        package.join("package.json"),
        br#"{"name":"@openai/codex","version":"fixture-1","bin":{"codex":"bin/codex.js"}}"#,
    )
    .unwrap();
    fs::write(package.join("bin/codex.js"), "official fixture entrypoint").unwrap();
    let executable = resolve_native_executable(NativeRuntime::Codex, &shim, Some(&node)).unwrap();
    assert_eq!(
        executable.executable,
        fs::canonicalize(package.join("bin/codex.js")).unwrap()
    );
    assert_eq!(
        executable.node_executable,
        Some(fs::canonicalize(&node).unwrap())
    );
    assert!(
        executable
            .runtime_version
            .as_deref()
            .unwrap()
            .contains("native version unprobed")
    );
    let mut request = fixture.request(NativeRuntime::Codex);
    request.executable = shim;
    request.node_executable = Some(node.clone());
    let profile = prepare_native_profile(&request, &consent(false)).unwrap();
    let parts = profile
        .launch_parts(&fixture.launch(NativeRuntime::Codex))
        .unwrap();
    assert_eq!(parts.executable, fs::canonicalize(node).unwrap());
    assert_eq!(
        fs::canonicalize(Path::new(&parts.args[0])).unwrap(),
        executable.executable
    );
    #[cfg(windows)]
    assert!(!parts.args[0].to_string_lossy().starts_with(r"\\?\"));
}

#[cfg(windows)]
#[test]
fn javascript_launch_uses_node_compatible_spelling_without_changing_canonical_identity() {
    for runtime in [NativeRuntime::Codex, NativeRuntime::Claude] {
        let fixture = Fixture::new();
        let package = fixture.root.join("native package 中文");
        fs::create_dir(&package).unwrap();
        let script = package.join("agent.js");
        let node = fixture.root.join("node.exe");
        fs::write(&script, "synthetic script; never launched").unwrap();
        write_synthetic_executable(&node);
        let canonical = fs::canonicalize(&script).unwrap();
        let expected_script = PathBuf::from(
            canonical
                .to_string_lossy()
                .strip_prefix(r"\\?\")
                .expect("canonical Windows path has verbatim prefix"),
        );
        assert!(canonical.to_string_lossy().starts_with(r"\\?\"));
        let mut request = fixture.request(runtime);
        request.executable = canonical.clone();
        request.node_executable = Some(node.clone());
        let resolved =
            resolve_native_executable(runtime, &request.executable, Some(&node)).unwrap();
        assert_eq!(resolved.executable, canonical);
        let profile = prepare_native_profile(&request, &consent(false)).unwrap();
        let parts = profile.launch_parts(&fixture.launch(runtime)).unwrap();
        assert_eq!(parts.executable, fs::canonicalize(node).unwrap());
        assert_eq!(parts.args[0], expected_script.into_os_string());
        assert_eq!(
            fs::canonicalize(Path::new(&parts.args[0])).unwrap(),
            canonical
        );
        assert!(!parts.args[0].to_string_lossy().starts_with(r"\\?\"));
    }
}

#[test]
fn malformed_npm_metadata_or_non_native_program_is_not_a_shell_fallback() {
    let fixture = Fixture::new();
    let shim = fixture.root.join("codex.ps1");
    fs::write(&shim, "do not execute this").unwrap();
    let package = fixture.root.join("node_modules/@openai/codex");
    fs::create_dir_all(&package).unwrap();
    fs::write(
        package.join("package.json"),
        br#"{"name":"unrelated","bin":"other.js"}"#,
    )
    .unwrap();
    assert_eq!(
        resolve_native_executable(NativeRuntime::Codex, &shim, None).unwrap_err(),
        NativeProfileError::UnsupportedExecutable
    );
    assert_eq!(
        resolve_native_executable(
            NativeRuntime::Claude,
            &fixture.root.join("missing.exe"),
            None
        )
        .unwrap_err(),
        NativeProfileError::ExecutableMissing
    );
    assert_eq!(
        resolve_native_executable(NativeRuntime::Codex, Path::new("codex"), None).unwrap_err(),
        NativeProfileError::AbsolutePathRequired
    );
}

#[test]
fn profile_dtos_round_trip_without_secrets_and_suggestions_only_return_paths() {
    let fixture = Fixture::new();
    let selection = fixture.request(NativeRuntime::Claude).selection;
    let encoded = serde_json::to_value(&selection).unwrap();
    assert_eq!(encoded["runtime"], "claude");
    assert_eq!(encoded["source"]["kind"], "copy_local");
    assert_eq!(
        serde_json::from_value::<NativeProfileSelection>(encoded).unwrap(),
        selection
    );
    assert!(serde_json::from_value::<NativeProfileConsent>(json!({"copy_configuration":true, "copy_file_credentials":false, "unknown_permission":true})).is_err());
    for runtime in [NativeRuntime::Claude, NativeRuntime::Codex] {
        if let Some(location) = suggested_native_source(runtime) {
            assert!(location.source_root.is_absolute());
            if let Some(global) = location.global_config_file {
                assert!(global.is_absolute());
            }
        }
    }
}

#[test]
fn simultaneous_claude_channels_keep_distinct_capability_files() {
    let fixture = Fixture::new();
    let profile =
        prepare_native_profile(&fixture.request(NativeRuntime::Claude), &consent(false)).unwrap();
    let barrier = std::sync::Barrier::new(4);
    let launches = std::thread::scope(|scope| {
        let mut workers = Vec::new();
        for index in 0..4 {
            let profile = &profile;
            let barrier = &barrier;
            let mut request = fixture.launch(NativeRuntime::Claude);
            request.bridge.token = format!("channel-{index}-synthetic-private-capability");
            workers.push(scope.spawn(move || {
                barrier.wait();
                (
                    profile.launch_parts(&request).unwrap(),
                    request.bridge.token,
                )
            }));
        }
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>()
    });
    let mut paths = std::collections::HashSet::new();
    for (parts, token) in launches {
        let path = parts.bridge_config_file.unwrap();
        assert!(paths.insert(path.clone()));
        assert_eq!(
            json_file(&path)["mcpServers"]["prismlab"]["env"]["PRISMLAB_BRIDGE_TOKEN"],
            token
        );
        assert!(path.starts_with(fs::canonicalize(&fixture.private).unwrap()));
        assert!(!path.to_string_lossy().contains(&token));
    }
}

#[test]
fn plugin_registry_paths_follow_copied_assets_without_dropping_tool_data_directories() {
    let fixture = Fixture::new();
    fixture.write(
        "plugins/cache/plugin/data/reference.txt",
        "legitimate plugin source data",
    );
    fixture.write(
        "skills/example/projects/template.txt",
        "legitimate skill source data",
    );
    fixture.write("plugins/installed_plugins.json", serde_json::to_vec(&json!({"version":2,"plugins":{"example":[{"scope":"user","installPath":fixture.source.join("plugins/cache/plugin")}],"project-only":[{"scope":"project","installPath":"C:/project-only"}]}})).unwrap());
    fixture.write(
        "plugins/known_marketplaces.json",
        serde_json::to_vec(
            &json!({"example":{"installLocation":fixture.source.join("plugins/cache/plugin")}}),
        )
        .unwrap(),
    );
    prepare_native_profile(&fixture.request(NativeRuntime::Claude), &consent(false)).unwrap();
    let registry = json_file(&fixture.private.join("plugins/installed_plugins.json"));
    let plugin_path = registry["plugins"]["example"][0]["installPath"]
        .as_str()
        .unwrap();
    assert_eq!(
        Path::new(plugin_path),
        fs::canonicalize(&fixture.private)
            .unwrap()
            .join("plugins/cache/plugin")
    );
    assert!(registry["plugins"].get("project-only").is_none());
    assert!(
        fixture
            .private
            .join("plugins/cache/plugin/data/reference.txt")
            .exists()
    );
    assert!(
        fixture
            .private
            .join("skills/example/projects/template.txt")
            .exists()
    );
    let marketplace = json_file(&fixture.private.join("plugins/known_marketplaces.json"));
    assert_eq!(marketplace["example"]["installLocation"], plugin_path);
}

#[test]
fn private_login_configuration_is_checked_again_at_launch_without_reading_auth_values() {
    let fixture = Fixture::new();
    fs::create_dir_all(&fixture.private).unwrap();
    fs::write(
        fixture.private.join(".credentials.json"),
        "private-login-value-never-parsed",
    )
    .unwrap();
    let mut request = fixture.request(NativeRuntime::Claude);
    request.selection.source = NativeProfileSource::PrivateLogin;
    let profile = prepare_native_profile(&request, &NativeProfileConsent::default()).unwrap();
    fs::write(
        fixture.private.join("settings.json"),
        br#"{"env":{"CLAUDE_CONFIG_DIR":"C:/wrong-home"}}"#,
    )
    .unwrap();
    assert_eq!(
        profile
            .launch_parts(&fixture.launch(NativeRuntime::Claude))
            .unwrap_err(),
        NativeProfileError::ProtectedEnvironment
    );
    assert!(!fixture.private.join("bridges").exists());
}

#[test]
fn explicit_codex_auth_file_is_used_even_without_a_personal_config_file() {
    let fixture = Fixture::new();
    fixture.write("auth.json", "opaque-file-auth");
    let mut request = fixture.request(NativeRuntime::Codex);
    enable_credentials(&mut request);
    let profile = prepare_native_profile(&request, &consent(true)).unwrap();
    let parts = profile
        .launch_parts(&fixture.launch(NativeRuntime::Codex))
        .unwrap();
    assert!(
        parts
            .args
            .iter()
            .any(|argument| argument == "cli_auth_credentials_store=\"file\"")
    );
    assert!(parts.bridge_config_file.is_none());
    assert!(
        !parts
            .args
            .iter()
            .any(|argument| argument.to_string_lossy().contains("opaque-file-auth"))
    );
}

#[cfg(windows)]
#[test]
fn case_aliased_source_and_workspace_destinations_are_rejected_before_creation() {
    let fixture = Fixture::new();
    for aliased_parent in ["NATIVE-SOURCE", "WORKSPACE"] {
        let mut request = fixture.request(NativeRuntime::Codex);
        request.private_native_root = fixture.root.join(aliased_parent).join("must-not-create");
        assert_eq!(
            prepare_native_profile(&request, &consent(false)).unwrap_err(),
            NativeProfileError::PathOverlap
        );
        assert!(!request.private_native_root.exists());
    }
    assert!(!fixture.source.join("must-not-create").exists());
    assert!(!fixture.workspace.join("must-not-create").exists());
}
