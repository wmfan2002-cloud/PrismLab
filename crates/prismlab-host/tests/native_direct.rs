//! DirectLocal (CONFIG DESIGN §6.1): the native process reads the user's
//! ordinary configuration root. Every "home" here is a synthetic directory in
//! a fresh temporary root, injected as the trusted host would; nothing reads
//! or writes the real user profile, and no Agent is started.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use prismlab_host::{
    NativeBridgeConfig, NativeCapabilities, NativeControlMode, NativeLaunchParts,
    NativeLaunchRequest, NativeProfileConsent, NativeProfileError, NativeProfileRequest,
    NativeProfileSelection, NativeProfileSource, NativeRuntime, NativeSessionMode,
    NativeSourceLocation, PreparedNativeProfile, agent_config::DiscoveryEnvironment,
    direct_native_source, prepare_native_profile, preview_native_profile,
};
use serde_json::{Value, json};

static NEXT: AtomicU64 = AtomicU64::new(0);
const CLAUDE_SESSION: &str = "b9679e3d-9f6a-4162-9947-0000000000d1";
const TOKEN: &str = "synthetic-direct-bridge-secret";
const PREFIX: &str = "prismlab-native-direct-";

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

struct Fixture {
    root: PathBuf,
    home: PathBuf,
    workspace: PathBuf,
    support: PathBuf,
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
            "{PREFIX}{}-{time}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let home = root.join("home");
        let workspace = root.join("workspace");
        for path in [&home, &workspace] {
            fs::create_dir(path).unwrap();
        }
        let executable = root.join("agent.exe");
        let bridge = root.join("prismlab-bridge.exe");
        let pe = synthetic_pe();
        for path in [&executable, &bridge] {
            if cfg!(windows) {
                fs::write(path, &pe).unwrap();
            } else {
                fs::write(path, b"synthetic executable; never launched").unwrap();
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        Self {
            support: root.join("lab").join("support"),
            root,
            home,
            workspace,
            executable,
            bridge,
        }
    }

    fn environment(&self) -> DiscoveryEnvironment {
        DiscoveryEnvironment {
            home: Some(self.home.clone()),
            ..DiscoveryEnvironment::default()
        }
    }

    fn location(&self, runtime: NativeRuntime) -> NativeSourceLocation {
        direct_native_source(runtime, &self.environment()).unwrap()
    }

    fn request(&self, runtime: NativeRuntime) -> NativeProfileRequest {
        NativeProfileRequest {
            selection: NativeProfileSelection {
                runtime,
                source: NativeProfileSource::DirectLocal,
            },
            workspace: self.workspace.clone(),
            private_native_root: self.support.clone(),
            direct_root: Some(self.location(runtime)),
            executable: self.executable.clone(),
            node_executable: None,
            runtime_version: Some("2.1.296 (Claude Code)".into()),
        }
    }

    fn prepare(&self, runtime: NativeRuntime) -> PreparedNativeProfile {
        prepare_native_profile(&self.request(runtime), &NativeProfileConsent::default()).unwrap()
    }

    fn launch(&self, runtime: NativeRuntime, session: &str) -> NativeLaunchRequest {
        NativeLaunchRequest {
            reasoning_effort: None,
            reasoning_native_reset: false,
            bridge: NativeBridgeConfig {
                executable: self.bridge.clone(),
                url: "http://127.0.0.1:3847/api/bridge/v1".into(),
                token: TOKEN.into(),
            },
            session: NativeSessionMode::Create {
                native_session: (runtime == NativeRuntime::Claude).then(|| CLAUDE_SESSION.into()),
            },
            model: Some("synthetic-model".into()),
            control: NativeControlMode::Automatic,
            restricted_builtin_tools: None,
            lab_session: Some(session.into()),
            model_provider: None,
        }
    }

    fn write(&self, relative: &str, bytes: impl AsRef<[u8]>) {
        let path = self.home.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        // Only this fixture's own verified temporary child is removed.
        if let (Ok(root), Ok(parent)) = (
            fs::canonicalize(&self.root),
            fs::canonicalize(std::env::temp_dir()),
        ) && root.parent() == Some(parent.as_path())
            && root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(PREFIX)
        {
            let _ = fs::remove_dir_all(root);
        }
    }
}

/// Every file below `root` with its bytes, and every directory, by relative path.
fn tree(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut result = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            let relative = path.strip_prefix(root).unwrap().to_path_buf();
            if path.is_dir() {
                result.insert(relative, None);
                pending.push(path);
            } else {
                result.insert(relative, Some(fs::read(&path).unwrap()));
            }
        }
    }
    result
}

