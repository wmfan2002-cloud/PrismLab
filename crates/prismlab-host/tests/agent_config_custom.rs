use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use prismlab_host::agent_config::{
    AgentConfigError, CapabilityStatus, ConfigWriter, CustomAgentDiagnosticKind, IntegrationStatus,
    MAX_CUSTOM_AGENT_BYTES, MAX_CUSTOM_AGENT_FILES, builtin_catalog, load_custom_agents,
};
use serde_json::{Value, json};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "prismlab-custom-agent-{}-{time}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn write(&self, name: &str, id: &str) {
        fs::write(self.0.join(name), document(id).to_string()).unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn document(id: &str) -> Value {
    let mut entry =
        serde_json::to_value(builtin_catalog().unwrap().get("opencode").unwrap()).unwrap();
    entry["id"] = json!(id);
    json!({"schema_version":1,"agents":[entry]})
}

#[test]
fn missing_directory_is_empty_and_relative_or_file_roots_fail() {
    let fixture = Fixture::new();
    assert!(
        load_custom_agents(&fixture.0.join("missing"))
            .unwrap()
            .agents
            .is_empty()
    );
    assert_eq!(
        load_custom_agents(Path::new("relative")).unwrap_err(),
        AgentConfigError::UnsafePath
    );
    assert_eq!(
        load_custom_agents(&fixture.0.join("a/../b")).unwrap_err(),
        AgentConfigError::UnsafePath
    );
    fixture.write("file.json", "custom");
    assert_eq!(
        load_custom_agents(&fixture.0.join("file.json")).unwrap_err(),
        AgentConfigError::UnsafePath
    );
}

#[test]
fn broken_file_is_isolated_and_diagnostics_never_include_contents_or_full_paths() {
    let fixture = Fixture::new();
    fixture.write("good.JSON", "custom-good");
    fs::write(
        fixture.0.join("broken.json"),
        "{ synthetic-secret-private-input",
    )
    .unwrap();
    fs::write(fixture.0.join("README.txt"), "not an agent").unwrap();
    let loaded = load_custom_agents(&fixture.0).unwrap();
    assert_eq!(loaded.agents.len(), 1);
    assert_eq!(loaded.agents[0].id, "custom-good");
    assert_eq!(loaded.diagnostics.len(), 1);
    assert_eq!(loaded.diagnostics[0].file_name, "broken.json");
    assert_eq!(
        loaded.diagnostics[0].kind,
        CustomAgentDiagnosticKind::InvalidDocument
    );
    let diagnostics = format!("{:?}", loaded.diagnostics);
    assert!(!diagnostics.contains("synthetic-secret"));
    assert!(!diagnostics.contains(&fixture.0.to_string_lossy().to_string()));
}

#[test]
fn builtin_and_all_custom_id_collisions_are_rejected_not_first_file_wins() {
    let fixture = Fixture::new();
    fixture.write("first.json", "same");
    fixture.write("second.json", "same");
    fixture.write("builtin.json", "codex");
    fixture.write("unique.json", "unique");
    let loaded = load_custom_agents(&fixture.0).unwrap();
    assert_eq!(
        loaded
            .agents
            .iter()
            .map(|entry| entry.id.as_str())
            .collect::<Vec<_>>(),
        ["unique"]
    );
    assert_eq!(loaded.diagnostics.len(), 3);
    assert!(
        loaded
            .diagnostics
            .iter()
            .all(|item| item.kind == CustomAgentDiagnosticKind::IdConflict)
    );
}

