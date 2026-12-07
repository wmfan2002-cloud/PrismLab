//! Pi extension generation and MCP-name checks use only synthetic private files.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use prismlab_host::{
    NativeProfileError, check_pi_bridge_conflicts, pi_bridge_extension, write_pi_bridge_extension,
};
use serde_json::{Value, json};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "prismlab-pi-bridge-{}-{now}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn executable(&self) -> PathBuf {
        // Generation is pure: this virtual path is never executed or inspected.
        self.0.join("bridge unicode-桥\"name.exe")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn extension_uses_one_argv_command_and_environment_references_without_credentials() {
    let fixture = Fixture::new();
    let text = pi_bridge_extension(&fixture.executable()).unwrap();
    let prefix = "export default function (pi) {\n  pi.registerMcpServer(\"prismlab\", ";
    let config: Value = serde_json::from_str(
        text.strip_prefix(prefix)
            .unwrap()
            .strip_suffix(");\n}\n")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        config,
        json!({
            "command": fixture.executable(),
            "args": [],
            "env": {
                "PRISMLAB_BRIDGE_URL": "${PRISMLAB_BRIDGE_URL}",
                "PRISMLAB_BRIDGE_TOKEN": "${PRISMLAB_BRIDGE_TOKEN}"
            },
            "exposure": "direct",
            "description": "PrismLab collaboration tools for this Lab session"
        })
    );
    for forbidden in [
        "synthetic-secret",
        "Bearer",
        "--token",
        "--endpoint",
        "http://",
        "process.env",
    ] {
        assert!(
            !text.contains(forbidden),
            "unexpected credential or endpoint value"
        );
    }
    assert!(!fixture.executable().exists());
}

#[test]
fn pure_extension_rejects_relative_traversal_and_control_characters() {
    let fixture = Fixture::new();
    for path in [PathBuf::from("bridge.exe"), fixture.0.join("../bridge.exe")] {
        assert_eq!(
            pi_bridge_extension(&path),
            Err(NativeProfileError::AbsolutePathRequired)
        );
    }
    assert_eq!(
        pi_bridge_extension(&fixture.0.join("bad\nbridge.exe")),
        Err(NativeProfileError::InvalidBridge)
    );
}

#[test]
fn create_new_extension_is_private_and_never_replaces_an_existing_file() {
    let fixture = Fixture::new();
    let private = fixture.0.join("private");
    fs::create_dir(&private).unwrap();
    let path = private.join("prismlab.ts");
    let expected = pi_bridge_extension(&fixture.executable()).unwrap();
    write_pi_bridge_extension(&private, &path, &fixture.executable()).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    fs::write(&path, "user changed this extension").unwrap();
    assert_eq!(
        write_pi_bridge_extension(&private, &path, &fixture.executable()),
        Err(NativeProfileError::Io(std::io::ErrorKind::AlreadyExists))
    );
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "user changed this extension"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn extension_destination_must_stay_inside_an_existing_private_root() {
    let fixture = Fixture::new();
    let root = fixture.0.join("private");
    let sibling = fixture.0.join("private-sibling");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&sibling).unwrap();
    for path in [fixture.0.join("outside.ts"), sibling.join("outside.ts")] {
        assert_eq!(
            write_pi_bridge_extension(&root, &path, &fixture.executable()),
            Err(NativeProfileError::PathOverlap)
        );
        assert!(!path.exists());
    }
    assert_eq!(
        write_pi_bridge_extension(
            Path::new("relative"),
            &root.join("a.ts"),
            &fixture.executable()
        ),
        Err(NativeProfileError::AbsolutePathRequired)
    );
    assert_eq!(
        write_pi_bridge_extension(&root, Path::new("a.ts"), &fixture.executable()),
        Err(NativeProfileError::AbsolutePathRequired)
    );
    let missing_root = fixture.0.join("missing");
    assert!(
        write_pi_bridge_extension(
            &missing_root,
            &missing_root.join("a.ts"),
            &fixture.executable()
        )
        .is_err()
    );
    assert!(!missing_root.exists());
    let file_root = fixture.write("file-root", "not a directory");
    assert_eq!(
        write_pi_bridge_extension(&file_root, &file_root.join("a.ts"), &fixture.executable()),
        Err(NativeProfileError::NotDirectory)
    );
}