fn names(parts: &NativeLaunchParts) -> Vec<String> {
    parts
        .env
        .iter()
        .map(|(name, _)| name.to_string_lossy().into_owned())
        .collect()
}

fn arguments(parts: &NativeLaunchParts) -> Vec<String> {
    parts
        .args
        .iter()
        .map(|value| value.to_string_lossy().into_owned())
        .collect()
}

fn after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|value| value == flag)
        .and_then(|index| args.get(index + 1))
        .map(String::as_str)
}

#[test]
fn direct_local_serializes_as_a_fourth_source_and_old_sources_keep_their_shape() {
    let direct = NativeProfileSelection {
        runtime: NativeRuntime::Claude,
        source: NativeProfileSource::DirectLocal,
    };
    let encoded = serde_json::to_value(&direct).unwrap();
    assert_eq!(
        encoded,
        json!({"runtime":"claude","source":{"kind":"direct_local"}})
    );
    assert_eq!(
        serde_json::from_value::<NativeProfileSelection>(encoded).unwrap(),
        direct
    );
    for (source, expected) in [
        (
            NativeProfileSource::EnvironmentOnly,
            json!({"kind":"environment_only"}),
        ),
        (
            NativeProfileSource::PrivateLogin,
            json!({"kind":"private_login"}),
        ),
        (
            NativeProfileSource::CopyLocal {
                source_root: "C:/native".into(),
                global_config_file: None,
                include_tools: true,
                copy_file_credentials: false,
            },
            json!({"kind":"copy_local","source_root":"C:/native","global_config_file":null,"include_tools":true,"copy_file_credentials":false}),
        ),
    ] {
        assert_eq!(serde_json::to_value(&source).unwrap(), expected);
        assert_eq!(
            serde_json::from_value::<NativeProfileSource>(expected).unwrap(),
            source
        );
    }
    // DirectLocal keeps each runtime's native approval rules (and Claude's `/btw` fork).
    for runtime in [NativeRuntime::Claude, NativeRuntime::Codex] {
        let direct = NativeCapabilities::for_source(runtime, &NativeProfileSource::DirectLocal);
        assert!(
            direct.automatic
                && direct.fine
                && direct.summary_only == (runtime == NativeRuntime::Claude)
        );
        assert!(direct.reason.contains("精细模式沿用本机 Agent 的审批规则"));
        let isolated = NativeCapabilities::for_source(runtime, &NativeProfileSource::PrivateLogin);
        let general = NativeCapabilities::for_runtime(runtime);
        assert_eq!(
            (isolated.automatic, isolated.fine, isolated.summary_only),
            (general.automatic, general.fine, general.summary_only)
        );
    }
}

