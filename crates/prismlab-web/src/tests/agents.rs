use super::*;
use std::{
    fs,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-web-agents-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("agents.d")).unwrap();
        fs::create_dir_all(root.join("bin")).unwrap();
        Self(root)
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        assert_eq!(self.0.parent(), Some(std::env::temp_dir().as_path()));
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Minimal PE image header passing Windows executable verification without
/// running a real binary; executable mode bit set on Unix.
fn write_synthetic_executable(path: &Path) {
    let mut bytes = vec![0u8; 64 + 24 + 2];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
    bytes[64..68].copy_from_slice(b"PE\0\0");
    bytes[64 + 6..64 + 8].copy_from_slice(&1u16.to_le_bytes());
    bytes[64 + 20..64 + 22].copy_from_slice(&2u16.to_le_bytes());
    bytes[64 + 24..64 + 26].copy_from_slice(&0x20bu16.to_le_bytes());
    fs::write(path, bytes).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// A custom agents.d entry derived from the shipped OpenCode entry.
fn custom_entry(id: &str, edit: impl FnOnce(&mut Value)) -> Value {
    let mut entry =
        serde_json::to_value(builtin_catalog().unwrap().get("opencode").unwrap()).unwrap();
    entry["id"] = json!(id);
    entry["display_name"] = json!(format!("Custom {id}"));
    entry["executable_names"] = json!([id]);
    edit(&mut entry);
    json!({"schema_version": 1, "agents": [entry]})
}

#[test]
fn custom_entries_load_beside_the_builtin_catalog_and_report_bad_files() {
    let root = Root::new();
    fs::write(
        root.0.join("agents.d").join("mine.json"),
        custom_entry("my-acp", |entry| {
            entry["control"]["lab_tools"] = json!("none");
            entry["control"]["resume"] = json!("none");
        })
        .to_string(),
    )
    .unwrap();
    fs::write(root.0.join("agents.d").join("broken.json"), "{not json").unwrap();
    let home = root.0.join("home");
    let directory = AgentDirectory::load(Some(root.0.join("agents.d")), |name| match name {
        "PATH" => Some(root.0.join("bin").into_os_string()),
        "USERPROFILE" | "HOME" => Some(home.clone().into_os_string()),
        "CODEBUDDY_CONFIG_DIR" => Some(root.0.join("cb").into_os_string()),
        _ => None,
    });
    assert!(directory.custom("my-acp"));
    assert!(!directory.custom("opencode"));
    assert_eq!(
        directory.display_name(&AgentRuntime::parse("my-acp").unwrap()),
        "Custom my-acp"
    );
    assert_eq!(
        directory.display_name(&AgentRuntime::parse("gone").unwrap()),
        "gone"
    );
    assert_eq!(directory.display_name(&AgentRuntime::Claude), "Claude Code");
    // The record root of a resume check is part of the trusted environment.
    assert_eq!(
        directory
            .environment()
            .variables
            .get("CODEBUDDY_CONFIG_DIR"),
        Some(&root.0.join("cb"))
    );
    assert_eq!(directory.environment().home.as_ref(), Some(&home));
    let listing = directory.runtimes();
    assert_eq!(
        listing["diagnostics"],
        json!([{"file_name":"broken.json","code":"invalid_document"}])
    );
    let items = listing["items"].as_array().unwrap();
    let builtin_count = builtin_catalog().unwrap().agents.len();
    assert_eq!(items.len(), builtin_count + 1);
    let mine = items
        .iter()
        .find(|item| item["runtime"] == "my-acp")
        .unwrap();
    assert_eq!(mine["custom"], true);
    // Custom entries cannot attest capabilities, and without Lab tools an
    // Agent only executes.
    assert_eq!(mine["roles"], json!(["executor"]));
    assert_eq!(mine["exact_resume"], false);
    assert_eq!(mine["integration_status"], "not_integrated");
    assert!(
        mine["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["status"] == "unknown")
    );
    assert_eq!(mine["detection"]["status"], "missing");
    assert_eq!(mine["detection"]["code"], "catalog_executable_missing");
    // A missing directory or unreadable custom root keeps the built-ins.
    let fallback = AgentDirectory::load(Some(root.0.join("absent")), |_| None);
    assert_eq!(
        fallback.runtimes()["items"].as_array().unwrap().len(),
        builtin_count
    );
    let relative = AgentDirectory::load(Some(PathBuf::from("relative")), |_| None);
    assert_eq!(
        relative.runtimes()["items"].as_array().unwrap().len(),
        builtin_count
    );
}

#[test]
fn listing_shows_detection_launch_state_roles_modes_and_version_evidence() {
    let root = Root::new();
    let suffix = std::env::consts::EXE_SUFFIX;
    write_synthetic_executable(&root.0.join("bin").join(format!("kimi{suffix}")));
    write_synthetic_executable(&root.0.join("bin").join(format!("claude{suffix}")));
    if cfg!(windows) {
        fs::write(root.0.join("bin").join("droid.ps1"), b"never-run").unwrap();
        // An npm install with package metadata gives a comparable version.
        let package = root
            .0
            .join("bin")
            .join("node_modules")
            .join("@google")
            .join("gemini-cli");
        fs::create_dir_all(package.join("dist")).unwrap();
        fs::write(
            package.join("package.json"),
            br#"{"name":"@google/gemini-cli","version":"0.65.0","bin":{"gemini":"dist/index.js"}}"#,
        )
        .unwrap();
        fs::write(package.join("dist").join("index.js"), b"").unwrap();
        fs::write(root.0.join("bin").join("gemini.cmd"), b"@echo never-run").unwrap();
        write_synthetic_executable(&root.0.join("bin").join("node.exe"));
    }
    let directory = AgentDirectory::with(
        builtin_catalog().unwrap(),
        DiscoveryEnvironment {
            path: vec![root.0.join("bin")],
            ..DiscoveryEnvironment::default()
        },
    );
    let listing = directory.runtimes();
    let item = |id: &str| {
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["runtime"] == id)
            .unwrap()
            .clone()
    };
    let kimi = item("kimi");
    assert_eq!(kimi["launch"]["state"], "launchable");
    assert_eq!(kimi["launch"]["verified"], true);
    assert_eq!(kimi["integration_status"], "integrated");
    assert_eq!(kimi["detection"]["status"], "found");
    assert_eq!(kimi["detection"]["count"], 1);
    assert_eq!(kimi["detection"]["version"], Value::Null);
    assert_eq!(kimi["roles"], json!(["coordinator", "executor"]));
    assert_eq!(kimi["modes"]["automatic"], true);
    assert_eq!(kimi["modes"]["fine"], true);
    assert_eq!(kimi["modes"]["summary_only"], false);
    assert_eq!(kimi["model_arguments"], false);
    assert_eq!(kimi["model_selection"], "session_config");
    assert_eq!(kimi["exact_resume"], true);
    assert_eq!(kimi["driver"], "acp");
    // No installed version known: no claim either way.
    assert!(
        kimi["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["version_verified"].is_null())
    );
    let claude = item("claude");
    assert_eq!(claude["launch"]["state"], "dedicated");
    assert_eq!(claude["detection"]["status"], "found");
    assert_eq!(claude["modes"]["fine"], true);
    assert_eq!(claude["model_arguments"], true);
    assert_eq!(claude["model_selection"], "arguments");
    let pi = item("pi");
    assert_eq!(pi["launch"]["state"], "launchable");
    assert_eq!(pi["launch"]["verified"], true);
    assert_eq!(pi["driver"], "pi_rpc");
    assert_eq!(pi["integration_status"], "integrated");
    assert_eq!(pi["roles"], json!(["coordinator", "executor"]));
    assert_eq!(pi["modes"]["automatic"], true);
    assert_eq!(pi["modes"]["fine"], true);
    assert_eq!(pi["modes"]["summary_only"], false);
    assert_eq!(pi["model_arguments"], true);
    assert_eq!(pi["exact_resume"], true);
    let agy = item("antigravity");
    assert_eq!(agy["launch"]["state"], "launchable");
    assert_eq!(agy["launch"]["verified"], false);
    assert_eq!(agy["roles"], json!(["coordinator", "executor"]));
    assert_eq!(agy["model_selection"], "session_config");
    assert_eq!(agy["model_resume"], Value::Null);
    assert_eq!(agy["modes"]["fine"], true);
    assert_eq!(agy["modes"]["summary_only"], false);
    assert_eq!(item("codex")["detection"]["status"], "missing");
    assert_eq!(item("codex")["detection"]["code"], Value::Null);
    if cfg!(windows) {
        let droid = item("droid");
        assert_eq!(droid["detection"]["status"], "unusable");
        assert_eq!(droid["detection"]["code"], "catalog_powershell_shim_only");
        let gemini = item("gemini");
        assert_eq!(gemini["detection"]["version"], "0.65.0");
        assert_eq!(gemini["detection"]["version_source"], "package_json");
        assert_eq!(gemini["model_arguments"], true);
        let approval = gemini["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["key"] == "pre_execution_approval")
            .unwrap()
            .clone();
        assert_eq!(approval["status"], "unknown");
        assert_eq!(approval["verified"], false);
        assert_eq!(approval["version_verified"], false);
        assert_eq!(approval["versions"], json!([]));
        assert!(
            gemini["notices"]
                .as_array()
                .is_some_and(|items| !items.is_empty())
        );
    }
    // The startup constructor reads agents.d only with a user-level root.
    let config = Config {
        workspace: root.0.join("w"),
        private_state: root.0.join("p"),
        project: prismlab_domain::ProjectId::new("p").unwrap(),
        web_dir: root.0.join("web"),
        port: 0,
        ready_file: None,
        parent_stdin: false,
        agent_config_root: None,
    };
    assert!(!AgentDirectory::from_startup(&config).custom("my-acp"));
}

#[cfg(windows)]
#[test]
fn dedicated_runtime_keeps_detection_errors_instead_of_claiming_it_is_missing() {
    let root = Root::new();
    let package = root.0.join("bin/node_modules/@openai/codex");
    fs::create_dir_all(package.join("bin")).unwrap();
    fs::write(
        package.join("package.json"),
        br#"{"name":"@openai/codex","bin":{"codex":"bin/codex.js"}}"#,
    )
    .unwrap();
    fs::write(package.join("bin/codex.js"), b"never executed").unwrap();
    fs::write(root.0.join("bin/codex.cmd"), b"never executed").unwrap();
    let directory = AgentDirectory::with(
        builtin_catalog().unwrap(),
        DiscoveryEnvironment {
            path: vec![root.0.join("bin")],
            ..DiscoveryEnvironment::default()
        },
    );
    let view = directory.runtime_view(builtin_catalog().unwrap().get("codex").unwrap());
    assert_eq!(view["detection"]["status"], "unusable");
    assert_eq!(view["detection"]["code"], "catalog_node_missing");
}

#[test]
#[cfg(windows)]
fn kimi_version_evidence_matches_only_the_real_tested_version() {
    let root = Root::new();
    let package = root.0.join("bin/node_modules/@moonshot-ai/kimi-code");
    fs::create_dir_all(package.join("dist")).unwrap();
    fs::write(package.join("dist/index.js"), b"").unwrap();
    fs::write(root.0.join("bin/kimi.cmd"), b"@echo never-run").unwrap();
    write_synthetic_executable(&root.0.join("bin/node.exe"));
    let catalog = builtin_catalog().unwrap();
    let kimi = catalog.get("kimi").unwrap().clone();
    let directory = AgentDirectory::with(
        catalog,
        DiscoveryEnvironment {
            path: vec![root.0.join("bin")],
            ..DiscoveryEnvironment::default()
        },
    );
    for (version, matched) in [("2.2.0", true), ("2.2.1", false)] {
        fs::write(package.join("package.json"), json!({"name":"@moonshot-ai/kimi-code","version":version,"bin":{"kimi":"dist/index.js"}}).to_string()).unwrap();
        let view = directory.runtime_view(&kimi);
        assert_eq!(view["detection"]["version"], version);
        assert_eq!(view["launch"]["verified"], true);
        assert_eq!(view["modes"]["fine"], true);
        for capability in view["capabilities"].as_array().unwrap() {
            let tested = matches!(
                capability["key"].as_str(),
                Some(
                    "coordinator"
                        | "worker"
                        | "exact_resume"
                        | "structured_events"
                        | "lab_tool_injection"
                )
            );
            assert_eq!(capability["verified"], tested);
            assert_eq!(capability["version_verified"], tested && matched);
            assert_eq!(
                capability["versions"],
                if tested { json!(["2.2.0"]) } else { json!([]) }
            );
        }
    }
}

#[test]
fn capability_views_separate_declared_support_from_real_test_and_version_matches() {
    use prismlab_host::agent_config::{CapabilityStatus, CatalogEvidence, EvidenceKind};
    let evidence = |kind, version: Option<&str>| CatalogEvidence {
        kind,
        version: version.map(str::to_owned),
        date: "2026-10-24".into(),
        reference: "synthetic-test-reference".into(),
    };
    let mut entry = builtin_catalog().unwrap().get("gemini").unwrap().clone();
    entry.capabilities.coordinator = CapabilityAssessment {
        status: CapabilityStatus::Supported,
        evidence: vec![
            evidence(EvidenceKind::Help, Some("1.0.0")),
            evidence(EvidenceKind::Initialize, Some("1.0.0")),
        ],
    };
    entry.capabilities.worker = CapabilityAssessment {
        status: CapabilityStatus::Supported,
        evidence: vec![evidence(EvidenceKind::Test, Some("1.0.0"))],
    };
    let directory =
        AgentDirectory::with(builtin_catalog().unwrap(), DiscoveryEnvironment::default());
    let unknown = directory.runtime_view(&entry);
    let capability = |view: &Value, name: &str| {
        view["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["key"] == name)
            .unwrap()
            .clone()
    };
    let coordinator = capability(&unknown, "coordinator");
    assert_eq!(coordinator["status"], "supported");
    assert_eq!(coordinator["verified"], false);
    assert_eq!(coordinator["versions"], json!([]));
    assert!(coordinator["version_verified"].is_null());
    let worker = capability(&unknown, "worker");
    assert_eq!(worker["verified"], true);
    assert_eq!(worker["versions"], json!(["1.0.0"]));
    assert!(worker["version_verified"].is_null());
    let raw_before = json!(entry);
    let dto = catalog_entry_view(&entry);
    assert_eq!(dto["capabilities"]["coordinator"]["verified"], false);
    assert_eq!(dto["capabilities"]["worker"]["verified"], true);
    assert_eq!(dto["control"], raw_before["control"]);
    assert!(
        json!(entry)["capabilities"]["worker"]
            .get("verified")
            .is_none()
    );

    #[cfg(windows)]
    {
        let root = Root::new();
        let package = root.0.join("bin/node_modules/@google/gemini-cli");
        fs::create_dir_all(package.join("dist")).unwrap();
        fs::write(package.join("dist/index.js"), b"").unwrap();
        fs::write(root.0.join("bin/gemini.cmd"), b"@echo never-run").unwrap();
        write_synthetic_executable(&root.0.join("bin/node.exe"));
        let directory = AgentDirectory::with(
            builtin_catalog().unwrap(),
            DiscoveryEnvironment {
                path: vec![root.0.join("bin")],
                ..DiscoveryEnvironment::default()
            },
        );
        for (version, matched) in [("1.0.0", true), ("1.0.1", false)] {
            fs::write(package.join("package.json"), json!({"name":"@google/gemini-cli","version":version,"bin":{"gemini":"dist/index.js"}}).to_string()).unwrap();
            let view = directory.runtime_view(&entry);
            assert_eq!(view["detection"]["version"], version);
            assert_eq!(capability(&view, "worker")["version_verified"], matched);
            assert_eq!(capability(&view, "coordinator")["version_verified"], false);
            assert_eq!(capability(&view, "coordinator")["verified"], false);
        }
    }
}

fn model_choices(default: &str) -> NativeModelChoices {
    NativeModelChoices {
        items: Vec::new(),
        default_model: Some(default.into()),
        default_thinking: None,
        notices: Vec::new(),
        controls: None,
    }
}

#[test]
fn runtime_invalidations_publish_only_monotonic_agent_generation() {
    let directory =
        AgentDirectory::with(builtin_catalog().unwrap(), DiscoveryEnvironment::default());
    let bus = directory.events();
    directory.invalidate_runtimes_cache();
    directory.invalidate_runtimes_cache();
    assert_eq!(
        bus.recorded("agents"),
        vec![json!({"generation":1}), json!({"generation":2})]
    );
}

#[test]
fn executable_caches_keep_read_only_results_until_invalidation_or_force_refresh() {
    let root = Root::new();
    let directory = AgentDirectory::with(
        builtin_catalog().unwrap(),
        DiscoveryEnvironment {
            path: vec![root.0.join("bin")],
            ..DiscoveryEnvironment::default()
        },
    );
    let entry = directory.entry("claude").unwrap();
    assert!(directory.catalog_executables_cached(entry).is_err());
    assert!(
        directory
            .native_executable_cached(NativeRuntime::Claude)
            .is_err()
    );
    let executable = root
        .0
        .join("bin")
        .join(format!("claude{}", std::env::consts::EXE_SUFFIX));
    write_synthetic_executable(&executable);
    // Negative results are cached as well: repeated listing never rescans.
    assert!(directory.catalog_executables_cached(entry).is_err());
    assert!(
        directory
            .native_executable_cached(NativeRuntime::Claude)
            .is_err()
    );
    directory.invalidate_runtimes_cache();
    assert!(directory.catalog_executables_cached(entry).is_ok());
    assert!(
        directory
            .native_executable_cached(NativeRuntime::Claude)
            .is_ok()
    );
    assert_eq!(directory.read_cache_scan_counts().0, 4);
    fs::remove_file(executable).unwrap();
    assert!(directory.catalog_executables_cached(entry).is_ok());
    assert!(
        directory
            .native_executable_cached(NativeRuntime::Claude)
            .is_ok()
    );
    // Explicit launch/probe resolvers still observe the deletion immediately.
    assert!(
        discover_native_executable_in(NativeRuntime::Claude, &directory.environment()).is_err()
    );
    directory.runtimes_cached(true);
    assert!(directory.catalog_executables_cached(entry).is_err());
    assert!(
        directory
            .native_executable_cached(NativeRuntime::Claude)
            .is_err()
    );
    assert_eq!(directory.read_cache_scan_counts().0, 6);
}

#[test]
fn model_cache_separates_roots_expires_and_follows_directory_generation() {
    let root = Root::new();
    let directory =
        AgentDirectory::with(builtin_catalog().unwrap(), DiscoveryEnvironment::default());
    let scans = AtomicU64::new(0);
    let read = || {
        let next = scans.fetch_add(1, Ordering::SeqCst) + 1;
        model_choices(&next.to_string())
    };
    let model = || {
        directory
            .models_cached("antigravity", &root.0, None, read)
            .default_model
    };
    assert_eq!(model().as_deref(), Some("1"));
    assert_eq!(model().as_deref(), Some("1"));
    directory.models_cached("antigravity", &root.0.join("other"), None, read);
    directory.models_cached("antigravity", &root.0, Some(&root.0.join("private")), read);
    directory.models_cached("claude", &root.0, None, read);
    assert_eq!(scans.load(Ordering::SeqCst), 4);
    let key = ("antigravity".to_owned(), root.0.clone(), None);
    let cell = directory.runtimes_cache.lock().unwrap().models[&key].clone();
    cell.lock().unwrap().as_mut().unwrap().cached_at = Instant::now() - RUNTIMES_CACHE_TTL;
    assert_eq!(model().as_deref(), Some("5"));
    directory.invalidate_runtimes_cache();
    assert_eq!(model().as_deref(), Some("6"));
    directory.runtimes_cached(true);
    assert_eq!(model().as_deref(), Some("7"));
}

#[test]
fn manual_executable_changes_invalidate_executable_and_model_caches() {
    let root = Root::new();
    let mut directory =
        AgentDirectory::with(builtin_catalog().unwrap(), DiscoveryEnvironment::default());
    directory.load_manual_executable_paths(root.0.join("paths.json"));
    let scans = AtomicU64::new(0);
    let model = || {
        directory.models_cached("claude", &root.0, None, || {
            model_choices(&scans.fetch_add(1, Ordering::SeqCst).to_string())
        })
    };
    let entry = directory.entry("claude").unwrap();
    assert!(directory.catalog_executables_cached(entry).is_err());
    assert!(
        directory
            .native_executable_cached(NativeRuntime::Claude)
            .is_err()
    );
    model();
    let executable = root
        .0
        .join(format!("claude{}", std::env::consts::EXE_SUFFIX));
    write_synthetic_executable(&executable);
    directory
        .save_manual_executable_path("claude", &executable)
        .unwrap();
    assert!(directory.catalog_executables_cached(entry).is_ok());
    let resolved = directory
        .native_executable_cached(NativeRuntime::Claude)
        .unwrap();
    assert_eq!(resolved.executable, fs::canonicalize(&executable).unwrap());
    assert_eq!(
        discover_native_executable_in(NativeRuntime::Claude, &directory.environment()).unwrap(),
        resolved,
    );
    model();
    assert!(directory.clear_manual_executable_path("claude").unwrap());
    assert!(directory.catalog_executables_cached(entry).is_err());
    assert!(
        directory
            .native_executable_cached(NativeRuntime::Claude)
            .is_err()
    );
    model();
    assert_eq!(scans.load(Ordering::SeqCst), 3);
}

#[test]
fn manual_native_paths_remain_authoritative_for_fresh_and_cached_reads() {
    for (id, runtime) in [
        ("claude", NativeRuntime::Claude),
        ("codex", NativeRuntime::Codex),
    ] {
        let root = Root::new();
        let fallback = root
            .0
            .join("bin")
            .join(format!("{id}{}", std::env::consts::EXE_SUFFIX));
        write_synthetic_executable(&fallback);
        let manual = root
            .0
            .join(format!("chosen-{id}{}", std::env::consts::EXE_SUFFIX));
        write_synthetic_executable(&manual);
        let mut directory = AgentDirectory::with(
            builtin_catalog().unwrap(),
            DiscoveryEnvironment {
                path: vec![root.0.join("bin")],
                ..Default::default()
            },
        );
        directory.load_manual_executable_paths(root.0.join("paths.json"));
        directory.save_manual_executable_path(id, &manual).unwrap();
        let selected = directory.native_executable_cached(runtime).unwrap();
        assert_eq!(selected.executable, fs::canonicalize(&manual).unwrap());
        fs::remove_file(&manual).unwrap();
        assert_eq!(
            directory.native_executable_cached(runtime).unwrap(),
            selected
        );
        assert_eq!(
            discover_native_executable_in(runtime, &directory.environment()),
            Err(NativeProfileError::ExecutableMissing),
        );
        directory.invalidate_runtimes_cache();
        assert_eq!(
            directory.native_executable_cached(runtime),
            Err(NativeProfileError::ExecutableMissing)
        );
        directory.clear_manual_executable_path(id).unwrap();
        assert_eq!(
            directory
                .native_executable_cached(runtime)
                .unwrap()
                .executable,
            fs::canonicalize(fallback).unwrap()
        );
    }
}

#[test]
fn concurrent_model_reads_share_one_scan_and_invalidated_scan_retries() {
    use std::sync::{Barrier, mpsc};
    let root = Root::new();
    let directory = Arc::new(AgentDirectory::with(
        builtin_catalog().unwrap(),
        DiscoveryEnvironment::default(),
    ));
    let start = Arc::new(Barrier::new(5));
    let scans = Arc::new(AtomicU64::new(0));
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let (directory, start, scans, workspace) = (
                directory.clone(),
                start.clone(),
                scans.clone(),
                root.0.clone(),
            );
            std::thread::spawn(move || {
                start.wait();
                directory
                    .models_cached("claude", &workspace, None, || {
                        scans.fetch_add(1, Ordering::SeqCst);
                        model_choices("shared")
                    })
                    .default_model
            })
        })
        .collect();
    start.wait();
    for handle in handles {
        assert_eq!(handle.join().unwrap().as_deref(), Some("shared"));
    }
    assert_eq!(scans.load(Ordering::SeqCst), 1);
    directory.invalidate_runtimes_cache();
    let (began_tx, began_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    let reader = directory.clone();
    let workspace = root.0.clone();
    let handle = std::thread::spawn(move || {
        let count = AtomicU64::new(0);
        reader
            .models_cached("claude", &workspace, None, || {
                if count.fetch_add(1, Ordering::SeqCst) == 0 {
                    began_tx.send(()).unwrap();
                    resume_rx.recv().unwrap();
                    model_choices("obsolete")
                } else {
                    model_choices("current")
                }
            })
            .default_model
    });
    began_rx.recv().unwrap();
    directory.invalidate_runtimes_cache();
    resume_tx.send(()).unwrap();
    assert_eq!(handle.join().unwrap().as_deref(), Some("current"));
    assert_eq!(
        directory
            .models_cached("claude", &root.0, None, || panic!("cached"))
            .default_model
            .as_deref(),
        Some("current")
    );
}

#[test]
fn configured_model_disk_fallback_is_cached_per_workspace() {
    let root = Root::new();
    let workspace = root.0.join("workspace");
    let private = root.0.join("codex");
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&private).unwrap();
    fs::write(private.join("config.toml"), "model = \"first-model\"\n").unwrap();
    let directory =
        AgentDirectory::with(builtin_catalog().unwrap(), DiscoveryEnvironment::default());
    let entry = directory.entry("codex").unwrap();
    let read =
        || crate::models::configured_models(&directory, entry, &workspace, Some(private.clone()));
    assert_eq!(read().default_model.as_deref(), Some("first-model"));
    fs::write(private.join("config.toml"), "model = \"second-model\"\n").unwrap();
    assert_eq!(read().default_model.as_deref(), Some("first-model"));
    directory.invalidate_runtimes_cache();
    assert_eq!(read().default_model.as_deref(), Some("second-model"));
}