#[test]
fn custom_capabilities_and_privileged_metadata_are_always_normalized() {
    let fixture = Fixture::new();
    let mut value = document("custom");
    value["agents"][0]["automatic_only"] = json!(false);
    value["agents"][0]["config_writer"] = json!("claude");
    value["agents"][0]["integration_status"] = json!("integrated");
    for (_, capability) in value["agents"][0]["capabilities"].as_object_mut().unwrap() {
        capability["status"] = json!("supported");
        capability["evidence"] = json!([]);
    }
    // Literal bypass arguments stay; process variables never come from agents.d.
    value["agents"][0]["control"]["auto_bypass"]["args"] = json!(["--yolo"]);
    value["agents"][0]["control"]["auto_bypass"]["env"] =
        json!([{"name":"NODE_OPTIONS","value":"--require=elsewhere.js"}]);
    fs::write(fixture.0.join("assertions.json"), value.to_string()).unwrap();
    let loaded = load_custom_agents(&fixture.0).unwrap();
    assert!(loaded.diagnostics.is_empty());
    let entry = &loaded.agents[0];
    assert!(entry.automatic_only);
    assert_eq!(entry.config_writer, ConfigWriter::None);
    assert_eq!(entry.integration_status, IntegrationStatus::NotIntegrated);
    for capability in [
        &entry.capabilities.coordinator,
        &entry.capabilities.worker,
        &entry.capabilities.exact_resume,
        &entry.capabilities.structured_events,
        &entry.capabilities.pre_execution_approval,
        &entry.capabilities.disable_all_tools,
        &entry.capabilities.model_override,
        &entry.capabilities.lab_tool_injection,
    ] {
        assert_eq!(capability.status, CapabilityStatus::Unknown);
        assert!(capability.evidence.is_empty());
    }
    let control = entry.control.as_ref().unwrap();
    assert_eq!(control.command, ["{exe}", "acp"]);
    let bypass = control.auto_bypass.as_ref().unwrap();
    assert_eq!(bypass.args, ["--yolo"]);
    assert!(bypass.env.is_empty());
    // A copy of the built-in OpenCode entry loads without its variable.
    let fixture = Fixture::new();
    fixture.write("copy.json", "opencode-copy");
    let loaded = load_custom_agents(&fixture.0).unwrap();
    assert!(loaded.diagnostics.is_empty());
    let bypass = loaded.agents[0]
        .control
        .as_ref()
        .unwrap()
        .auto_bypass
        .as_ref();
    assert!(bypass.unwrap().env.is_empty());
}

#[test]
fn custom_document_must_contain_exactly_one_validated_entry() {
    let fixture = Fixture::new();
    for (name, mutate) in [
        ("empty.json", 0),
        ("multiple.json", 1),
        ("version.json", 2),
        ("unknown.json", 3),
        ("command.json", 4),
        ("driver.json", 5),
    ] {
        let mut value = document("custom");
        match mutate {
            0 => value["agents"] = json!([]),
            1 => value["agents"] = json!([value["agents"][0].clone(), value["agents"][0].clone()]),
            2 => value["schema_version"] = json!(999),
            3 => value["agents"][0]["secret_input"] = json!("sensitive-bogus"),
            4 => value["agents"][0]["control"]["command"] = json!("powershell command"),
            5 => value["agents"][0]["control"]["driver"] = json!("shell"),
            _ => unreachable!(),
        }
        fs::write(fixture.0.join(name), value.to_string()).unwrap();
    }
    fixture.write("valid.json", "valid");
    let loaded = load_custom_agents(&fixture.0).unwrap();
    assert_eq!(loaded.agents.len(), 1);
    assert_eq!(loaded.diagnostics.len(), 6);
    assert!(
        loaded
            .diagnostics
            .iter()
            .all(|item| item.kind == CustomAgentDiagnosticKind::InvalidDocument)
    );
}

#[test]
fn oversized_custom_file_is_rejected_before_parsing_other_files_still_load() {
    let fixture = Fixture::new();
    fs::write(
        fixture.0.join("large.json"),
        vec![b' '; MAX_CUSTOM_AGENT_BYTES as usize + 1],
    )
    .unwrap();
    fixture.write("valid.json", "valid");
    let loaded = load_custom_agents(&fixture.0).unwrap();
    assert_eq!(loaded.agents.len(), 1);
    assert_eq!(
        loaded.diagnostics[0].kind,
        CustomAgentDiagnosticKind::FileTooLarge
    );
}

#[test]
fn directory_count_is_bounded_and_never_picks_an_arbitrary_subset() {
    let fixture = Fixture::new();
    for index in 0..MAX_CUSTOM_AGENT_FILES {
        fixture.write(&format!("{index:03}.json"), &format!("custom-{index}"));
    }
    assert_eq!(
        load_custom_agents(&fixture.0).unwrap().agents.len(),
        MAX_CUSTOM_AGENT_FILES
    );
    fs::write(
        fixture.0.join("overflow.txt"),
        "also counts toward enumeration budget",
    )
    .unwrap();
    let loaded = load_custom_agents(&fixture.0).unwrap();
    assert!(loaded.agents.is_empty());
    assert_eq!(loaded.diagnostics.len(), 1);
    assert_eq!(
        loaded.diagnostics[0].kind,
        CustomAgentDiagnosticKind::TooManyFiles
    );
    assert!(
        !loaded.diagnostics[0]
            .file_name
            .contains(std::path::MAIN_SEPARATOR)
    );
}