#[test]
fn the_direct_root_is_named_from_the_injected_environment_only() {
    let home = std::env::temp_dir().join("prismlab-synthetic-home-never-created");
    let other = std::env::temp_dir().join("prismlab-synthetic-explicit-never-created");
    let mut environment = DiscoveryEnvironment {
        home: Some(home.clone()),
        ..DiscoveryEnvironment::default()
    };
    assert_eq!(
        direct_native_source(NativeRuntime::Claude, &environment),
        Some(NativeSourceLocation {
            source_root: home.join(".claude"),
            global_config_file: Some(home.join(".claude.json")),
        })
    );
    assert_eq!(
        direct_native_source(NativeRuntime::Codex, &environment),
        Some(NativeSourceLocation {
            source_root: home.join(".codex"),
            global_config_file: None,
        })
    );
    environment
        .variables
        .insert("CLAUDE_CONFIG_DIR".into(), other.clone());
    environment
        .variables
        .insert("CODEX_HOME".into(), other.clone());
    assert_eq!(
        direct_native_source(NativeRuntime::Claude, &environment),
        Some(NativeSourceLocation {
            source_root: other.clone(),
            global_config_file: Some(other.join(".claude.json")),
        })
    );
    assert_eq!(
        direct_native_source(NativeRuntime::Codex, &environment)
            .unwrap()
            .source_root,
        other
    );
    // An empty variable is unset; a relative one names no default account.
    environment
        .variables
        .insert("CODEX_HOME".into(), PathBuf::new());
    assert_eq!(
        direct_native_source(NativeRuntime::Codex, &environment)
            .unwrap()
            .source_root,
        home.join(".codex")
    );
    environment
        .variables
        .insert("CLAUDE_CONFIG_DIR".into(), "relative".into());
    assert_eq!(
        direct_native_source(NativeRuntime::Claude, &environment),
        None
    );
    for home in [None, Some(PathBuf::from("relative-home"))] {
        let environment = DiscoveryEnvironment {
            home,
            ..DiscoveryEnvironment::default()
        };
        assert_eq!(
            direct_native_source(NativeRuntime::Codex, &environment),
            None
        );
        assert_eq!(
            direct_native_source(NativeRuntime::Claude, &environment),
            None
        );
    }
}

#[test]
fn direct_preview_and_prepare_read_nothing_copy_nothing_and_open_automatic_only() {
    let fixture = Fixture::new();
    // The ordinary root need not exist yet: nothing in it is read or created.
    let request = fixture.request(NativeRuntime::Claude);
    let preview = preview_native_profile(&request).unwrap();
    assert_eq!(preview.source_root, Some(fixture.home.join(".claude")));
    assert_eq!(preview.private_native_root, fixture.support);
    assert!(preview.files.is_empty());
    assert!(preview.notes.iter().any(|note| note.contains("终端历史")));
    assert!(preview.notes.iter().any(|note| note.contains("不复制文件")));
    assert!(
        preview.capabilities.automatic
            && preview.capabilities.fine
            && preview.capabilities.summary_only
    );
    assert!(!fixture.support.exists());

    fixture.write(
        ".claude/settings.json",
        "{\n  // user JSONC\n  \"model\": \"m\"\n}\n",
    );
    fixture.write(
        ".claude.json",
        r#"{"mcpServers":{"user-tool":{"command":"x"}}}"#,
    );
    let before = tree(&fixture.home);
    // No consent is asked for: nothing is copied.
    let profile = fixture.prepare(NativeRuntime::Claude);
    assert_eq!(profile.native_config_root(), fixture.home.join(".claude"));
    assert_eq!(
        profile.private_native_root(),
        fs::canonicalize(&fixture.support).unwrap()
    );
    assert!(fs::read_dir(&fixture.support).unwrap().next().is_none());
    let capabilities = profile.capabilities().unwrap();
    assert!(capabilities.automatic && capabilities.fine && capabilities.summary_only);
    assert_eq!(tree(&fixture.home), before);

    let mut missing = fixture.request(NativeRuntime::Codex);
    missing.direct_root = None;
    assert_eq!(
        preview_native_profile(&missing).unwrap_err(),
        NativeProfileError::InvalidSource
    );
    assert_eq!(
        prepare_native_profile(&missing, &NativeProfileConsent::default()).unwrap_err(),
        NativeProfileError::InvalidSource
    );
}

