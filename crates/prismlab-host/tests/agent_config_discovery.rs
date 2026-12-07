//! Discovery inspects injected synthetic files only. The explicit process probe
//! uses the existing deterministic channel fixture, never an Agent CLI.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use prismlab_host::{
    NativeProfileError, NativeRuntime,
    agent_config::{
        AgentEntry, CatalogPlatform, DiscoveredExecutable, DiscoveryDiagnostic,
        DiscoveryEnvironment, DiscoveryFileKind, DiscoveryFileSystem, DiscoveryStatus,
        ExecutableSearchError, LocalDiscoveryFileSystem, PathRule, builtin_catalog, discover_agent,
        discover_agent_with_filesystem, probe_discovered_version, resolve_catalog_executable,
        resolve_catalog_path,
    },
    resolve_native_executable,
};
use serde_json::json;

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "prismlab-discovery-{}-{time}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self { root }
    }

    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) -> PathBuf {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    fn write_exe(&self, path: &str) -> PathBuf {
        let mut pe = vec![0u8; 90];
        pe[..2].copy_from_slice(b"MZ");
        pe[60..64].copy_from_slice(&64u32.to_le_bytes());
        pe[64..68].copy_from_slice(b"PE\0\0");
        pe[70..72].copy_from_slice(&1u16.to_le_bytes());
        pe[84..86].copy_from_slice(&2u16.to_le_bytes());
        pe[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        let path = self.write(path, pe);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    fn env(&self) -> DiscoveryEnvironment {
        DiscoveryEnvironment {
            platform: CatalogPlatform::Windows,
            path: Vec::new(),
            home: Some(self.root.clone()),
            appdata: Some(self.root.join("appdata")),
            localappdata: Some(self.root.join("localappdata")),
            variables: BTreeMap::new(),
        }
    }

    fn npm(&self, directory: &str, package: &str, name: &str, bin: &str) -> PathBuf {
        let prefix = format!("{directory}/node_modules/{package}");
        self.write(
            &format!("{prefix}/package.json"),
            serde_json::to_vec(&json!({
                "name": package,
                "version": "7.8.9-fixture",
                "bin": {name: bin}
            }))
            .unwrap(),
        );
        self.write(
            &format!("{prefix}/{bin}"),
            b"synthetic script; not executed",
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn rule(template: &str) -> PathRule {
    PathRule {
        platform: CatalogPlatform::Any,
        alternatives: vec![template.into()],
    }
}

fn entry(id: &str) -> AgentEntry {
    let mut agent = builtin_catalog()
        .unwrap()
        .agents
        .into_iter()
        .find(|entry| entry.id == id)
        .unwrap();
    agent.config_paths.clear();
    agent.session_paths.clear();
    agent.extra_search_dirs.clear();
    agent
}

fn synthetic_entry() -> AgentEntry {
    let mut agent = entry("codex");
    agent.id = "synthetic".into();
    agent.executable_names = vec!["synthetic".into()];
    agent.identity_signals.npm_packages = vec!["@example/catalog-fixture".into()];
    agent.identity_signals.require_identity = false;
    agent.identity_signals.trusted_executable_dirs.clear();
    agent
}

#[test]
fn empty_injected_environment_never_falls_back_to_machine_environment() {
    let environment = DiscoveryEnvironment {
        platform: CatalogPlatform::Windows,
        ..DiscoveryEnvironment::default()
    };
    for agent in builtin_catalog().unwrap().agents {
        let found = discover_agent(&agent, &environment);
        assert_eq!(found.agent_id, agent.id);
        assert_eq!(found.status, DiscoveryStatus::NotFound, "{}", agent.id);
        assert!(found.executables.is_empty());
        assert!(found.traces.is_empty());
    }
}

#[test]
fn windows_suffix_order_preserves_native_then_cmd_and_deduplicates_ps1_entry() {
    let fixture = Fixture::new();
    let agent = synthetic_entry();
    let executable = fixture.write_exe("bin/synthetic.exe");
    let command = fixture.write("bin/synthetic.cmd", b"never execute this shim");
    fixture.write("bin/synthetic.ps1", b"throw 'must not run'");
    fixture.write_exe("bin/node.exe");
    let script = fixture.npm(
        "bin",
        "@example/catalog-fixture",
        "synthetic",
        "dist/main.js",
    );
    let mut environment = fixture.env();
    environment.path = vec![fixture.root.join("bin")];

    let found = discover_agent(&agent, &environment);
    assert_eq!(found.status, DiscoveryStatus::ExecutableFound);
    assert_eq!(found.executables.len(), 2);
    assert_eq!(
        found.executables[0].executable,
        fs::canonicalize(executable).unwrap()
    );
    assert_eq!(
        found.executables[1].executable,
        fs::canonicalize(script).unwrap()
    );
    assert_eq!(
        found.executables[1].discovered_path,
        fs::canonicalize(command).unwrap()
    );
    assert_eq!(
        found.executables[1].package_name.as_deref(),
        Some("@example/catalog-fixture")
    );
    assert_eq!(
        found.executables[1].package_version.as_deref(),
        Some("7.8.9-fixture")
    );
}

#[test]
fn npm_extensionless_node_launchers_are_found_without_executing_the_shim() {
    for (id, package, name) in [
        ("cline", "cline", "cline"),
        ("codebuddy", "@tencent-ai/codebuddy-code", "codebuddy"),
    ] {
        let fixture = Fixture::new();
        fixture.write(&format!("bin/{name}.cmd"), b"echo must-not-run");
        fixture.write(&format!("bin/{name}.ps1"), b"throw 'must-not-run'");
        let node = fixture.write_exe("bin/node.exe");
        let script = fixture.npm("bin", package, name, &format!("bin/{name}"));
        fs::write(
            &script,
            b"#!/usr/bin/env node\r\nthrow new Error('must-not-run');",
        )
        .unwrap();
        let mut environment = fixture.env();
        environment.path.push(fixture.root.join("bin"));
        let found = discover_agent(&entry(id), &environment);
        assert_eq!(found.status, DiscoveryStatus::ExecutableFound, "{id}");
        assert_eq!(found.executables.len(), 1);
        assert_eq!(
            found.executables[0].executable,
            fs::canonicalize(&script).unwrap()
        );
        assert_eq!(
            found.executables[0].node_executable,
            Some(fs::canonicalize(&node).unwrap())
        );
        // A later explicit selection of the displayed entry must keep the same launch contract.
        let selected =
            resolve_catalog_executable(&entry(id), &script, Some(&node), &environment).unwrap();
        assert_eq!(
            selected.node_executable,
            found.executables[0].node_executable
        );
    }
}

#[test]
fn extensionless_entries_require_a_bounded_plain_node_shebang_and_native_node() {
    for (header, expected) in [
        ("#!/usr/bin/env node\n", None),
        ("#!/usr/bin/node\n", None),
        ("#!/bin/node\n", None),
        ("#!/bin/sh\n", Some(DiscoveryDiagnostic::UnsupportedEntry)),
        (
            "#!/usr/bin/env python\n",
            Some(DiscoveryDiagnostic::UnsupportedEntry),
        ),
        (
            "#!/usr/bin/env node --eval evil\n",
            Some(DiscoveryDiagnostic::UnsupportedEntry),
        ),
        (
            "// #!/usr/bin/env node\n",
            Some(DiscoveryDiagnostic::UnsupportedEntry),
        ),
    ] {
        let fixture = Fixture::new();
        fixture.write("bin/synthetic.cmd", []);
        let script = fixture.npm("bin", "@example/catalog-fixture", "synthetic", "bin/agent");
        fs::write(script, format!("{header}do not execute")).unwrap();
        let mut environment = fixture.env();
        environment.path.push(fixture.root.join("bin"));
        let found = discover_agent(&synthetic_entry(), &environment);
        assert_eq!(found.status, DiscoveryStatus::Unknown);
        assert!(
            found
                .diagnostics
                .contains(&expected.unwrap_or(DiscoveryDiagnostic::NodeMissing))
        );
        fixture.write_exe("bin/node.exe");
        let found = discover_agent(&synthetic_entry(), &environment);
        assert_eq!(
            found.status == DiscoveryStatus::ExecutableFound,
            expected.is_none(),
            "{header}"
        );
    }
    let fixture = Fixture::new();
    fixture.write("bin/synthetic.cmd", []);
    fixture.write_exe("bin/node.exe");
    let script = fixture.npm("bin", "@example/catalog-fixture", "synthetic", "bin/agent");
    fs::write(script, format!("#!/usr/bin/env {}node\n", " ".repeat(256))).unwrap();
    let mut environment = fixture.env();
    environment.path.push(fixture.root.join("bin"));
    let found = discover_agent(&synthetic_entry(), &environment);
    assert_eq!(found.status, DiscoveryStatus::Unknown);
    assert!(
        found
            .diagnostics
            .contains(&DiscoveryDiagnostic::UnsupportedEntry)
    );
}

#[test]
fn canonical_dedup_keeps_distinct_installations_without_choosing_a_version() {
    let fixture = Fixture::new();
    let first = fixture.write_exe("one/synthetic.exe");
    let second = fixture.write_exe("two/synthetic.exe");
    let mut environment = fixture.env();
    environment.path = vec![
        fixture.root.join("one"),
        fixture.root.join("one/."),
        fixture.root.join("two"),
    ];
    let found = discover_agent(&synthetic_entry(), &environment);
    assert_eq!(found.executables.len(), 2);
    assert_eq!(
        found.executables[0].executable,
        fs::canonicalize(first).unwrap()
    );
    assert_eq!(
        found.executables[1].executable,
        fs::canonicalize(second).unwrap()
    );
}

#[test]
fn extra_search_directories_use_injected_home_and_appdata_not_host_paths() {
    let fixture = Fixture::new();
    let mut agent = synthetic_entry();
    agent.extra_search_dirs = vec![rule("{home}/.local/bin"), rule("{appdata}/npm")];
    fixture.write_exe(".local/bin/synthetic.exe");
    fixture.write_exe("appdata/npm/synthetic.exe");
    let found = discover_agent(&agent, &fixture.env());
    assert_eq!(found.status, DiscoveryStatus::ExecutableFound);
    assert_eq!(found.executables.len(), 2);
}

#[test]
fn environment_path_override_uses_first_valid_absolute_value_not_first_existing_path() {
    let fixture = Fixture::new();
    let mut agent = synthetic_entry();
    agent.config_paths = vec![PathRule {
        platform: CatalogPlatform::Any,
        alternatives: vec!["{env:FIXTURE_CONFIG}".into(), "{home}/fallback".into()],
    }];
    fs::create_dir(fixture.root.join("fallback")).unwrap();
    let mut environment = fixture.env();
    environment
        .variables
        .insert("FIXTURE_CONFIG".into(), fixture.root.join("missing"));
    assert_eq!(
        discover_agent(&agent, &environment).status,
        DiscoveryStatus::NotFound
    );
    environment
        .variables
        .insert("FIXTURE_CONFIG".into(), PathBuf::from("relative"));
    assert_eq!(
        discover_agent(&agent, &environment).status,
        DiscoveryStatus::TracesOnly
    );
}

#[test]
fn trace_directories_do_not_imply_an_executable_or_require_reading_settings() {
    let fixture = Fixture::new();
    let mut agent = synthetic_entry();
    agent.config_paths = vec![rule("{home}/config")];
    agent.session_paths = vec![rule("{home}/sessions")];
    fixture.write(
        "config/settings.json",
        b"invalid secret configuration; must not parse",
    );
    fs::create_dir(fixture.root.join("sessions")).unwrap();
    let mut environment = fixture.env();
    let found = discover_agent(&agent, &environment);
    assert_eq!(found.status, DiscoveryStatus::TracesOnly);
    assert!(found.executables.is_empty());
    assert_eq!(found.traces.len(), 2);
    fixture.write_exe("bin/synthetic.exe");
    environment.path.push(fixture.root.join("bin"));
    let found = discover_agent(&agent, &environment);
    assert_eq!(found.status, DiscoveryStatus::ExecutableFound);
    assert_eq!(found.traces.len(), 2);
    assert!(!format!("{found:?}").contains("invalid secret"));
}

#[test]
fn npm_name_mismatch_is_not_an_installed_agent_or_a_shell_fallback() {
    let fixture = Fixture::new();
    fixture.write("bin/synthetic.cmd", b"echo do-not-run > unexpected");
    fixture.write_exe("bin/node.exe");
    fixture.write(
        "bin/node_modules/@example/catalog-fixture/package.json",
        br#"{"name":"different-package","bin":{"synthetic":"main.js"}}"#,
    );
    let mut environment = fixture.env();
    environment.path.push(fixture.root.join("bin"));
    let found = discover_agent(&synthetic_entry(), &environment);
    assert!(found.executables.is_empty());
    assert_ne!(found.status, DiscoveryStatus::ExecutableFound);
    assert!(!fixture.root.join("unexpected").exists());
}

#[test]
fn official_package_identities_do_not_accept_similarly_named_third_party_agents() {
    // INSTALL_GUIDES.md §§7–9,11 is authoritative for package identity. These
    // synthetic layouts test the allowlist, not an installed package's launcher.
    assert!(entry("hermes").identity_signals.npm_packages.is_empty());
    for (id, name, package, metadata_name, accepted) in [
        ("hermes", "hermes", "hermes-agent", "hermes-agent", false),
        ("droid", "droid", "droid", "droid", true),
        ("droid", "droid", "droid", "unrelated-package", false),
        (
            "droid",
            "droid",
            "@factory-ai/cli",
            "@factory-ai/cli",
            false,
        ),
        (
            "droid",
            "droid",
            "@factory-ai/droid",
            "@factory-ai/droid",
            false,
        ),
        (
            "omp",
            "omp",
            "@oh-my-pi/pi-coding-agent",
            "@oh-my-pi/pi-coding-agent",
            true,
        ),
        ("omp", "omp", "omp", "omp", false),
    ] {
        let fixture = Fixture::new();
        fixture.write(&format!("bin/{name}.cmd"), b"unexecuted synthetic shim");
        fixture.write_exe("bin/node.exe");
        let script = fixture.npm("bin", package, name, "bin/agent.js");
        fixture.write(
            &format!("bin/node_modules/{package}/package.json"),
            serde_json::to_vec(&json!({
                "name": metadata_name,
                "bin": {name: "bin/agent.js"}
            }))
            .unwrap(),
        );
        let mut environment = fixture.env();
        environment.path.push(fixture.root.join("bin"));
        let found = discover_agent(&entry(id), &environment);
        if accepted {
            assert_eq!(
                found.status,
                DiscoveryStatus::ExecutableFound,
                "{id}: {package}"
            );
            assert_eq!(found.executables.len(), 1, "{id}: {package}");
            assert_eq!(found.executables[0].package_name.as_deref(), Some(package));
            assert_eq!(
                found.executables[0].executable,
                fs::canonicalize(script).unwrap()
            );
        } else {
            assert_ne!(
                found.status,
                DiscoveryStatus::ExecutableFound,
                "{id}: {package}"
            );
            assert!(found.executables.is_empty(), "{id}: {package}");
        }
    }
}

#[test]
fn npm_string_bin_and_declared_alias_are_resolved_without_parsing_the_shim() {
    for bin in [
        json!("dist/main.js"),
        json!({"other": "wrong.js", "synthetic": "dist/main.js"}),
    ] {
        let fixture = Fixture::new();
        fixture.write(
            "bin/synthetic.ps1",
            b"unparseable shim deliberately ignored",
        );
        fixture.write_exe("bin/node.exe");
        fixture.write("bin/node_modules/@example/catalog-fixture/dist/main.js", []);
        fixture.write(
            "bin/node_modules/@example/catalog-fixture/package.json",
            serde_json::to_vec(&json!({"name":"@example/catalog-fixture", "bin":bin})).unwrap(),
        );
        let mut environment = fixture.env();
        environment.path.push(fixture.root.join("bin"));
        let found = discover_agent(&synthetic_entry(), &environment);
        assert_eq!(found.status, DiscoveryStatus::ExecutableFound);
        assert_eq!(found.executables.len(), 1);
        assert!(found.executables[0].node_executable.is_some());
        assert!(found.executables[0].package_version.is_none());
    }
}

#[test]
fn npm_entry_must_not_escape_package_or_be_a_shell_file() {
    for bin in [
        "../outside.js",
        "/absolute.js",
        "run.cmd",
        "nested/../../outside.js",
    ] {
        let fixture = Fixture::new();
        fixture.write("bin/synthetic.cmd", []);
        fixture.write_exe("bin/node.exe");
        fixture.write(
            "bin/node_modules/@example/catalog-fixture/package.json",
            serde_json::to_vec(&json!({"name":"@example/catalog-fixture", "bin":bin})).unwrap(),
        );
        let mut environment = fixture.env();
        environment.path.push(fixture.root.join("bin"));
        assert!(
            discover_agent(&synthetic_entry(), &environment)
                .executables
                .is_empty()
        );
    }
}

#[test]
fn grok_requires_identity_and_a_trusted_installation_directory_can_supply_it() {
    let fixture = Fixture::new();
    let mut agent = entry("grok-build");
    agent.identity_signals.trusted_executable_dirs = vec![rule("{home}/.grok/bin")];
    fixture.write_exe("path/grok.exe");
    let mut environment = fixture.env();
    environment.path.push(fixture.root.join("path"));
    let unknown_name = discover_agent(&agent, &environment);
    assert!(unknown_name.executables.is_empty());
    assert_ne!(unknown_name.status, DiscoveryStatus::ExecutableFound);

    let trusted = fixture.write_exe(".grok/bin/grok.exe");
    agent.extra_search_dirs.push(rule("{home}/.grok/bin"));
    let found = discover_agent(&agent, &environment);
    assert_eq!(found.status, DiscoveryStatus::ExecutableFound);
    assert_eq!(found.executables.len(), 1);
    assert_eq!(
        found.executables[0].executable,
        fs::canonicalize(trusted).unwrap()
    );
}

struct DenyOne {
    denied: PathBuf,
}

impl DiscoveryFileSystem for DenyOne {
    fn file_kind(&self, path: &Path) -> io::Result<Option<DiscoveryFileKind>> {
        if path == self.denied {
            Err(io::ErrorKind::PermissionDenied.into())
        } else {
            LocalDiscoveryFileSystem.file_kind(path)
        }
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        LocalDiscoveryFileSystem.canonicalize(path)
    }

    fn read_package(&self, path: &Path) -> Result<Option<Vec<u8>>, ExecutableSearchError> {
        LocalDiscoveryFileSystem.read_package(path)
    }

    fn read_program_header(&self, path: &Path) -> Result<Vec<u8>, ExecutableSearchError> {
        LocalDiscoveryFileSystem.read_program_header(path)
    }
}

#[test]
fn permission_denial_is_unknown_not_not_found_and_contains_no_os_error_body() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.root.join("bin")).unwrap();
    let mut environment = fixture.env();
    environment.path.push(fixture.root.join("bin"));
    let filesystem = DenyOne {
        denied: fixture.root.join("bin/synthetic.exe"),
    };
    let found = discover_agent_with_filesystem(&synthetic_entry(), &environment, &filesystem);
    assert_eq!(found.status, DiscoveryStatus::Unknown);
    assert!(found.executables.is_empty());
    assert!(!found.diagnostics.is_empty());
}

#[test]
fn invalid_package_metadata_is_unknown_and_does_not_expose_input() {
    for document in [
        b"not-json-private-text".as_slice(),
        br#"["private-text"]"#,
        br#"{"name":"@example/catalog-fixture","bin":3}"#,
    ] {
        let fixture = Fixture::new();
        fixture.write("bin/synthetic.cmd", []);
        fixture.write(
            "bin/node_modules/@example/catalog-fixture/package.json",
            document,
        );
        let mut environment = fixture.env();
        environment.path.push(fixture.root.join("bin"));
        let found = discover_agent(&synthetic_entry(), &environment);
        assert_eq!(found.status, DiscoveryStatus::Unknown);
        assert!(found.executables.is_empty());
        assert!(!format!("{found:?}").contains("private-text"));
    }
}

#[test]
fn package_without_native_node_does_not_make_a_runnable_entry() {
    let fixture = Fixture::new();
    fixture.write("bin/synthetic.cmd", []);
    fixture.npm(
        "bin",
        "@example/catalog-fixture",
        "synthetic",
        "dist/main.js",
    );
    let mut environment = fixture.env();
    environment.path.push(fixture.root.join("bin"));
    let found = discover_agent(&synthetic_entry(), &environment);
    assert_eq!(found.status, DiscoveryStatus::Unknown);
    assert!(found.executables.is_empty());
    assert!(
        found
            .diagnostics
            .contains(&DiscoveryDiagnostic::NodeMissing)
    );
}

#[test]
fn relative_search_directories_are_ignored_and_platform_selects_suffixes() {
    let fixture = Fixture::new();
    fixture.write_exe("bin/synthetic");
    fixture.write_exe("bin/synthetic.exe");
    let mut environment = fixture.env();
    environment.platform = CatalogPlatform::Linux;
    environment.path = vec![PathBuf::from("relative"), fixture.root.join("bin")];
    let found = discover_agent(&synthetic_entry(), &environment);
    assert_eq!(found.executables.len(), 1);
    assert_eq!(
        found.executables[0].executable.file_name().unwrap(),
        "synthetic"
    );
}

#[test]
fn path_resolution_rejects_unsupported_roots_traversal_and_other_platforms() {
    let fixture = Fixture::new();
    let environment = fixture.env();
    for template in [
        "{unknown}/bin",
        "{home}../bin",
        "{home}/../bin",
        "{home}/nested/../../bin",
        "{home}/a\\b",
        "{home}/{env:BAD}",
        "plain/path",
        "{}",
        "{",
    ] {
        assert!(
            resolve_catalog_path(&rule(template), &environment).is_none(),
            "{template}"
        );
    }
    let platform = PathRule {
        platform: CatalogPlatform::Linux,
        alternatives: vec!["{home}/bin".into()],
    };
    assert!(resolve_catalog_path(&platform, &environment).is_none());
    assert_eq!(
        resolve_catalog_path(&rule("{localappdata}/bin"), &environment),
        Some(fixture.root.join("localappdata/bin"))
    );
}

#[test]
fn explicit_selection_allows_javascript_only_with_an_injected_native_node() {
    let fixture = Fixture::new();
    let script = fixture.write("agent.mjs", []);
    let node = fixture.write_exe("bin/node.exe");
    let environment = fixture.env();
    let agent = synthetic_entry();
    let resolved = resolve_catalog_executable(&agent, &script, Some(&node), &environment).unwrap();
    assert_eq!(
        resolved.executable,
        fs::canonicalize(script.clone()).unwrap()
    );
    assert_eq!(
        resolved.node_executable,
        Some(fs::canonicalize(node).unwrap())
    );
    assert_eq!(
        resolve_catalog_executable(&agent, &script, None, &environment).unwrap_err(),
        ExecutableSearchError::NodeMissing
    );
    assert_eq!(
        resolve_catalog_executable(&agent, Path::new("relative"), None, &environment).unwrap_err(),
        ExecutableSearchError::AbsolutePathRequired
    );
    let shell = fixture.write("shell.sh", []);
    assert_eq!(
        resolve_catalog_executable(&agent, &shell, None, &environment).unwrap_err(),
        ExecutableSearchError::UnsupportedExecutable
    );
}

#[test]
fn explicit_probe_uses_fixture_output_not_package_version() {
    let program = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples")
        .join(format!("channel_fixture{}", std::env::consts::EXE_SUFFIX));
    let candidate = DiscoveredExecutable {
        discovered_path: program.clone(),
        executable: program,
        node_executable: None,
        package_name: Some("synthetic".into()),
        package_version: Some("99.99.99".into()),
    };
    assert_eq!(
        probe_discovered_version(&candidate).unwrap(),
        "2.1.296 (Claude Code)"
    );

    let fixture = Fixture::new();
    let invalid = fixture.write("invalid.exe", b"not executable");
    let candidate = DiscoveredExecutable {
        discovered_path: invalid.clone(),
        executable: invalid,
        ..candidate
    };
    assert!(probe_discovered_version(&candidate).is_err());
}

#[test]
fn legacy_resolution_keeps_official_entrypoint_constraints_and_errors() {
    for (runtime, package, name, expected) in [
        (
            NativeRuntime::Codex,
            "@openai/codex",
            "codex",
            "bin/codex.js",
        ),
        (
            NativeRuntime::Claude,
            "@anthropic-ai/claude-code",
            "claude",
            "cli.js",
        ),
    ] {
        let fixture = Fixture::new();
        let shim = fixture.write(&format!("bin/{name}.cmd"), b"must not execute");
        let node = if cfg!(windows) {
            fixture.write_exe("bin/node.exe")
        } else {
            fixture.write_exe("bin/node")
        };
        let script = fixture.npm("bin", package, name, expected);
        let resolved = resolve_native_executable(runtime, &shim, Some(&node)).unwrap();
        assert_eq!(resolved.executable, fs::canonicalize(script).unwrap());
        assert!(
            resolved
                .runtime_version
                .unwrap()
                .contains("native version unprobed")
        );
        let renamed = fixture.write("bin/selected-entry.cmd", b"same official metadata");
        assert!(resolve_native_executable(runtime, &renamed, Some(&node)).is_ok());
        fixture.npm("bin", package, name, "different.js");
        assert_eq!(
            resolve_native_executable(runtime, &shim, Some(&node)).unwrap_err(),
            NativeProfileError::UnsupportedExecutable
        );
        assert_eq!(
            resolve_native_executable(runtime, Path::new("relative"), Some(&node)).unwrap_err(),
            NativeProfileError::AbsolutePathRequired
        );
        assert_eq!(
            resolve_native_executable(runtime, &fixture.root.join("missing.exe"), Some(&node))
                .unwrap_err(),
            NativeProfileError::ExecutableMissing
        );
    }
}

#[test]
fn antigravity_ignores_t3_managed_path_and_discovers_official_localappdata_bin() {
    let fixture = Fixture::new();
    let release = "0123456789abcdef0123456789abcdef";
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    let t3_root = format!(".t3/tools/antigravity-acp/win32-{arch}");
    fixture.write(
        &format!("{t3_root}/active.json"),
        serde_json::to_vec(&json!({ "releaseId": release })).unwrap(),
    );
    fixture.write(
        &format!("{t3_root}/versions/{release}/.install-complete.json"),
        br#"{"version":"1.5.14"}"#,
    );
    fixture.write_exe(&format!("{t3_root}/versions/{release}/agy.exe"));

    let antigravity = builtin_catalog()
        .unwrap()
        .get("antigravity")
        .unwrap()
        .clone();
    let environment = fixture.env();

    // `.t3/tools/antigravity-acp` must NEVER be discovered or prioritized.
    let without_official = discover_agent(&antigravity, &environment);
    assert_eq!(without_official.status, DiscoveryStatus::NotFound);
    assert!(without_official.executables.is_empty());

    // Official `{localappdata}/agy/bin/agy.exe` IS discovered.
    let official = fixture.write_exe("localappdata/agy/bin/agy.exe");
    let with_official = discover_agent(&antigravity, &environment);
    assert_eq!(with_official.status, DiscoveryStatus::ExecutableFound);
    assert_eq!(with_official.executables.len(), 1);
    assert_eq!(
        with_official.executables[0].executable,
        fs::canonicalize(official).unwrap()
    );
}