#[test]
fn supplied_mcp_files_only_block_the_reserved_name_in_either_scope() {
    let fixture = Fixture::new();
    let user = fixture.write(
        "user/mcp.json",
        r#"{"mcpServers":{"other":{"command":"synthetic-secret"}}}"#,
    );
    let project = fixture.write("project/mcp.json", r#"{"mcpServers":{}}"#);
    let missing = fixture.0.join("absent/mcp.json");
    assert!(check_pi_bridge_conflicts(&[]).is_ok());
    assert!(check_pi_bridge_conflicts(&[user.clone(), project.clone(), missing]).is_ok());
    for server in [
        json!({"enabled":false}),
        Value::Null,
        json!({"command":"never-executed"}),
    ] {
        fs::write(
            &project,
            json!({"mcpServers":{"prismlab":server}}).to_string(),
        )
        .unwrap();
        assert_eq!(
            check_pi_bridge_conflicts(&[user.clone(), project.clone()]),
            Err(NativeProfileError::BridgeNameConflict)
        );
    }
    fs::write(&user, r#"{"mcpServers":{"prismlab":{}}}"#).unwrap();
    fs::write(&project, "{}").unwrap();
    assert_eq!(
        check_pi_bridge_conflicts(&[user, project]),
        Err(NativeProfileError::BridgeNameConflict)
    );
}

#[test]
fn damaged_or_oversized_mcp_data_is_blocked_without_echoing_contents() {
    let fixture = Fixture::new();
    let path = fixture.write("mcp.json", "{}");
    for malformed in [
        "{ synthetic-secret",
        "[]",
        "null",
        r#"{"mcpServers":[]}"#,
        r#"{"mcpServers":null}"#,
    ] {
        fs::write(&path, malformed).unwrap();
        let error = check_pi_bridge_conflicts(std::slice::from_ref(&path)).unwrap_err();
        assert_eq!(error, NativeProfileError::InvalidConfiguration);
        assert!(!format!("{error:?} {error}").contains("synthetic-secret"));
        assert!(!format!("{error:?} {error}").contains(fixture.0.to_str().unwrap()));
    }
    let mut exact_limit = vec![b' '; 4 * 1024 * 1024];
    exact_limit[..2].copy_from_slice(b"{}");
    fs::write(&path, &exact_limit).unwrap();
    assert!(check_pi_bridge_conflicts(std::slice::from_ref(&path)).is_ok());
    exact_limit.push(b' ');
    fs::write(&path, exact_limit).unwrap();
    assert_eq!(
        check_pi_bridge_conflicts(std::slice::from_ref(&path)),
        Err(NativeProfileError::ConfigurationTooLarge)
    );
    assert_eq!(
        check_pi_bridge_conflicts(&[PathBuf::from("relative.json")]),
        Err(NativeProfileError::AbsolutePathRequired)
    );
    let directory = fixture.0.join("directory.json");
    fs::create_dir(&directory).unwrap();
    assert_eq!(
        check_pi_bridge_conflicts(&[directory]),
        Err(NativeProfileError::LinkedPath)
    );
}

#[cfg(any(windows, unix))]
#[test]
fn mcp_hardlinks_are_not_read() {
    let fixture = Fixture::new();
    let source = fixture.write("source.json", "{}");
    let link = fixture.0.join("hardlink.json");
    fs::hard_link(&source, &link).unwrap();
    assert_eq!(
        check_pi_bridge_conflicts(&[link]),
        Err(NativeProfileError::LinkedPath)
    );
}

#[cfg(any(windows, unix))]
#[test]
fn linked_config_and_extension_ancestors_are_rejected_without_following_them() {
    let fixture = Fixture::new();
    let actual = fixture.0.join("actual");
    let private = fixture.0.join("private");
    fs::create_dir(&actual).unwrap();
    fs::create_dir(&private).unwrap();
    let source = fixture.write("actual/mcp.json", "{}");
    let directory_link = private.join("linked");
    #[cfg(windows)]
    junction(&actual, &directory_link);
    #[cfg(unix)]
    std::os::unix::fs::symlink(&actual, &directory_link).unwrap();
    assert_eq!(
        check_pi_bridge_conflicts(&[directory_link.join("mcp.json")]),
        Err(NativeProfileError::LinkedPath)
    );
    assert_eq!(
        write_pi_bridge_extension(
            &private,
            &directory_link.join("lab.ts"),
            &fixture.executable()
        ),
        Err(NativeProfileError::LinkedPath)
    );
    assert_eq!(
        write_pi_bridge_extension(
            &directory_link,
            &directory_link.join("lab.ts"),
            &fixture.executable()
        ),
        Err(NativeProfileError::LinkedPath)
    );
    assert!(!actual.join("lab.ts").exists());
    assert_eq!(fs::read_to_string(source).unwrap(), "{}");
    #[cfg(windows)]
    fs::remove_dir(&directory_link).unwrap();
    #[cfg(unix)]
    fs::remove_file(&directory_link).unwrap();
}

#[cfg(windows)]
fn junction(source: &Path, destination: &Path) {
    use std::{
        os::windows::process::CommandExt,
        process::{Command, Stdio},
    };
    if std::os::windows::fs::symlink_dir(source, destination).is_ok() {
        return;
    }
    let powershell =
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
            .join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let status = Command::new(powershell)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", r#"
$ErrorActionPreference = 'Stop'
Import-Module ([System.IO.Path]::Combine($PSHOME, 'Modules\Microsoft.PowerShell.Management\Microsoft.PowerShell.Management.psd1')) -ErrorAction Stop
New-Item -ItemType Junction -Path $env:PRISMLAB_TEST_LINK -Target $env:PRISMLAB_TEST_LINK_SOURCE -ErrorAction Stop | Out-Null
"#])
        .env("PRISMLAB_TEST_LINK", destination)
        .env("PRISMLAB_TEST_LINK_SOURCE", source)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .creation_flags(0x0800_0000)
        .status().unwrap();
    assert!(
        status.success(),
        "could not create a synthetic reparse point"
    );
}