#[test]
fn the_lab_support_root_never_overlaps_the_user_configuration_or_the_workspace() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.home.join(".claude")).unwrap();
    let refused = |mutate: &dyn Fn(&mut NativeProfileRequest), expected: NativeProfileError| {
        let mut request = fixture.request(NativeRuntime::Claude);
        mutate(&mut request);
        assert_eq!(
            prepare_native_profile(&request, &NativeProfileConsent::default()).unwrap_err(),
            expected
        );
        // These are visible from the request alone, so a preview refuses too.
        assert_eq!(preview_native_profile(&request).unwrap_err(), expected);
    };
    let home = fixture.home.clone();
    let workspace = fixture.workspace.clone();
    refused(
        &|request| request.private_native_root = home.join(".claude"),
        NativeProfileError::PathOverlap,
    );
    refused(
        &|request| request.private_native_root = home.join(".claude").join("lab"),
        NativeProfileError::PathOverlap,
    );
    refused(
        &|request| request.private_native_root = home.clone(),
        NativeProfileError::PathOverlap,
    );
    refused(
        &|request| {
            request.direct_root = Some(NativeSourceLocation {
                source_root: workspace.join(".claude"),
                global_config_file: None,
            })
        },
        NativeProfileError::PathOverlap,
    );
    refused(
        &|request| {
            request.direct_root = Some(NativeSourceLocation {
                source_root: workspace.parent().unwrap().to_path_buf(),
                global_config_file: None,
            })
        },
        NativeProfileError::PathOverlap,
    );
    refused(
        &|request| {
            request.direct_root.as_mut().unwrap().global_config_file =
                Some(home.join("settings.json"));
        },
        NativeProfileError::InvalidSource,
    );
    refused(
        &|request| {
            request.direct_root.as_mut().unwrap().source_root = "relative".into();
        },
        NativeProfileError::AbsolutePathRequired,
    );
    let mut codex = fixture.request(NativeRuntime::Codex);
    codex.direct_root.as_mut().unwrap().global_config_file = Some(home.join(".claude.json"));
    assert_eq!(
        prepare_native_profile(&codex, &NativeProfileConsent::default()).unwrap_err(),
        NativeProfileError::InvalidSource
    );
    // A casing alias of the user's directory is still the user's directory.
    if cfg!(windows) {
        let mut alias = fixture.request(NativeRuntime::Claude);
        alias.private_native_root = home.join(".CLAUDE").join("lab");
        assert_eq!(
            prepare_native_profile(&alias, &NativeProfileConsent::default()).unwrap_err(),
            NativeProfileError::PathOverlap
        );
    }
    assert!(!fixture.support.exists());
    assert_eq!(
        fs::read_dir(home.join(".claude")).unwrap().count(),
        0,
        "a refusal created nothing in the user's directory"
    );
}

#[test]
fn claude_direct_launch_keeps_the_user_environment_and_uses_a_temporary_bridge() {
    let fixture = Fixture::new();
    // The user's own settings may be JSONC and may name CLAUDE_CONFIG_DIR;
    // DirectLocal neither parses nor overrides them.
    fixture.write(
        ".claude/settings.json",
        "{\n  // user comment\n  \"env\": {\"CLAUDE_CONFIG_DIR\": \"elsewhere\"},\n}\n",
    );
    fixture.write(
        ".claude.json",
        r#"{"mcpServers":{"user-tool":{"command":"user"}},"projects":{}}"#,
    );
    let before = tree(&fixture.home);
    let profile = fixture.prepare(NativeRuntime::Claude);
    let parts = profile
        .launch_parts(&fixture.launch(NativeRuntime::Claude, "session-claude"))
        .unwrap();
    assert_eq!(
        names(&parts),
        ["PRISMLAB_BRIDGE_URL", "PRISMLAB_BRIDGE_TOKEN"],
        "no CLAUDE_CONFIG_DIR, CLAUDE_CODE_TMPDIR or other Lab override"
    );
    let args = arguments(&parts);
    assert_eq!(after(&args, "--session-id"), Some(CLAUDE_SESSION));
    assert_eq!(after(&args, "--model"), Some("synthetic-model"));
    for restricted in [
        "--bare",
        "--settings",
        "--strict-mcp-config",
        "--setting-sources",
    ] {
        assert!(!args.iter().any(|value| value == restricted));
    }
    assert!(!args.iter().any(|value| value.contains(TOKEN)));
    let bridge = parts.bridge_config_file.clone().unwrap();
    let support = fs::canonicalize(&fixture.support).unwrap();
    assert!(bridge.starts_with(support.join("bridges")));
    assert_eq!(after(&args, "--mcp-config"), Some(bridge.to_str().unwrap()));
    let config: Value = serde_json::from_slice(&fs::read(&bridge).unwrap()).unwrap();
    assert_eq!(
        config["mcpServers"]["prismlab"]["env"]["PRISMLAB_BRIDGE_TOKEN"],
        TOKEN
    );
    assert_eq!(parts.private_native_root, support);
    assert_eq!(parts.native_config_root, fixture.home.join(".claude"));
    assert!(parts.control_config_file.is_none());
    assert!(
        parts.capabilities.automatic && parts.capabilities.fine && parts.capabilities.summary_only
    );
    assert!(
        support
            .join("direct-sessions")
            .join("session-claude.json")
            .is_file()
    );
    assert!(!support.join("tmp").exists());
    assert_eq!(
        tree(&fixture.home),
        before,
        "the user's files are untouched"
    );
    // Each launch has its own bridge file; only the Lab support root grows.
    let second = profile
        .launch_parts(&fixture.launch(NativeRuntime::Claude, "session-other"))
        .unwrap();
    assert_ne!(second.bridge_config_file, parts.bridge_config_file);
    assert_eq!(tree(&fixture.home), before);
}