#[test]
fn directory_named_json_and_hardlinked_file_are_rejected() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.0.join("directory.json")).unwrap();
    let source = fixture.0.join("source.txt");
    fs::write(&source, document("custom").to_string()).unwrap();
    fs::hard_link(&source, fixture.0.join("hardlink.json")).unwrap();
    fixture.write("valid.json", "valid");
    let loaded = load_custom_agents(&fixture.0).unwrap();
    assert_eq!(loaded.agents.len(), 1);
    assert_eq!(loaded.diagnostics.len(), 2);
    assert!(
        loaded
            .diagnostics
            .iter()
            .all(|item| item.kind == CustomAgentDiagnosticKind::UnsafeOrUnreadableFile)
    );
}

#[cfg(any(windows, unix))]
#[test]
fn linked_custom_file_and_directory_root_are_rejected() {
    let fixture = Fixture::new();
    let actual = fixture.0.join("actual");
    let agents = fixture.0.join("agents");
    fs::create_dir(&actual).unwrap();
    fs::create_dir(&agents).unwrap();
    let source = actual.join("source.json");
    fs::write(&source, document("custom").to_string()).unwrap();
    let file_link = agents.join("link.json");
    let dir_link = fixture.0.join("linked-root");
    #[cfg(windows)]
    {
        // Windows directory junctions exercise the same reparse rejection
        // without requiring SeCreateSymbolicLinkPrivilege on this machine.
        directory_link(&actual, &file_link);
        directory_link(&agents, &dir_link);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(&source, &file_link).unwrap();
        symlink(&agents, &dir_link).unwrap();
    }
    let loaded = load_custom_agents(&agents).unwrap();
    assert!(loaded.agents.is_empty());
    assert_eq!(
        loaded.diagnostics[0].kind,
        CustomAgentDiagnosticKind::UnsafeOrUnreadableFile
    );
    assert_eq!(
        load_custom_agents(&dir_link).unwrap_err(),
        AgentConfigError::UnsafePath
    );
    #[cfg(windows)]
    {
        fs::remove_dir(&file_link).unwrap();
        fs::remove_dir(&dir_link).unwrap();
    }
    #[cfg(unix)]
    fs::remove_file(&dir_link).unwrap();
}

#[cfg(windows)]
fn directory_link(source: &Path, destination: &Path) {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    let symlink_err = match std::os::windows::fs::symlink_dir(source, destination) {
        Ok(()) => return,
        Err(err) => err,
    };
    let system_root =
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()));
    // Prefer `cmd.exe /D /C mklink /J` (no CLR/PowerShell startup overhead).
    // Paths remain inside the fixture and are passed as env vars, never interpolated.
    let mklink = Command::new(system_root.join("System32/cmd.exe"))
        .args(["/D", "/C"])
        .raw_arg(r#"mklink /J "%PRISMLAB_TEST_LINK%" "%PRISMLAB_TEST_LINK_SOURCE%""#)
        .env("PRISMLAB_TEST_LINK", destination)
        .env("PRISMLAB_TEST_LINK_SOURCE", source)
        .stdin(Stdio::null())
        .creation_flags(0x0800_0000)
        .output();
    if mklink.as_ref().is_ok_and(|out| out.status.success()) {
        return;
    }
    let powershell = system_root.join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let ps = Command::new(powershell)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", r#"
$ErrorActionPreference = 'Stop'
Import-Module ([System.IO.Path]::Combine($PSHOME, 'Modules\Microsoft.PowerShell.Management\Microsoft.PowerShell.Management.psd1')) -ErrorAction Stop
New-Item -ItemType Junction -Path $env:PRISMLAB_TEST_LINK -Target $env:PRISMLAB_TEST_LINK_SOURCE -ErrorAction Stop | Out-Null
"#])
        .env("PRISMLAB_TEST_LINK", destination)
        .env("PRISMLAB_TEST_LINK_SOURCE", source)
        .stdin(Stdio::null())
        .creation_flags(0x0800_0000)
        .output()
        .unwrap();
    assert!(
        ps.status.success(),
        "cannot create synthetic reparse point (symlink_dir={symlink_err}; mklink={mklink:?}; powershell_stderr={})",
        String::from_utf8_lossy(&ps.stderr)
    );
}