#[test]
fn codex_direct_launch_adds_only_this_launch_bridge_as_a_cli_override() {
    let fixture = Fixture::new();
    // A Lab-written channel provider is not the reserved MCP name.
    fixture.write(
        ".codex/config.toml",
        "# user\nmodel = \"user-model\"\nmodel_provider = \"prismlab\"\n\n[model_providers.prismlab]\nname = \"PrismLab\"\n\n[mcp_servers.user-tool]\ncommand = \"user\"\n",
    );
    let before = tree(&fixture.home);
    let profile = fixture.prepare(NativeRuntime::Codex);
    assert_eq!(profile.native_config_root(), fixture.home.join(".codex"));
    let parts = profile
        .launch_parts(&fixture.launch(NativeRuntime::Codex, "session-codex"))
        .unwrap();
    assert_eq!(
        names(&parts),
        ["PRISMLAB_BRIDGE_URL", "PRISMLAB_BRIDGE_TOKEN"],
        "no CODEX_HOME or CODEX_SQLITE_HOME"
    );
    let args = arguments(&parts);
    let overrides: Vec<_> = args
        .iter()
        .enumerate()
        .filter(|(_, value)| *value == "-c")
        .map(|(index, _)| args[index + 1].as_str())
        .collect();
    assert_eq!(overrides.len(), 1, "{overrides:?}");
    assert!(overrides[0].starts_with("mcp_servers.prismlab="));
    assert!(!overrides[0].contains(TOKEN));
    assert_eq!(args.last().map(String::as_str), Some("app-server"));
    assert_eq!(parts.codex_thread_options["model"], "synthetic-model");
    assert!(parts.bridge_config_file.is_none());
    let support = fs::canonicalize(&fixture.support).unwrap();
    for isolated in ["sqlite", "logs", "tmp"] {
        assert!(!support.join(isolated).exists());
    }
    assert!(
        support
            .join("direct-sessions")
            .join("session-codex.json")
            .is_file()
    );
    assert_eq!(tree(&fixture.home), before);
}

#[test]
fn direct_launch_refuses_a_reserved_name_and_unsafe_configuration_without_side_effects() {
    let fixture = Fixture::new();
    let support = || fs::canonicalize(&fixture.support).unwrap();
    let refused = |runtime: NativeRuntime, expected: NativeProfileError| {
        let profile = fixture.prepare(runtime);
        assert_eq!(
            profile
                .launch_parts(&fixture.launch(runtime, "session-refused"))
                .unwrap_err(),
            expected
        );
        // No bridge file or binding is left behind.
        assert_eq!(
            fs::read_dir(support().join("bridges"))
                .map(|entries| entries.count())
                .unwrap_or(0),
            0
        );
        assert!(
            !support()
                .join("direct-sessions")
                .join("session-refused.json")
                .exists()
        );
    };
    fixture.write(
        ".claude.json",
        r#"{"mcpServers":{"prismlab":{"command":"user"}}}"#,
    );
    refused(
        NativeRuntime::Claude,
        NativeProfileError::BridgeNameConflict,
    );
    fixture.write(".claude.json", "not json");
    refused(
        NativeRuntime::Claude,
        NativeProfileError::InvalidConfiguration,
    );
    let global = fixture.home.join(".claude.json");
    fs::File::create(&global)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    refused(
        NativeRuntime::Claude,
        NativeProfileError::ConfigurationTooLarge,
    );
    fs::write(&global, "{}").unwrap();
    let linked = fixture.root.join("linked-global.json");
    fs::remove_file(&global).unwrap();
    fs::write(&linked, "{}").unwrap();
    fs::hard_link(&linked, &global).unwrap();
    refused(NativeRuntime::Claude, NativeProfileError::LinkedPath);

    fixture.write(
        ".codex/config.toml",
        "[mcp_servers.prismlab]\ncommand = \"user\"\n",
    );
    refused(NativeRuntime::Codex, NativeProfileError::BridgeNameConflict);
    fixture.write(".codex/config.toml", "not = [valid");
    refused(
        NativeRuntime::Codex,
        NativeProfileError::InvalidConfiguration,
    );
    let config = fixture.home.join(".codex").join("config.toml");
    fs::File::create(&config)
        .unwrap()
        .set_len(4 * 1024 * 1024 + 1)
        .unwrap();
    refused(
        NativeRuntime::Codex,
        NativeProfileError::ConfigurationTooLarge,
    );
}

#[test]
fn restricted_modes_are_refused_on_direct_local_before_any_file_is_written() {
    let fixture = Fixture::new();
    // Codex has no SummaryOnly fork and no restricted built-in tool allowlist;
    // both are refused before writing any support file.
    let codex = fixture.prepare(NativeRuntime::Codex);
    let mut summary = fixture.launch(NativeRuntime::Codex, "session-restricted");
    summary.control = NativeControlMode::SummaryOnly;
    assert_eq!(
        codex.launch_parts(&summary).unwrap_err(),
        NativeProfileError::ControlNotSupported
    );
    let mut tools = fixture.launch(NativeRuntime::Codex, "session-restricted");
    tools.control = NativeControlMode::Fine;
    tools.restricted_builtin_tools = Some(vec!["Read".into()]);
    assert_eq!(
        codex.launch_parts(&tools).unwrap_err(),
        NativeProfileError::RestrictedToolsNotSupported
    );
    assert!(
        fs::read_dir(&fixture.support).unwrap().next().is_none(),
        "no bridge, control file or session binding"
    );
    assert!(fs::read_dir(&fixture.home).unwrap().next().is_none());

    // DirectLocal Fine mode is supported on both runtimes, and SummaryOnly on Claude.
    let mut codex_fine = fixture.launch(NativeRuntime::Codex, "session-codex-fine");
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

    let claude = fixture.prepare(NativeRuntime::Claude);
    let mut claude_fine = fixture.launch(NativeRuntime::Claude, "session-claude-fine");
    claude_fine.control = NativeControlMode::Fine;
    claude_fine.restricted_builtin_tools = Some(vec!["Read".into()]);
    assert!(claude.launch_parts(&claude_fine).is_ok());
    let mut claude_summary = fixture.launch(NativeRuntime::Claude, "session-claude-summary");
    claude_summary.control = NativeControlMode::SummaryOnly;
    let summary_parts = claude.launch_parts(&claude_summary).unwrap();
    assert!(summary_parts.bridge_config_file.is_none());
    assert!(summary_parts.control_config_file.is_some());
    assert!(fs::read_dir(&fixture.home).unwrap().next().is_none());
}

#[test]
fn a_direct_resume_requires_the_root_its_lab_session_was_created_in() {
    let fixture = Fixture::new();
    let resume = |runtime: NativeRuntime, session: &str| {
        let mut launch = fixture.launch(runtime, session);
        launch.session = NativeSessionMode::Resume {
            native_session: CLAUDE_SESSION.into(),
        };
        launch
    };
    let first = fixture.prepare(NativeRuntime::Claude);
    first
        .launch_parts(&fixture.launch(NativeRuntime::Claude, "session-a"))
        .unwrap();
    first
        .launch_parts(&resume(NativeRuntime::Claude, "session-a"))
        .unwrap();
    // The same root under another spelling is still the same root.
    if cfg!(windows) {
        fs::create_dir_all(fixture.home.join(".claude")).unwrap();
        let mut alias = fixture.request(NativeRuntime::Claude);
        alias.direct_root.as_mut().unwrap().source_root = fixture.home.join(".CLAUDE");
        prepare_native_profile(&alias, &NativeProfileConsent::default())
            .unwrap()
            .launch_parts(&resume(NativeRuntime::Claude, "session-a"))
            .unwrap();
    }
    // The environment now names another root: the registered native ID is
    // not in its history, so the resume is refused before anything is written.
    let moved = fixture.root.join("moved-config");
    let mut elsewhere = fixture.request(NativeRuntime::Claude);
    elsewhere.direct_root = Some(NativeSourceLocation {
        source_root: moved.clone(),
        global_config_file: Some(moved.join(".claude.json")),
    });
    let elsewhere = prepare_native_profile(&elsewhere, &NativeProfileConsent::default()).unwrap();
    let bridges = |root: &Path| {
        fs::read_dir(root.join("bridges"))
            .map(|entries| entries.count())
            .unwrap_or(0)
    };
    let support = fs::canonicalize(&fixture.support).unwrap();
    let count = bridges(&support);
    assert_eq!(
        elsewhere
            .launch_parts(&resume(NativeRuntime::Claude, "session-a"))
            .unwrap_err(),
        NativeProfileError::DirectRootChanged
    );
    assert_eq!(bridges(&support), count);
    // A session that never recorded its root, or another runtime's, is refused.
    assert_eq!(
        first
            .launch_parts(&resume(NativeRuntime::Claude, "session-unknown"))
            .unwrap_err(),
        NativeProfileError::DirectRootChanged
    );
    assert_eq!(
        fixture
            .prepare(NativeRuntime::Codex)
            .launch_parts(&resume(NativeRuntime::Codex, "session-a"))
            .unwrap_err(),
        NativeProfileError::DirectRootChanged
    );
    let binding = support.join("direct-sessions").join("session-corrupt.json");
    fs::write(&binding, "{").unwrap();
    assert_eq!(
        first
            .launch_parts(&resume(NativeRuntime::Claude, "session-corrupt"))
            .unwrap_err(),
        NativeProfileError::DirectRootChanged
    );
    // A new native session in the same Lab session starts in the current root
    // and is bound to it; the old root no longer resumes it.
    elsewhere
        .launch_parts(&fixture.launch(NativeRuntime::Claude, "session-a"))
        .unwrap();
    elsewhere
        .launch_parts(&resume(NativeRuntime::Claude, "session-a"))
        .unwrap();
    assert_eq!(
        first
            .launch_parts(&resume(NativeRuntime::Claude, "session-a"))
            .unwrap_err(),
        NativeProfileError::DirectRootChanged
    );
    assert!(!moved.exists(), "nothing is created in the user's root");
    // The binding needs a well-formed Lab session identity.
    for session in [None, Some(""), Some("a/b"), Some("a b")] {
        let mut launch = fixture.launch(NativeRuntime::Claude, "unused");
        launch.lab_session = session.map(Into::into);
        assert_eq!(
            first.launch_parts(&launch).unwrap_err(),
            NativeProfileError::InvalidSession
        );
    }
    let mut long = fixture.launch(NativeRuntime::Claude, "unused");
    long.lab_session = Some("s".repeat(129));
    assert_eq!(
        first.launch_parts(&long).unwrap_err(),
        NativeProfileError::InvalidSession
    );
}

#[test]
fn isolated_sources_ignore_a_direct_root_and_keep_their_private_home() {
    let fixture = Fixture::new();
    fixture.write(".claude/settings.json", "{}");
    let before = tree(&fixture.home);
    for runtime in [NativeRuntime::Claude, NativeRuntime::Codex] {
        let mut request = fixture.request(runtime);
        request.selection.source = NativeProfileSource::EnvironmentOnly;
        request.private_native_root = fixture.root.join(format!("isolated-{runtime:?}"));
        let profile = prepare_native_profile(&request, &NativeProfileConsent::default()).unwrap();
        assert_eq!(profile.native_config_root(), profile.private_native_root());
        let mut launch = fixture.launch(runtime, "ignored");
        launch.lab_session = None;
        let parts = profile.launch_parts(&launch).unwrap();
        let home_variable = match runtime {
            NativeRuntime::Claude => "CLAUDE_CONFIG_DIR",
            NativeRuntime::Codex => "CODEX_HOME",
        };
        assert!(names(&parts).iter().any(|name| name == home_variable));
        assert_eq!(parts.native_config_root, parts.private_native_root);
        assert!(!parts.private_native_root.join("direct-sessions").exists());
        let general = NativeCapabilities::for_runtime(runtime);
        assert_eq!(
            (parts.capabilities.fine, parts.capabilities.summary_only),
            (general.fine, general.summary_only),
            "the isolated adapter range is unchanged"
        );
    }
    assert_eq!(tree(&fixture.home), before);
}

/// CONFIG DESIGN §6.3: a Codex cold resume names the applied channel's
/// provider as a typed thread override (the app-server only skips restoring
/// the thread's stored provider/model when the request names one); a `-c`
/// configuration layer would not, so none is added.
#[test]
fn an_explicit_codex_provider_is_a_typed_thread_override_and_nothing_else() {
    let fixture = Fixture::new();
    fixture.write(
        ".codex/config.toml",
        "model = \"channel-model\"\nmodel_provider = \"prismlab\"\n\n[model_providers.prismlab]\nname = \"PrismLab\"\nbase_url = \"https://vendor.example/v1\"\nexperimental_bearer_token = \"synthetic-channel-key\"\n",
    );
    let profile = fixture.prepare(NativeRuntime::Codex);
    let session = "session-provider";
    let created = profile
        .launch_parts(&fixture.launch(NativeRuntime::Codex, session))
        .unwrap();
    assert!(!created.codex_thread_options.contains_key("modelProvider"));
    let mut resume = fixture.launch(NativeRuntime::Codex, session);
    resume.session = NativeSessionMode::Resume {
        native_session: "thread-provider".into(),
    };
    resume.model = Some("channel-model".into());
    resume.model_provider = Some("prismlab".into());
    let parts = profile.launch_parts(&resume).unwrap();
    assert_eq!(parts.codex_thread_options["modelProvider"], "prismlab");
    assert_eq!(parts.codex_thread_options["model"], "channel-model");
    let args = arguments(&parts);
    let launch = format!("{args:?} {:?}", parts.env);
    for absent in [
        "model_provider",
        "synthetic-channel-key",
        "vendor.example",
        "experimental_bearer_token",
    ] {
        assert!(!launch.contains(absent), "{absent} reached argv or env");
    }
    assert_eq!(
        args.iter().filter(|value| *value == "-c").count(),
        1,
        "only the Lab bridge override"
    );
    // Without a provider the thread keeps the native resolution.
    resume.model_provider = None;
    let native = profile.launch_parts(&resume).unwrap();
    assert!(!native.codex_thread_options.contains_key("modelProvider"));
    // Only a provider table name is accepted, and only for Codex.
    let long = "p".repeat(65);
    for invalid in ["", "has space", "https://vendor.example/v1", long.as_str()] {
        resume.model_provider = Some(invalid.into());
        assert_eq!(
            profile.launch_parts(&resume).unwrap_err(),
            NativeProfileError::InvalidModel,
            "{invalid}"
        );
    }
    let claude = fixture.prepare(NativeRuntime::Claude);
    let mut request = fixture.launch(NativeRuntime::Claude, "session-claude-provider");
    request.model_provider = Some("prismlab".into());
    assert_eq!(
        claude.launch_parts(&request).unwrap_err(),
        NativeProfileError::InvalidModel
    );
    assert!(
        !fixture
            .support
            .join("direct-sessions")
            .join("session-claude-provider.json")
            .exists(),
        "a refused launch binds no session"
    );
}
